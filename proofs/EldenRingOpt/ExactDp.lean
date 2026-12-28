/-
  Formal verification of the exact lexicographic dynamic program
  (`core/er_optimizer_core/src/optimizer/exact_dp.rs`,
  `docs/design/optimizer-math.md` §4).

  Covers:
  - Prefix DP soundness and optimality under the full key `LexLe`,
  - Dense reachability interval `[0, maxReachable]` (certifying the flat SoA
    path when `allowed = None`),
  - Shared-plan primary transition filtering (`primaryOptSet`) retaining every
    full-key optimum (certifying `allowed = Some(...)` without collapsing stat
    tie-breaks),
  - Unique best prefix skipping the secondary DP,
  - Exact equivalences for `|A| = 0`, `|A| = 1`, and `|A| = 2` fast paths.

  Note on ranking convention: `exact_dp.rs` (`rank_copy_keys_dense`,
  `rank_copy_keys_sparse`, `rank_big_keys`) sorts reachable states in ascending
  order by metric key (`VecLe`), giving equal metric keys the same rank, so
  rank `0` is the worst state and the maximum rank is the best state.

  Pure Lean 4 (`Init` only), zero `sorry`, zero custom axioms.
-/

import EldenRingOpt.Basic

namespace EldenRingOpt

/-! ## 1. Prefix DP recurrence, feasibility, and evaluation -/

/-- Exact lexicographic DP processing combat stats `0, 1, ..., k - 1`.
    Layer `0` starts at spend `0` with `⟨base, mins⟩`.
    At layer `k + 1` with `k < 5`, if stat `k` is active, we select the best
    state under `LexLe` across all additions `v ∈ 0..min (caps k) p`, enforcing
    `p ≤ budget`. Inactive stats are skipped without adding spend or deltas. -/
def dpLayer {N : Nat} (base : Fin N → Int) (mins : StatVec)
    (caps : StatIdx → Nat) (active : StatIdx → Bool)
    (deltas : StatIdx → Nat → Fin N → Int) (budget : Nat) :
    Nat → (Nat → Option (LexKey N))
  | 0, p => if p = 0 then some ⟨base, mins⟩ else none
  | k + 1, p =>
      if h : k < 5 then
        let i : StatIdx := ⟨k, h⟩
        if active i then
          if p ≤ budget then
            bestOver (fun v =>
              (dpLayer base mins caps active deltas budget k (p - v)).map
                (fun st =>
                  ⟨fun c => st.metrics c + deltas i v c,
                   updateStat st.stats i (mins i + v)⟩))
              (List.range (min (caps i) p + 1))
          else none
        else
          dpLayer base mins caps active deltas budget k p
      else
        dpLayer base mins caps active deltas budget k p

/-- Total spend on active stats with index `< k`. -/
def prefixSpend (mins : StatVec) (active : StatIdx → Bool) (x : StatVec) : Nat → Nat
  | 0 => 0
  | k + 1 =>
      prefixSpend mins active x k +
        if h : k < 5 then
          let i : StatIdx := ⟨k, h⟩
          if active i then x i - mins i else 0
        else 0

/-- Accumulated metric delta from active stats with index `< k`. -/
def prefixDelta {N : Nat} (mins : StatVec) (active : StatIdx → Bool)
    (deltas : StatIdx → Nat → Fin N → Int) (x : StatVec) : Nat → Fin N → Int
  | 0, _ => 0
  | k + 1, c =>
      prefixDelta mins active deltas x k c +
        if h : k < 5 then
          let i : StatIdx := ⟨k, h⟩
          if active i then deltas i (x i - mins i) c else 0
        else 0

/-- Accumulated metric delta from active stats with index in `[lo, hi)`. -/
def tailDelta {N : Nat} (mins : StatVec) (active : StatIdx → Bool)
    (deltas : StatIdx → Nat → Fin N → Int) (x : StatVec) (lo : Nat) : Nat → Fin N → Int
  | 0, _ => 0
  | hi + 1, c =>
      if lo ≤ hi then
        tailDelta mins active deltas x lo hi c +
          if h : hi < 5 then
            let i : StatIdx := ⟨hi, h⟩
            if active i then deltas i (x i - mins i) c else 0
          else 0
      else 0

/-- Allocation `x` is feasible after processing stats `0, ..., k - 1` with
    total active spend `p`. Stats `≥ k` and inactive stats `< k` stay at `mins`. -/
def feasiblePrefix (mins : StatVec) (caps : StatIdx → Nat) (active : StatIdx → Bool)
    (k p : Nat) (x : StatVec) : Prop :=
  (∀ j : StatIdx,
    if j.val < k then
      if active j then mins j ≤ x j ∧ x j ≤ mins j + caps j else x j = mins j
    else
      x j = mins j) ∧
  prefixSpend mins active x k = p

/-- Full comparison key of allocation `x` after processing stats `0, ..., k - 1`. -/
def evalPrefix {N : Nat} (base : Fin N → Int) (mins : StatVec) (active : StatIdx → Bool)
    (deltas : StatIdx → Nat → Fin N → Int) (k : Nat) (x : StatVec) : LexKey N :=
  ⟨fun c => base c + prefixDelta mins active deltas x k c, x⟩

/-! ## 2. Prefix congruence, truncation, and splicing helpers -/

private theorem prefixSpend_congr (mins : StatVec) (active : StatIdx → Bool)
    {x y : StatVec} {k : Nat}
    (h : ∀ j : StatIdx, j.val < k → x j = y j) :
    prefixSpend mins active x k = prefixSpend mins active y k := by
  induction k with
  | zero => rfl
  | succ k ih =>
    simp only [prefixSpend]
    rw [ih (fun j hj => h j (Nat.lt_succ_of_lt hj))]
    by_cases hk : k < 5
    · simp only [hk, dite_true]
      have hxk : x ⟨k, hk⟩ = y ⟨k, hk⟩ := h ⟨k, hk⟩ (Nat.lt_succ_self k)
      rw [hxk]
    · simp only [hk, dite_false]

private theorem prefixDelta_congr {N : Nat} (mins : StatVec) (active : StatIdx → Bool)
    (deltas : StatIdx → Nat → Fin N → Int)
    {x y : StatVec} {k : Nat}
    (h : ∀ j : StatIdx, j.val < k → x j = y j) (c : Fin N) :
    prefixDelta mins active deltas x k c = prefixDelta mins active deltas y k c := by
  induction k with
  | zero => rfl
  | succ k ih =>
    simp only [prefixDelta]
    rw [ih (fun j hj => h j (Nat.lt_succ_of_lt hj))]
    by_cases hk : k < 5
    · simp only [hk, dite_true]
      have hxk : x ⟨k, hk⟩ = y ⟨k, hk⟩ := h ⟨k, hk⟩ (Nat.lt_succ_self k)
      rw [hxk]
    · simp only [hk, dite_false]

private theorem tailDelta_congr {N : Nat} (mins : StatVec) (active : StatIdx → Bool)
    (deltas : StatIdx → Nat → Fin N → Int)
    {x y : StatVec} {lo hi : Nat}
    (h : ∀ j : StatIdx, lo ≤ j.val → j.val < hi → x j = y j) (c : Fin N) :
    tailDelta mins active deltas x lo hi c = tailDelta mins active deltas y lo hi c := by
  induction hi with
  | zero => rfl
  | succ hi ih =>
    simp only [tailDelta]
    by_cases hle : lo ≤ hi
    · simp only [hle, ite_true]
      rw [ih (fun j h1 h2 => h j h1 (Nat.lt_succ_of_lt h2))]
      by_cases hhi : hi < 5
      · simp only [hhi, dite_true]
        have hx : x ⟨hi, hhi⟩ = y ⟨hi, hhi⟩ := h ⟨hi, hhi⟩ hle (Nat.lt_succ_self hi)
        rw [hx]
      · simp only [hhi, dite_false]
    · simp only [hle, ite_false]

private theorem prefixDelta_eq_add_tail {N : Nat} (mins : StatVec) (active : StatIdx → Bool)
    (deltas : StatIdx → Nat → Fin N → Int) (x : StatVec) {lo hi : Nat} (h : lo ≤ hi) (c : Fin N) :
    prefixDelta mins active deltas x hi c =
      prefixDelta mins active deltas x lo c + tailDelta mins active deltas x lo hi c := by
  induction hi with
  | zero =>
    have hlo : lo = 0 := Nat.eq_zero_of_le_zero h
    subst hlo
    simp [prefixDelta, tailDelta]
  | succ hi ih =>
    by_cases heq : lo = hi + 1
    · subst heq
      simp only [tailDelta, show ¬(hi + 1 ≤ hi) by omega, ite_false, Int.add_zero]
    · have hle : lo ≤ hi := by omega
      simp only [prefixDelta, tailDelta, hle, ite_true]
      rw [ih hle, Int.add_assoc]

private theorem prefixSpend_updateStat_ge (mins : StatVec) (active : StatIdx → Bool)
    (x : StatVec) (i : StatIdx) (v k : Nat) (h : k ≤ i.val) :
    prefixSpend mins active (updateStat x i v) k = prefixSpend mins active x k :=
  prefixSpend_congr mins active (fun j hj => by
    have hne : j ≠ i := fun heq => by subst heq; omega
    simp [hne])

private theorem prefixDelta_updateStat_ge {N : Nat} (mins : StatVec) (active : StatIdx → Bool)
    (deltas : StatIdx → Nat → Fin N → Int) (x : StatVec) (i : StatIdx) (v k : Nat)
    (h : k ≤ i.val) (c : Fin N) :
    prefixDelta mins active deltas (updateStat x i v) k c =
      prefixDelta mins active deltas x k c :=
  prefixDelta_congr mins active deltas (fun j hj => by
    have hne : j ≠ i := fun heq => by subst heq; omega
    simp [hne]) c

private theorem prefixSpend_split (mins : StatVec) (active : StatIdx → Bool)
    (x y : StatVec) (lo hi : Nat) (h : lo ≤ hi)
    (hhi : ∀ j : StatIdx, lo ≤ j.val → j.val < hi → x j = y j) :
    prefixSpend mins active x hi + prefixSpend mins active y lo =
      prefixSpend mins active y hi + prefixSpend mins active x lo := by
  induction hi with
  | zero =>
    have hlo : lo = 0 := Nat.eq_zero_of_le_zero h
    subst hlo; omega
  | succ hi ih =>
    by_cases heq : lo = hi + 1
    · subst heq; omega
    · have hle : lo ≤ hi := by omega
      have hih := ih hle (fun j h1 h2 => hhi j h1 (Nat.lt_succ_of_lt h2))
      simp only [prefixSpend]
      by_cases hlt5 : hi < 5
      · simp only [hlt5, dite_true]
        have hx : x ⟨hi, hlt5⟩ = y ⟨hi, hlt5⟩ := hhi ⟨hi, hlt5⟩ hle (Nat.lt_succ_self hi)
        rw [hx]
        omega
      · simp only [hlt5, dite_false]
        omega

private theorem evalPrefix_step_active {N : Nat} (base : Fin N → Int) (mins : StatVec)
    (active : StatIdx → Bool) (deltas : StatIdx → Nat → Fin N → Int)
    {k : Nat} (hk5 : k < 5) (ha : active ⟨k, hk5⟩ = true) (x' : StatVec) (w : Nat) :
    (evalPrefix base mins active deltas (k + 1)
      (updateStat x' ⟨k, hk5⟩ (mins ⟨k, hk5⟩ + w))).metrics =
    fun c => (evalPrefix base mins active deltas k x').metrics c + deltas ⟨k, hk5⟩ w c := by
  funext c
  simp only [evalPrefix, prefixDelta, hk5, dite_true]
  rw [prefixDelta_updateStat_ge mins active deltas x' ⟨k, hk5⟩ (mins ⟨k, hk5⟩ + w) k (Nat.le_refl k) c]
  simp only [ha, ite_true, updateStat_same]
  rw [show mins ⟨k, hk5⟩ + w - mins ⟨k, hk5⟩ = w by omega, Int.add_assoc]

/-! ## 3. Soundness and optimality of `dpLayer` -/

/-- Every state produced by `dpLayer` at `(k, p)` comes from a feasible prefix
    allocation and matches `evalPrefix` exactly. -/
theorem dpLayer_sound {N : Nat} (base : Fin N → Int) (mins : StatVec)
    (caps : StatIdx → Nat) (active : StatIdx → Bool)
    (deltas : StatIdx → Nat → Fin N → Int) (budget : Nat)
    (k p : Nat) (_hk : k ≤ 5) {best : LexKey N}
    (h : dpLayer base mins caps active deltas budget k p = some best) :
    feasiblePrefix mins caps active k p best.stats ∧
      best = evalPrefix base mins active deltas k best.stats := by
  induction k generalizing p best with
  | zero =>
    simp only [dpLayer] at h
    split at h
    · rename_i hp0
      injection h with hbest
      subst hbest
      subst hp0
      refine ⟨⟨fun j => by simp, by simp [prefixSpend]⟩, ?_⟩
      ext c
      · simp [evalPrefix, prefixDelta]
      · rfl
    · cases h
  | succ k ih =>
    simp only [dpLayer] at h
    by_cases hk5 : k < 5
    · simp only [hk5, dite_true] at h
      let i : StatIdx := ⟨k, hk5⟩
      by_cases ha : active i = true
      · simp only [i, ha, ite_true] at h
        split at h
        · rename_i hpb
          obtain ⟨v, hv_mem, hv_eq⟩ := bestOver_mem _ (List.range (min (caps i) p + 1)) h
          have hv_lt : v < min (caps i) p + 1 := List.mem_range.mp hv_mem
          have hv_cap : v ≤ caps i := by omega
          have hv_p : v ≤ p := by omega
          cases hprev : dpLayer base mins caps active deltas budget k (p - v) with
          | none => simp [hprev] at hv_eq
          | some st =>
            simp only [hprev, Option.map_some, Option.some.injEq] at hv_eq
            subst hv_eq
            obtain ⟨⟨hbounds, hspend⟩, hst_eval⟩ := ih (p - v) (Nat.le_of_lt hk5) hprev
            have hst_metrics : ∀ c, st.metrics c = base c + prefixDelta mins active deltas st.stats k c := by
              intro c
              exact congrFun (congrArg LexKey.metrics hst_eval) c
            have hnew_spend : prefixSpend mins active (updateStat st.stats i (mins i + v)) (k + 1) = p := by
              simp only [prefixSpend, hk5, dite_true]
              rw [prefixSpend_updateStat_ge mins active st.stats i (mins i + v) k (Nat.le_refl k)]
              change prefixSpend mins active st.stats k +
                (if active i then updateStat st.stats i (mins i + v) i - mins i else 0) = p
              simp only [ha, ite_true, updateStat_same, hspend]
              omega
            have hnew_bounds : ∀ j : StatIdx,
                if j.val < k + 1 then
                  if active j then
                    mins j ≤ updateStat st.stats i (mins i + v) j ∧
                    updateStat st.stats i (mins i + v) j ≤ mins j + caps j
                  else updateStat st.stats i (mins i + v) j = mins j
                else updateStat st.stats i (mins i + v) j = mins j := by
              intro j
              by_cases hji : j = i
              · subst hji
                simp only [i, show k < k + 1 by omega, ite_true, ha, updateStat_same]
                have hcap_eq : caps i = caps ⟨k, hk5⟩ := rfl
                omega
              · have hval_ne : j.val ≠ k := fun heq => hji (Fin.ext heq)
                simp only [updateStat_ne _ hji]
                have hj := hbounds j
                by_cases hlt : j.val < k
                · simpa [hlt, Nat.lt_succ_of_lt hlt] using hj
                · have hnotlt : ¬(j.val < k + 1) := by omega
                  simpa [hlt, hnotlt] using hj
            refine ⟨⟨hnew_bounds, hnew_spend⟩, ?_⟩
            ext c
            · simp only [evalPrefix, prefixDelta, hk5, dite_true, hst_metrics c]
              rw [prefixDelta_updateStat_ge mins active deltas st.stats i (mins i + v) k (Nat.le_refl k) c]
              change (base c + prefixDelta mins active deltas st.stats k c) + deltas i v c =
                base c + (prefixDelta mins active deltas st.stats k c +
                  if active i then deltas i (updateStat st.stats i (mins i + v) i - mins i) c else 0)
              simp only [ha, ite_true, updateStat_same]
              rw [show mins i + v - mins i = v by omega, Int.add_assoc]
            · rfl
        · cases h
      · simp only [i, ha] at h
        obtain ⟨⟨hbounds, hspend⟩, heval⟩ := ih p (Nat.le_of_lt hk5) h
        have hi_eq : best.stats i = mins i := by
          have := hbounds i
          simpa [i] using this
        refine ⟨⟨?_, ?_⟩, ?_⟩
        · intro j
          by_cases hji : j = i
          · subst hji
            simpa [i, ha] using hi_eq
          · have hj := hbounds j
            have hval_ne : j.val ≠ k := fun heq => hji (Fin.ext heq)
            by_cases hlt : j.val < k
            · simpa [hlt, Nat.lt_succ_of_lt hlt] using hj
            · have hnotlt : ¬(j.val < k + 1) := by omega
              simpa [hlt, hnotlt] using hj
        · simp only [prefixSpend, hk5, dite_true]
          change prefixSpend mins active best.stats k +
            (if active i then best.stats i - mins i else 0) = p
          simp [ha, hspend]
        · ext c
          · have hm := congrFun (congrArg LexKey.metrics heval) c
            simp only [evalPrefix, prefixDelta, hk5, dite_true] at hm ⊢
            change best.metrics c =
              base c + (prefixDelta mins active deltas best.stats k c +
                if active i then deltas i (best.stats i - mins i) c else 0)
            simp [ha, hm]
          · rfl
    · omega

/-- Every feasible prefix allocation `x` with spend `p ≤ budget` is dominated
    (or matched) under `LexLe` by the state produced by `dpLayer`. -/
theorem dpLayer_optimal {N : Nat} (base : Fin N → Int) (mins : StatVec)
    (caps : StatIdx → Nat) (active : StatIdx → Bool)
    (deltas : StatIdx → Nat → Fin N → Int) (budget : Nat)
    (k p : Nat) (_hk : k ≤ 5) (x : StatVec)
    (hfeas : feasiblePrefix mins caps active k p x) (hpb : p ≤ budget) :
    ∃ best : LexKey N,
      dpLayer base mins caps active deltas budget k p = some best ∧
      LexLe (evalPrefix base mins active deltas k x) best := by
  induction k generalizing p x with
  | zero =>
    obtain ⟨hbounds, hspend⟩ := hfeas
    have hp0 : p = 0 := by simpa [prefixSpend] using hspend.symm
    subst hp0
    have hxm : x = mins := by
      funext j
      simpa using hbounds j
    rw [hxm]
    refine ⟨⟨base, mins⟩, by simp [dpLayer], ?_⟩
    have heq : evalPrefix base mins active deltas 0 mins = ⟨base, mins⟩ := by
      ext c
      · simp [evalPrefix, prefixDelta]
      · rfl
    rw [heq]
    exact lexLe_refl _
  | succ k ih =>
    obtain ⟨hbounds, hspend⟩ := hfeas
    have hk5 : k < 5 := by omega
    let i : StatIdx := ⟨k, hk5⟩
    by_cases ha : active i = true
    · have hi_b : mins i ≤ x i ∧ x i ≤ mins i + caps i := by
        have := hbounds i
        simpa [i, ha] using this
      let v : Nat := x i - mins i
      let x' : StatVec := updateStat x i (mins i)
      have hv_cap : v ≤ caps i := by omega
      have hspend' : prefixSpend mins active x' k = p - v := by
        have hsum : prefixSpend mins active x k + v = p := by
          simp only [prefixSpend, hk5, dite_true] at hspend
          change prefixSpend mins active x k + (if active i then x i - mins i else 0) = p at hspend
          simpa [ha, v] using hspend
        rw [prefixSpend_updateStat_ge mins active x i (mins i) k (Nat.le_refl k)]
        omega
      have hv_p : v ≤ p := by
        simp only [prefixSpend, hk5, dite_true] at hspend
        change prefixSpend mins active x k + (if active i then x i - mins i else 0) = p at hspend
        simp only [ha, ite_true] at hspend
        omega
      have hfeas' : feasiblePrefix mins caps active k (p - v) x' := by
        refine ⟨?_, hspend'⟩
        intro j
        by_cases hji : j = i
        · subst hji
          simp [i, x']
        · have hval_ne : j.val ≠ k := fun heq => hji (Fin.ext heq)
          simp only [x', updateStat_ne _ hji]
          have hj := hbounds j
          by_cases hlt : j.val < k
          · simpa [hlt, Nat.lt_succ_of_lt hlt] using hj
          · have hnotlt : ¬(j.val < k + 1) := by omega
            simpa [hlt, hnotlt] using hj
      obtain ⟨st, hst, hle⟩ := ih (p - v) (Nat.le_of_lt hk5) x' hfeas' (by omega)
      obtain ⟨⟨hst_bounds, _⟩, _⟩ := dpLayer_sound base mins caps active deltas budget k (p - v)
        (Nat.le_of_lt hk5) hst
      have hge : ∀ j : StatIdx, i ≤ j → (evalPrefix base mins active deltas k x').stats j = st.stats j := by
        intro j hj
        have hnotlt : ¬(j.val < k) := by
          have : k ≤ j.val := hj
          omega
        have hx'j : x' j = mins j := by
          have := hfeas'.1 j
          simpa [hnotlt] using this
        have hstj : st.stats j = mins j := by
          have := hst_bounds j
          simpa [hnotlt] using this
        simp [evalPrefix, hx'j, hstj]
      have hstep_le :
          LexLe ⟨fun c => (evalPrefix base mins active deltas k x').metrics c + deltas i v c,
                 updateStat (evalPrefix base mins active deltas k x').stats i (mins i + v)⟩
                ⟨fun c => st.metrics c + deltas i v c,
                 updateStat st.stats i (mins i + v)⟩ :=
        lexLe_add_delta (deltas i v) (mins i + v) hge hle
      have heval_eq :
          evalPrefix base mins active deltas (k + 1) x =
            ⟨fun c => (evalPrefix base mins active deltas k x').metrics c + deltas i v c,
             updateStat (evalPrefix base mins active deltas k x').stats i (mins i + v)⟩ := by
        ext c
        · simp only [evalPrefix, prefixDelta, hk5, dite_true]
          rw [prefixDelta_updateStat_ge mins active deltas x i (mins i) k (Nat.le_refl k) c]
          change base c + (prefixDelta mins active deltas x k c +
            if active i then deltas i (x i - mins i) c else 0) =
            (base c + prefixDelta mins active deltas x k c) + deltas i v c
          simp [ha, v, Int.add_assoc]
        · dsimp only [evalPrefix, x']
          rw [updateStat_twice, show mins i + v = x i by omega, updateStat_self]
      have hv_mem : v ∈ List.range (min (caps i) p + 1) := by
        rw [List.mem_range]
        omega
      let f : Nat → Option (LexKey N) := fun w =>
        (dpLayer base mins caps active deltas budget k (p - w)).map
          (fun s => ⟨fun c => s.metrics c + deltas i w c, updateStat s.stats i (mins i + w)⟩)
      have hfv : f v = some ⟨fun c => st.metrics c + deltas i v c, updateStat st.stats i (mins i + v)⟩ := by
        simp [f, hst]
      obtain ⟨best, hbest, hge_best⟩ := bestOver_ge f (List.range (min (caps i) p + 1)) hv_mem hfv
      refine ⟨best, ?_, ?_⟩
      · simp only [dpLayer, hk5, dite_true]
        change (if active i then
                  if p ≤ budget then bestOver f (List.range (min (caps i) p + 1)) else none
                else dpLayer base mins caps active deltas budget k p) = some best
        simpa [ha, hpb] using hbest
      · rw [heval_eq]
        exact lexLe_trans hstep_le hge_best
    · have hi_eq : x i = mins i := by
        have := hbounds i
        simpa [i, ha] using this
      have hspend' : prefixSpend mins active x k = p := by
        simp only [prefixSpend, hk5, dite_true] at hspend
        change prefixSpend mins active x k + (if active i then x i - mins i else 0) = p at hspend
        simpa [ha] using hspend
      have hfeas' : feasiblePrefix mins caps active k p x := by
        refine ⟨?_, hspend'⟩
        intro j
        by_cases hji : j = i
        · subst hji; simpa [i] using hi_eq
        · have hval_ne : j.val ≠ k := fun heq => hji (Fin.ext heq)
          have hj := hbounds j
          by_cases hlt : j.val < k
          · simpa [hlt, Nat.lt_succ_of_lt hlt] using hj
          · have hnotlt : ¬(j.val < k + 1) := by omega
            simpa [hlt, hnotlt] using hj
      obtain ⟨best, hbest, hle⟩ := ih p (Nat.le_of_lt hk5) x hfeas' hpb
      have heval_eq : evalPrefix base mins active deltas (k + 1) x =
          evalPrefix base mins active deltas k x := by
        ext c
        · simp only [evalPrefix, prefixDelta, hk5, dite_true]
          change base c + (prefixDelta mins active deltas x k c +
            if active i then deltas i (x i - mins i) c else 0) =
            base c + prefixDelta mins active deltas x k c
          simp [ha]
        · rfl
      refine ⟨best, ?_, by rwa [heval_eq]⟩
      simp only [dpLayer, hk5, dite_true]
      change (if active i then _ else dpLayer base mins caps active deltas budget k p) = some best
      simpa [ha] using hbest

/-! ## 4. Dense reachability (certifying flat SoA DP when `allowed = None`) -/

/-- Maximum reachable active spend after processing stats `0, ..., k - 1`
    under budget cap `budget`. -/
def maxReachable (caps : StatIdx → Nat) (active : StatIdx → Bool) (budget : Nat) : Nat → Nat
  | 0 => 0
  | k + 1 =>
      if h : k < 5 then
        let i : StatIdx := ⟨k, h⟩
        if active i then
          min budget (maxReachable caps active budget k + caps i)
        else
          maxReachable caps active budget k
      else
        maxReachable caps active budget k

/-- Reachable spends at every layer form the contiguous dense interval
    `[0, maxReachable caps active budget k]` with no gaps. -/
theorem dpLayer_dense_reachable {N : Nat} (base : Fin N → Int) (mins : StatVec)
    (caps : StatIdx → Nat) (active : StatIdx → Bool)
    (deltas : StatIdx → Nat → Fin N → Int) (budget : Nat)
    (k p : Nat) :
    (dpLayer base mins caps active deltas budget k p).isSome ↔
      p ≤ maxReachable caps active budget k := by
  induction k generalizing p with
  | zero =>
    simp only [dpLayer, maxReachable]
    by_cases hp : p = 0 <;> simp [hp]
  | succ k ih =>
    simp only [dpLayer, maxReachable]
    by_cases hk5 : k < 5
    · simp only [hk5, dite_true]
      let i : StatIdx := ⟨k, hk5⟩
      by_cases ha : active i = true
      · simp only [i, ha, ite_true]
        let f : Nat → Option (LexKey N) := fun v =>
          (dpLayer base mins caps active deltas budget k (p - v)).map
            (fun st => ⟨fun c => st.metrics c + deltas i v c, updateStat st.stats i (mins i + v)⟩)
        constructor
        · intro hsome
          by_cases hpb : p ≤ budget
          · simp only [hpb, ite_true] at hsome
            cases hbest : bestOver f (List.range (min (caps i) p + 1)) with
            | none =>
              change (bestOver f (List.range (min (caps i) p + 1))).isSome = true at hsome
              simp [hbest] at hsome
            | some best =>
              obtain ⟨v, hv_mem, hv_eq⟩ := bestOver_mem f (List.range (min (caps i) p + 1)) hbest
              have hv_lt : v < min (caps i) p + 1 := List.mem_range.mp hv_mem
              cases hprev : dpLayer base mins caps active deltas budget k (p - v) with
              | none => simp [f, hprev] at hv_eq
              | some st =>
                have hpv : p - v ≤ maxReachable caps active budget k :=
                  (ih (p - v)).mp (by simp [hprev])
                have hcap_eq : caps i = caps ⟨k, hk5⟩ := rfl
                omega
          · simp [hpb] at hsome
        · intro hle
          have hpb : p ≤ budget := by omega
          simp only [hpb, ite_true]
          let v : Nat := p - maxReachable caps active budget k
          have hv_mem : v ∈ List.range (min (caps i) p + 1) := by
            rw [List.mem_range]
            have hcap_eq : caps i = caps ⟨k, hk5⟩ := rfl
            omega
          have hpv : p - v ≤ maxReachable caps active budget k := by omega
          have hprev_some : (dpLayer base mins caps active deltas budget k (p - v)).isSome = true :=
            (ih (p - v)).mpr hpv
          cases hprev : dpLayer base mins caps active deltas budget k (p - v) with
          | none => simp [hprev] at hprev_some
          | some st =>
            have hfv : f v = some ⟨fun c => st.metrics c + deltas i v c,
                                   updateStat st.stats i (mins i + v)⟩ := by
              simp [f, hprev]
            obtain ⟨best, hbest, _⟩ := bestOver_ge f (List.range (min (caps i) p + 1)) hv_mem hfv
            change (bestOver f (List.range (min (caps i) p + 1))).isSome = true
            simp [hbest]
      · simp only [i, ha]
        exact ih p
    · simp only [hk5, dite_false]
      exact ih p

/-! ## 5. Shared-plan primary transition filtering (`allowed = Some(...)`) -/

/-- Leading `K`-component metric prefix (zero-padded if `K > N`). -/
def prefixKey {N : Nat} (K : Nat) (v : Fin N → Int) : Fin K → Int :=
  fun c => if h : c.val < N then v ⟨c.val, h⟩ else 0

theorem prefixKey_add {N : Nat} (K : Nat) (a b : Fin N → Int) :
    prefixKey K (fun c => a c + b c) = fun c => prefixKey K a c + prefixKey K b c := by
  funext c
  simp only [prefixKey]
  by_cases h : c.val < N <;> simp [h]

theorem vecLt_prefixKey_iff {N : Nat} (K : Nat) (a b : Fin N → Int) :
    VecLt (prefixKey K a) (prefixKey K b) ↔ VecPrefixLt K a b := by
  constructor
  · rintro ⟨c, hc_eq, hc_lt⟩
    by_cases hcn : c.val < N
    · refine ⟨⟨c.val, hcn⟩, c.isLt, ?_, ?_⟩
      · intro j hj
        have hjk : j.val < K := Nat.lt_trans hj c.isLt
        have := hc_eq ⟨j.val, hjk⟩ hj
        simpa [prefixKey, j.isLt] using this
      · simpa [prefixKey, hcn] using hc_lt
    · simp [prefixKey, hcn] at hc_lt
  · rintro ⟨i, hi_k, hi_eq, hi_lt⟩
    refine ⟨⟨i.val, hi_k⟩, ?_, ?_⟩
    · intro j hj
      have hjn : j.val < N := Nat.lt_trans hj i.isLt
      simp only [prefixKey, hjn, dite_true]
      exact hi_eq ⟨j.val, hjn⟩ hj
    · simp [prefixKey, i.isLt, hi_lt]

theorem vecLe_prefixKey_of_lexLe {N : Nat} (K : Nat) {a b : LexKey N} (h : LexLe a b) :
    VecLe (prefixKey K a.metrics) (prefixKey K b.metrics) := by
  rcases vecLe_total (prefixKey K a.metrics) (prefixKey K b.metrics) with hle | hge
  · exact hle
  · cases hge with
    | inl heq => exact Or.inl heq.symm
    | inr hlt =>
      have hpre : VecPrefixLt K b.metrics a.metrics := (vecLt_prefixKey_iff K b.metrics a.metrics).mp hlt
      have hba : LexLt b a := lexLt_of_prefixLt hpre
      cases h with
      | inl heq => subst heq; exact absurd hba (lexLt_irrefl _)
      | inr hab => exact absurd (lexLt_trans hab hba) (lexLt_irrefl _)

theorem vecLe_prefixKey_add_right {N : Nat} (K : Nat) {a b : Fin N → Int} (δ : Fin N → Int)
    (h : VecLe (prefixKey K a) (prefixKey K b)) :
    VecLe (prefixKey K (fun c => a c + δ c)) (prefixKey K (fun c => b c + δ c)) := by
  rw [prefixKey_add, prefixKey_add]
  cases h with
  | inl heq => exact Or.inl (by rw [heq])
  | inr hlt => exact Or.inr (vecLt_add_right (prefixKey K δ) hlt)

/-- Predicate stating that `key` is the optimal leading `K`-component prefix key
    attainable over all feasible prefix allocations at layer `(k, p)`. -/
def isOptimalPrefixKey {N : Nat} (base : Fin N → Int) (mins : StatVec)
    (caps : StatIdx → Nat) (active : StatIdx → Bool)
    (deltas : StatIdx → Nat → Fin N → Int) (K k p : Nat) (key : Fin K → Int) : Prop :=
  (∃ x, feasiblePrefix mins caps active k p x ∧
        prefixKey K (evalPrefix base mins active deltas k x).metrics = key) ∧
  (∀ y, feasiblePrefix mins caps active k p y →
        VecLe (prefixKey K (evalPrefix base mins active deltas k y).metrics) key)

/-- Set of active transitions `v` at layer `(k + 1, p)` (for active stat `i = ⟨k, h⟩`)
    that achieve the optimal leading `K`-component prefix key, without collapsing
    secondary metric components or stat tie-breaks. -/
def primaryOptSet {N : Nat} (base : Fin N → Int) (mins : StatVec)
    (caps : StatIdx → Nat) (active : StatIdx → Bool)
    (deltas : StatIdx → Nat → Fin N → Int) (K k p v : Nat) : Prop :=
  ∃ h : k < 5,
    let i : StatIdx := ⟨k, h⟩
    active i = true ∧
    v ≤ min (caps i) p ∧
    ∃ x', feasiblePrefix mins caps active k (p - v) x' ∧
      let key := prefixKey K (evalPrefix base mins active deltas (k + 1)
                    (updateStat x' i (mins i + v))).metrics
      ∀ y, feasiblePrefix mins caps active (k + 1) p y →
        VecLe (prefixKey K (evalPrefix base mins active deltas (k + 1) y).metrics) key

/-- Characterization connecting `primaryOptSet` to a primary-only prefix DP table
    `optPrev` storing optimal `K`-component prefix keys at layer `k`. -/
theorem primaryOptSet_iff_transition_optimal {N : Nat}
    (base : Fin N → Int) (mins : StatVec) (caps : StatIdx → Nat)
    (active : StatIdx → Bool) (deltas : StatIdx → Nat → Fin N → Int)
    (K k p v : Nat)
    (optPrev : Nat → Option (Fin K → Int))
    (hnone : ∀ q, optPrev q = none ↔ ¬ ∃ x, feasiblePrefix mins caps active k q x)
    (hsome : ∀ q key, optPrev q = some key →
      isOptimalPrefixKey base mins caps active deltas K k q key) :
    primaryOptSet base mins caps active deltas K k p v ↔
      ∃ h : k < 5,
        let i : StatIdx := ⟨k, h⟩
        active i = true ∧
        v ≤ min (caps i) p ∧
        ∃ prev, optPrev (p - v) = some prev ∧
          ∀ v', v' ≤ min (caps i) p →
            ∀ prev', optPrev (p - v') = some prev' →
              VecLe (fun c => prev' c + prefixKey K (deltas i v') c)
                    (fun c => prev c + prefixKey K (deltas i v) c) := by
  constructor
  · rintro ⟨h, ha, hv_le, x', hx', hmax⟩
    refine ⟨h, ha, hv_le, ?_⟩
    cases hopt_prev : optPrev (p - v) with
    | none => exact absurd ⟨x', hx'⟩ ((hnone (p - v)).mp hopt_prev)
    | some prev =>
      obtain ⟨_, hprev_ge⟩ := hsome (p - v) prev hopt_prev
      have hx'_le_prev := hprev_ge x' hx'
      have hkey_x' :
          prefixKey K (evalPrefix base mins active deltas (k + 1)
            (updateStat x' ⟨k, h⟩ (mins ⟨k, h⟩ + v))).metrics =
          fun c => prefixKey K (evalPrefix base mins active deltas k x').metrics c +
            prefixKey K (deltas ⟨k, h⟩ v) c := by
        rw [evalPrefix_step_active base mins active deltas h ha x' v, prefixKey_add]
      have hkey_le_prev :
          VecLe (prefixKey K (evalPrefix base mins active deltas (k + 1)
                  (updateStat x' ⟨k, h⟩ (mins ⟨k, h⟩ + v))).metrics)
                (fun c => prev c + prefixKey K (deltas ⟨k, h⟩ v) c) := by
        rw [hkey_x']
        cases hx'_le_prev with
        | inl heq => exact Or.inl (by rw [heq])
        | inr hlt => exact Or.inr (vecLt_add_right (prefixKey K (deltas ⟨k, h⟩ v)) hlt)
      refine ⟨prev, rfl, ?_⟩
      intro v' hv'_le prev' hopt_prev'
      obtain ⟨⟨y', hy', hy'_key⟩, _⟩ := hsome (p - v') prev' hopt_prev'
      let y := updateStat y' ⟨k, h⟩ (mins ⟨k, h⟩ + v')
      have hy_feas : feasiblePrefix mins caps active (k + 1) p y := by
        refine ⟨?_, ?_⟩
        · intro j
          by_cases hji : j = ⟨k, h⟩
          · subst hji
            simp only [y, show k < k + 1 by omega, ite_true, ha, updateStat_same]
            omega
          · have hval_ne : j.val ≠ k := fun heq => hji (Fin.ext heq)
            simp only [y, updateStat_ne _ hji]
            have hj := hy'.1 j
            by_cases hlt : j.val < k
            · simpa [hlt, Nat.lt_succ_of_lt hlt] using hj
            · have hnotlt : ¬(j.val < k + 1) := by omega
              simpa [hlt, hnotlt] using hj
        · simp only [prefixSpend, h, dite_true]
          rw [prefixSpend_updateStat_ge mins active y' ⟨k, h⟩ (mins ⟨k, h⟩ + v') k (Nat.le_refl k)]
          simp only [ha, ite_true, y, updateStat_same, hy'.2]
          omega
      have hy_key : prefixKey K (evalPrefix base mins active deltas (k + 1) y).metrics =
          fun c => prev' c + prefixKey K (deltas ⟨k, h⟩ v') c := by
        change prefixKey K (evalPrefix base mins active deltas (k + 1)
          (updateStat y' ⟨k, h⟩ (mins ⟨k, h⟩ + v'))).metrics = _
        rw [evalPrefix_step_active base mins active deltas h ha y' v', prefixKey_add, hy'_key]
      have h1 := hmax y hy_feas
      rw [hy_key] at h1
      exact vecLe_trans h1 hkey_le_prev
  · rintro ⟨h, ha, hv_le, prev, hopt_prev, hmax_trans⟩
    obtain ⟨⟨x', hx', hx'_key⟩, _⟩ := hsome (p - v) prev hopt_prev
    refine ⟨h, ha, hv_le, x', hx', ?_⟩
    have hkey_x' : prefixKey K (evalPrefix base mins active deltas (k + 1)
        (updateStat x' ⟨k, h⟩ (mins ⟨k, h⟩ + v))).metrics =
        fun c => prev c + prefixKey K (deltas ⟨k, h⟩ v) c := by
      rw [evalPrefix_step_active base mins active deltas h ha x' v, prefixKey_add, hx'_key]
    dsimp only
    intro y hy
    have hi_b : mins ⟨k, h⟩ ≤ y ⟨k, h⟩ ∧ y ⟨k, h⟩ ≤ mins ⟨k, h⟩ + caps ⟨k, h⟩ := by
      simpa [ha] using hy.1 ⟨k, h⟩
    let v' : Nat := y ⟨k, h⟩ - mins ⟨k, h⟩
    let y' : StatVec := updateStat y ⟨k, h⟩ (mins ⟨k, h⟩)
    have hspend_y : prefixSpend mins active y k + v' = p := by
      have hs := hy.2
      simp only [prefixSpend, h, dite_true, ha, ite_true] at hs
      exact hs
    have hv'_le : v' ≤ min (caps ⟨k, h⟩) p := by omega
    have hy'_feas : feasiblePrefix mins caps active k (p - v') y' := by
      refine ⟨?_, ?_⟩
      · intro j
        by_cases hji : j = ⟨k, h⟩
        · subst hji; simp [y']
        · have hval_ne : j.val ≠ k := fun heq => hji (Fin.ext heq)
          simp only [y', updateStat_ne _ hji]
          have hj := hy.1 j
          by_cases hlt : j.val < k
          · simpa [hlt, Nat.lt_succ_of_lt hlt] using hj
          · have hnotlt : ¬(j.val < k + 1) := by omega
            simpa [hlt, hnotlt] using hj
      · rw [prefixSpend_updateStat_ge mins active y ⟨k, h⟩ (mins ⟨k, h⟩) k (Nat.le_refl k)]
        omega
    cases hopt_prev' : optPrev (p - v') with
    | none => exact absurd ⟨y', hy'_feas⟩ ((hnone (p - v')).mp hopt_prev')
    | some prev' =>
      obtain ⟨_, hprev'_ge⟩ := hsome (p - v') prev' hopt_prev'
      have hy'_le_prev' := hprev'_ge y' hy'_feas
      have hkey_y : prefixKey K (evalPrefix base mins active deltas (k + 1) y).metrics =
          fun c => prefixKey K (evalPrefix base mins active deltas k y').metrics c +
            prefixKey K (deltas ⟨k, h⟩ v') c := by
        have heq : (evalPrefix base mins active deltas (k + 1) y).metrics =
            fun c => (evalPrefix base mins active deltas k y').metrics c + deltas ⟨k, h⟩ v' c := by
          funext c
          simp only [evalPrefix, prefixDelta, h, dite_true, y']
          rw [prefixDelta_updateStat_ge mins active deltas y ⟨k, h⟩ (mins ⟨k, h⟩) k (Nat.le_refl k) c]
          simp only [ha, ite_true, v', Int.add_assoc]
        rw [heq, prefixKey_add]
      have hstep : VecLe (prefixKey K (evalPrefix base mins active deltas (k + 1) y).metrics)
          (fun c => prev' c + prefixKey K (deltas ⟨k, h⟩ v') c) := by
        rw [hkey_y]
        cases hy'_le_prev' with
        | inl heq => exact Or.inl (by rw [heq])
        | inr hlt => exact Or.inr (vecLt_add_right (prefixKey K (deltas ⟨k, h⟩ v')) hlt)
      rw [hkey_x']
      exact vecLe_trans hstep (hmax_trans v' hv'_le prev' hopt_prev')

/-- Every full-key optimum `xOpt` at `(k, p)` uses transitions belonging to
    `primaryOptSet` at every active stat `i < k`. This certifies the soundness
    of shared-plan primary transition filtering (`allowed = Some(...)`). -/
theorem shared_plan_retains_every_full_optimum {N : Nat}
    (base : Fin N → Int) (mins : StatVec) (caps : StatIdx → Nat)
    (active : StatIdx → Bool) (deltas : StatIdx → Nat → Fin N → Int)
    (K k p : Nat) (_hk : k ≤ 5) (xOpt : StatVec)
    (hfeas : feasiblePrefix mins caps active k p xOpt)
    (hopt : ∀ y, feasiblePrefix mins caps active k p y →
      LexLe (evalPrefix base mins active deltas k y) (evalPrefix base mins active deltas k xOpt)) :
    ∀ i : StatIdx, i.val < k → active i = true →
      primaryOptSet base mins caps active deltas K i.val
        (prefixSpend mins active xOpt (i.val + 1)) (xOpt i - mins i) := by
  intro i hi_lt ha
  have hi5 : i.val < 5 := i.isLt
  have hi_eq : (⟨i.val, hi5⟩ : StatIdx) = i := Fin.ext rfl
  let pNext : Nat := prefixSpend mins active xOpt (i.val + 1)
  let vOpt : Nat := xOpt i - mins i
  let x' : StatVec := fun j => if j.val < i.val then xOpt j else mins j
  have hi_b : mins i ≤ xOpt i ∧ xOpt i ≤ mins i + caps i := by
    have := hfeas.1 i
    simpa [hi_lt, ha] using this
  have hspend_step : prefixSpend mins active xOpt i.val + vOpt = pNext := by
    simp only [pNext, prefixSpend, hi5, dite_true, hi_eq, ha, ite_true, vOpt]
  have hv_le : vOpt ≤ min (caps i) pNext := by omega
  have hx'_spend : prefixSpend mins active x' i.val = pNext - vOpt := by
    have heq := prefixSpend_congr mins active (x := x') (y := xOpt) (k := i.val)
      (fun j hj => by simp [x', hj])
    omega
  have hx'_feas : feasiblePrefix mins caps active i.val (pNext - vOpt) x' := by
    refine ⟨?_, hx'_spend⟩
    intro j
    by_cases hlt : j.val < i.val
    · have hj := hfeas.1 j
      simp only [x', hlt, ite_true]
      simpa [hlt, Nat.lt_trans hlt hi_lt] using hj
    · simp [x', hlt]
  refine ⟨hi5, by simpa [hi_eq] using ha, ?_, x', hx'_feas, ?_⟩
  · show vOpt ≤ min (caps ⟨i.val, hi5⟩) pNext
    rw [hi_eq]
    exact hv_le
  dsimp only
  intro y hy
  have hkey_x' :
      prefixKey K (evalPrefix base mins active deltas (i.val + 1)
        (updateStat x' ⟨i.val, hi5⟩ (mins ⟨i.val, hi5⟩ + vOpt))).metrics =
      prefixKey K (evalPrefix base mins active deltas (i.val + 1) xOpt).metrics := by
    congr 1
    funext c
    simp only [evalPrefix]
    congr 1
    refine prefixDelta_congr mins active deltas (fun j hj => ?_) c
    by_cases hji : j.val < i.val
    · have hne : j ≠ ⟨i.val, hi5⟩ := fun heq => by subst heq; omega
      simp [x', hne, hji]
    · have hjeq : j = ⟨i.val, hi5⟩ := Fin.ext (by omega)
      subst hjeq
      simp only [hi_eq, updateStat_same, vOpt]
      omega
  rw [hkey_x']
  let z : StatVec := fun j => if j.val < i.val + 1 then y j else xOpt j
  have hz_bounds : ∀ j : StatIdx,
      if j.val < k then
        if active j then mins j ≤ z j ∧ z j ≤ mins j + caps j else z j = mins j
      else z j = mins j := by
    intro j
    by_cases hlt : j.val < i.val + 1
    · simp only [z, hlt, ite_true]
      have hj := hy.1 j
      simpa [hlt, show j.val < k by omega] using hj
    · simp only [z, hlt, ite_false]
      exact hfeas.1 j
  have hz_spend : prefixSpend mins active z k = p := by
    have hsplit := prefixSpend_split mins active z xOpt (i.val + 1) k (by omega)
      (fun j h1 _ => by simp [z, show ¬(j.val < i.val + 1) by omega])
    have hz_pre : prefixSpend mins active z (i.val + 1) = prefixSpend mins active y (i.val + 1) :=
      prefixSpend_congr mins active (fun j hj => by simp [z, hj])
    have hx_p : prefixSpend mins active xOpt k = p := hfeas.2
    have hy_p : prefixSpend mins active y (i.val + 1) = pNext := hy.2
    omega
  have hz_le_xOpt : LexLe (evalPrefix base mins active deltas k z)
      (evalPrefix base mins active deltas k xOpt) :=
    hopt z ⟨hz_bounds, hz_spend⟩
  have hpref_le : VecLe (prefixKey K (evalPrefix base mins active deltas k z).metrics)
      (prefixKey K (evalPrefix base mins active deltas k xOpt).metrics) :=
    vecLe_prefixKey_of_lexLe K hz_le_xOpt
  let tail : Fin N → Int := fun c => tailDelta mins active deltas xOpt (i.val + 1) k c
  have hz_metrics : (evalPrefix base mins active deltas k z).metrics =
      fun c => (evalPrefix base mins active deltas (i.val + 1) y).metrics c + tail c := by
    funext c
    simp only [evalPrefix, tail]
    rw [prefixDelta_eq_add_tail mins active deltas z (by omega : i.val + 1 ≤ k) c]
    have hp_eq := prefixDelta_congr mins active deltas (x := z) (y := y) (k := i.val + 1)
      (fun j hj => by simp [z, hj]) c
    have ht_eq := tailDelta_congr mins active deltas (x := z) (y := xOpt) (lo := i.val + 1) (hi := k)
      (fun j h1 _ => by simp [z, show ¬(j.val < i.val + 1) by omega]) c
    rw [hp_eq, ht_eq, Int.add_assoc]
  have hx_metrics : (evalPrefix base mins active deltas k xOpt).metrics =
      fun c => (evalPrefix base mins active deltas (i.val + 1) xOpt).metrics c + tail c := by
    funext c
    simp only [evalPrefix, tail]
    rw [prefixDelta_eq_add_tail mins active deltas xOpt (by omega : i.val + 1 ≤ k) c, Int.add_assoc]
  rw [hz_metrics, hx_metrics, prefixKey_add, prefixKey_add] at hpref_le
  -- Cancel the common suffix `prefixKey K tail` by adding its negation
  let negTail : Fin K → Int := fun c => -(prefixKey K tail c)
  have hcancel : ∀ a : Fin K → Int, (fun c => (a c + prefixKey K tail c) + negTail c) = a := by
    intro a; funext c; simp [negTail]; omega
  cases hpref_le with
  | inl heq =>
    left
    have := congrArg (fun u c => u c + negTail c) heq
    simpa only [hcancel] using this
  | inr hlt =>
    right
    have := vecLt_add_right negTail hlt
    simpa only [hcancel] using this

/-! ## 6. Unique best prefix skips the secondary DP -/

/-- If `(pStar, xStar)` strictly beats every other feasible `(p, y)` within budget
    on the leading `K` numeric components, then it is the unique global optimum
    under the full key `LexLe` regardless of secondary components or stat
    tie-breaks, and `dpLayer` returns it directly at `pStar`. -/
theorem unique_best_prefix_skips_secondary_dp {N : Nat}
    (base : Fin N → Int) (mins : StatVec) (caps : StatIdx → Nat)
    (active : StatIdx → Bool) (deltas : StatIdx → Nat → Fin N → Int)
    (K budget pStar : Nat) (xStar : StatVec)
    (hfeasStar : feasiblePrefix mins caps active 5 pStar xStar)
    (hpStar : pStar ≤ budget)
    (hstrict : ∀ p y, p ≤ budget → feasiblePrefix mins caps active 5 p y →
      (p, y) ≠ (pStar, xStar) →
      VecPrefixLt K
        (evalPrefix base mins active deltas 5 y).metrics
        (evalPrefix base mins active deltas 5 xStar).metrics) :
    (∀ p y, p ≤ budget → feasiblePrefix mins caps active 5 p y →
      LexLe (evalPrefix base mins active deltas 5 y)
            (evalPrefix base mins active deltas 5 xStar)) ∧
    (∀ p y, p ≤ budget → feasiblePrefix mins caps active 5 p y →
      (∀ p' y', p' ≤ budget → feasiblePrefix mins caps active 5 p' y' →
        LexLe (evalPrefix base mins active deltas 5 y')
              (evalPrefix base mins active deltas 5 y)) →
      p = pStar ∧ y = xStar) ∧
    dpLayer base mins caps active deltas budget 5 pStar =
      some (evalPrefix base mins active deltas 5 xStar) := by
  have hdom : ∀ p y, p ≤ budget → feasiblePrefix mins caps active 5 p y →
      LexLe (evalPrefix base mins active deltas 5 y)
            (evalPrefix base mins active deltas 5 xStar) := by
    intro p y hp hy
    by_cases heq : (p, y) = (pStar, xStar)
    · have hp_eq : p = pStar := congrArg Prod.fst heq
      have hy_eq : y = xStar := congrArg Prod.snd heq
      subst hy_eq
      exact lexLe_refl _
    · exact Or.inr (lexLt_of_prefixLt (hstrict p y hp hy heq))
  have huniq : ∀ p y, p ≤ budget → feasiblePrefix mins caps active 5 p y →
      (∀ p' y', p' ≤ budget → feasiblePrefix mins caps active 5 p' y' →
        LexLe (evalPrefix base mins active deltas 5 y')
              (evalPrefix base mins active deltas 5 y)) →
      p = pStar ∧ y = xStar := by
    intro p y hp hy hmax
    by_cases heq : (p, y) = (pStar, xStar)
    · exact ⟨congrArg Prod.fst heq, congrArg Prod.snd heq⟩
    · have hlt : LexLt (evalPrefix base mins active deltas 5 y)
          (evalPrefix base mins active deltas 5 xStar) :=
        lexLt_of_prefixLt (hstrict p y hp hy heq)
      have hge := hmax pStar xStar hpStar hfeasStar
      cases hge with
      | inl hsame => rw [hsame] at hlt; exact absurd hlt (lexLt_irrefl _)
      | inr hgt => exact absurd (lexLt_trans hlt hgt) (lexLt_irrefl _)
  have hdp : dpLayer base mins caps active deltas budget 5 pStar =
      some (evalPrefix base mins active deltas 5 xStar) := by
    obtain ⟨best, hbest, hle⟩ := dpLayer_optimal base mins caps active deltas budget 5 pStar
      (Nat.le_refl 5) xStar hfeasStar hpStar
    obtain ⟨hbest_feas, hbest_eval⟩ := dpLayer_sound base mins caps active deltas budget 5 pStar
      (Nat.le_refl 5) hbest
    have hbest_max : ∀ p' y', p' ≤ budget → feasiblePrefix mins caps active 5 p' y' →
        LexLe (evalPrefix base mins active deltas 5 y')
              (evalPrefix base mins active deltas 5 best.stats) := by
      intro p' y' hp' hy'
      rw [← hbest_eval]
      exact lexLe_trans (hdom p' y' hp' hy') hle
    have hstats : best.stats = xStar := (huniq pStar best.stats hpStar hbest_feas hbest_max).2
    rw [hbest_eval, hstats] at hbest
    exact hbest
  exact ⟨hdom, huniq, hdp⟩

/-! ## 7. Fast-path equivalences for `|A| = 0`, `|A| = 1`, and `|A| = 2` -/

private theorem bestOver_congr {α : Type} {N : Nat} {f g : α → Option (LexKey N)}
    (xs : List α) (h : ∀ x ∈ xs, f x = g x) :
    bestOver f xs = bestOver g xs := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    simp only [bestOver]
    rw [h x (by simp), ih (fun y hy => h y (by simp [hy]))]

private theorem bestOver_single {α : Type} {N : Nat} (f : α → Option (LexKey N))
    (xs : List α) {x₀ : α} {k : LexKey N}
    (hmem : x₀ ∈ xs) (hx₀ : f x₀ = some k)
    (hother : ∀ x ∈ xs, x ≠ x₀ → f x = none) :
    bestOver f xs = some k := by
  obtain ⟨m, hm, _⟩ := bestOver_ge f xs hmem hx₀
  obtain ⟨x, hx_mem, hfx⟩ := bestOver_mem f xs hm
  by_cases hxx : x = x₀
  · subst hxx
    rw [hx₀] at hfx
    cases hfx
    exact hm
  · rw [hother x hx_mem hxx] at hfx
    cases hfx

private theorem dpLayer_inactive_range {N : Nat} (base : Fin N → Int) (mins : StatVec)
    (caps : StatIdx → Nat) (active : StatIdx → Bool)
    (deltas : StatIdx → Nat → Fin N → Int) (budget : Nat)
    {lo hi : Nat} (hle : lo ≤ hi) (hhi : hi ≤ 5)
    (hinact : ∀ j : StatIdx, lo ≤ j.val → j.val < hi → active j = false) (p : Nat) :
    dpLayer base mins caps active deltas budget hi p =
      dpLayer base mins caps active deltas budget lo p := by
  induction hi with
  | zero =>
    have hlo : lo = 0 := Nat.eq_zero_of_le_zero hle
    subst hlo; rfl
  | succ hi ih =>
    by_cases heq : lo = hi + 1
    · subst heq; rfl
    · have hle' : lo ≤ hi := by omega
      have hhi5 : hi < 5 := by omega
      have ha : active ⟨hi, hhi5⟩ = false := hinact ⟨hi, hhi5⟩ hle' (Nat.lt_succ_self hi)
      simp only [dpLayer, hhi5, dite_true, ha, Bool.false_eq_true, ite_false]
      exact ih hle' (Nat.le_of_lt hhi5) (fun j h1 h2 => hinact j h1 (Nat.lt_succ_of_lt h2))

private theorem dpLayer_active_from_zero {N : Nat} (base : Fin N → Int) (mins : StatVec)
    (caps : StatIdx → Nat) (active : StatIdx → Bool)
    (deltas : StatIdx → Nat → Fin N → Int) (budget : Nat)
    (i₀ : StatIdx) (ha : active i₀ = true)
    (hprev : ∀ q, dpLayer base mins caps active deltas budget i₀.val q =
      if q = 0 then some ⟨base, mins⟩ else none) (p : Nat) :
    dpLayer base mins caps active deltas budget (i₀.val + 1) p =
      if p ≤ min (caps i₀) budget then
        some ⟨fun c => base c + deltas i₀ p c, updateStat mins i₀ (mins i₀ + p)⟩
      else none := by
  have hi5 : i₀.val < 5 := i₀.isLt
  have hi_eq : (⟨i₀.val, hi5⟩ : StatIdx) = i₀ := Fin.ext rfl
  simp only [dpLayer, hi5, dite_true, hi_eq, ha, ite_true]
  let f : Nat → Option (LexKey N) := fun v =>
    (dpLayer base mins caps active deltas budget i₀.val (p - v)).map
      (fun st => ⟨fun c => st.metrics c + deltas i₀ v c, updateStat st.stats i₀ (mins i₀ + v)⟩)
  change (if p ≤ budget then bestOver f (List.range (min (caps i₀) p + 1)) else none) = _
  by_cases hpb : p ≤ budget
  · simp only [hpb, ite_true]
    by_cases hpc : p ≤ caps i₀
    · have hp_min : p ≤ min (caps i₀) budget := by omega
      simp only [hp_min, ite_true]
      apply bestOver_single f (List.range (min (caps i₀) p + 1)) (x₀ := p)
      · rw [List.mem_range]; omega
      · simp [f, hprev 0]
      · intro v _ hv_ne
        have hv_lt : v < min (caps i₀) p + 1 := by
          rename_i hmem
          exact List.mem_range.mp hmem
        have hne0 : p - v ≠ 0 := by omega
        simp [f, hprev (p - v), hne0]
    · have hnot_min : ¬(p ≤ min (caps i₀) budget) := by omega
      simp only [hnot_min, ite_false]
      rw [bestOver_eq_none_iff]
      intro v hv_mem
      have hv_lt : v < min (caps i₀) p + 1 := List.mem_range.mp hv_mem
      have hne0 : p - v ≠ 0 := by omega
      simp [f, hprev (p - v), hne0]
  · have hnot_min : ¬(p ≤ min (caps i₀) budget) := by omega
    simp [hpb, hnot_min]

/-- Fast path `|A| = 0`: when no combat stat is active, only spend `0` is reachable
    and returns `⟨base, mins⟩`. -/
theorem dp_active_zero_equiv {N : Nat} (base : Fin N → Int) (mins : StatVec)
    (caps : StatIdx → Nat) (active : StatIdx → Bool)
    (deltas : StatIdx → Nat → Fin N → Int) (budget p : Nat)
    (hzero : ∀ i : StatIdx, active i = false) :
    dpLayer base mins caps active deltas budget 5 p =
      if p = 0 then some ⟨base, mins⟩ else none := by
  rw [dpLayer_inactive_range base mins caps active deltas budget (Nat.zero_le 5) (Nat.le_refl 5)
    (fun j _ _ => hzero j)]
  rfl

/-- Fast path `|A| = 1`: when only `i₀` is active, `dpLayer` reduces to the
    closed-form single-stat lookup. -/
theorem dp_active_one_equiv {N : Nat} (base : Fin N → Int) (mins : StatVec)
    (caps : StatIdx → Nat) (active : StatIdx → Bool)
    (deltas : StatIdx → Nat → Fin N → Int) (budget p : Nat)
    (i₀ : StatIdx) (hone : ∀ i : StatIdx, active i = true ↔ i = i₀) :
    dpLayer base mins caps active deltas budget 5 p =
      if p ≤ min (caps i₀) budget then
        some ⟨fun c => base c + deltas i₀ p c, updateStat mins i₀ (mins i₀ + p)⟩
      else none := by
  have ha : active i₀ = true := (hone i₀).mpr rfl
  have hinact : ∀ j : StatIdx, j ≠ i₀ → active j = false := by
    intro j hj
    cases hb : active j
    · rfl
    · exact absurd ((hone j).mp hb) hj
  have hprev : ∀ q, dpLayer base mins caps active deltas budget i₀.val q =
      if q = 0 then some ⟨base, mins⟩ else none := by
    intro q
    rw [dpLayer_inactive_range base mins caps active deltas budget (Nat.zero_le i₀.val)
      (Nat.le_of_lt i₀.isLt) (fun j _ hj => hinact j (fun heq => by subst heq; omega))]
    rfl
  rw [dpLayer_inactive_range base mins caps active deltas budget (show i₀.val + 1 ≤ 5 by omega)
    (Nat.le_refl 5) (fun j h1 _ => hinact j (fun heq => by subst heq; omega))]
  exact dpLayer_active_from_zero base mins caps active deltas budget i₀ ha hprev p

/-- Fast path `|A| = 2`: when only `i₁ < i₂` are active, `dpLayer` reduces to a
    single 1D scan over `v₂ ∈ 0..min (caps i₂) p` with `v₁ = p - v₂ ≤ caps i₁`. -/
theorem dp_active_two_equiv {N : Nat} (base : Fin N → Int) (mins : StatVec)
    (caps : StatIdx → Nat) (active : StatIdx → Bool)
    (deltas : StatIdx → Nat → Fin N → Int) (budget p : Nat)
    (i₁ i₂ : StatIdx) (hlt : i₁ < i₂)
    (htwo : ∀ i : StatIdx, active i = true ↔ i = i₁ ∨ i = i₂) :
    dpLayer base mins caps active deltas budget 5 p =
      if p ≤ budget then
        bestOver (fun v₂ =>
          let v₁ := p - v₂
          if v₁ ≤ caps i₁ then
            some ⟨fun c => base c + deltas i₁ v₁ c + deltas i₂ v₂ c,
                  updateStat (updateStat mins i₁ (mins i₁ + v₁)) i₂ (mins i₂ + v₂)⟩
          else none)
          (List.range (min (caps i₂) p + 1))
      else none := by
  have ha₁ : active i₁ = true := (htwo i₁).mpr (Or.inl rfl)
  have ha₂ : active i₂ = true := (htwo i₂).mpr (Or.inr rfl)
  have hinact : ∀ j : StatIdx, j ≠ i₁ → j ≠ i₂ → active j = false := by
    intro j h1 h2
    cases hb : active j
    · rfl
    · rcases (htwo j).mp hb with heq | heq
      · exact absurd heq h1
      · exact absurd heq h2
  have hprev₁ : ∀ q, dpLayer base mins caps active deltas budget i₁.val q =
      if q = 0 then some ⟨base, mins⟩ else none := by
    intro q
    rw [dpLayer_inactive_range base mins caps active deltas budget (Nat.zero_le i₁.val)
      (Nat.le_of_lt i₁.isLt)
      (fun j _ hj => hinact j
        (fun heq => by have := congrArg Fin.val heq; omega)
        (fun heq => by have := congrArg Fin.val heq; have : i₁.val < i₂.val := hlt; omega))]
    rfl
  have hafter₁ : ∀ q, dpLayer base mins caps active deltas budget i₂.val q =
      if q ≤ min (caps i₁) budget then
        some ⟨fun c => base c + deltas i₁ q c, updateStat mins i₁ (mins i₁ + q)⟩
      else none := by
    intro q
    rw [dpLayer_inactive_range base mins caps active deltas budget
      (show i₁.val + 1 ≤ i₂.val by have : i₁.val < i₂.val := hlt; omega)
      (Nat.le_of_lt i₂.isLt)
      (fun j h1 h2 => hinact j
        (fun heq => by have := congrArg Fin.val heq; omega)
        (fun heq => by have := congrArg Fin.val heq; omega))]
    exact dpLayer_active_from_zero base mins caps active deltas budget i₁ ha₁ hprev₁ q
  rw [dpLayer_inactive_range base mins caps active deltas budget
    (show i₂.val + 1 ≤ 5 by omega) (Nat.le_refl 5)
    (fun j h1 _ => hinact j
      (fun heq => by have := congrArg Fin.val heq; have : i₁.val < i₂.val := hlt; omega)
      (fun heq => by have := congrArg Fin.val heq; omega))]
  have hi₂5 : i₂.val < 5 := i₂.isLt
  have hi₂_eq : (⟨i₂.val, hi₂5⟩ : StatIdx) = i₂ := Fin.ext rfl
  simp only [dpLayer, hi₂5, dite_true, hi₂_eq, ha₂, ite_true]
  by_cases hpb : p ≤ budget
  · simp only [hpb, ite_true]
    apply bestOver_congr
    intro v₂ _
    rw [hafter₁ (p - v₂)]
    have hiff : (p - v₂ ≤ min (caps i₁) budget) ↔ (p - v₂ ≤ caps i₁) := by omega
    by_cases hcap : p - v₂ ≤ caps i₁
    · have hmin : p - v₂ ≤ min (caps i₁) budget := hiff.mpr hcap
      simp [hcap, hmin]
    · have hnotmin : ¬(p - v₂ ≤ min (caps i₁) budget) := fun h => hcap (hiff.mp h)
      simp [hcap, hnotmin]
  · simp [hpb]

end EldenRingOpt
