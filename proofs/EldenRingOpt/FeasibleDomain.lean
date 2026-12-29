/-
  Formalization of the feasible spend domain and lexicographically minimal
  inactive-stat completion (`docs/design/optimizer-math.md` §2 and
  `core/er_optimizer_core/src/optimizer/preparation.rs::fill_inactive_stats`).

  Pure Lean 4 (`Init` only), zero `sorry`, zero custom axioms.
-/
import EldenRingOpt.Basic

namespace EldenRingOpt

/-! ## 1. Active/inactive capacities, spend, and feasible interval -/

/-- Total remaining capacity summed over a list of inactive stats. -/
def inactiveCapOn (b : Bounds) (active : StatIdx → Bool) (idxs : List StatIdx) : Nat :=
  (idxs.map (fun i => if active i then 0 else b.cap i)).sum

/-- Total points spent above `b.mins` summed over a list of inactive stats. -/
def inactiveSpentOn (b : Bounds) (active : StatIdx → Bool) (x : StatVec)
    (idxs : List StatIdx) : Nat :=
  (idxs.map (fun i => if active i then 0 else x i - b.mins i)).sum

/-- Total remaining capacity of active combat stats (`C_A`). -/
def activeCap (b : Bounds) (active : StatIdx → Bool) : Nat :=
  ((List.finRange 5).map (fun i => if active i then b.cap i else 0)).sum

/-- Total remaining capacity of inactive combat stats (`C_I`). -/
def inactiveCap (b : Bounds) (active : StatIdx → Bool) : Nat :=
  ((List.finRange 5).map (fun i => if active i then 0 else b.cap i)).sum

/-- Points spent above `b.mins` on active combat stats. -/
def activeSpent (b : Bounds) (active : StatIdx → Bool) (x : StatVec) : Nat :=
  ((List.finRange 5).map (fun i => if active i then x i - b.mins i else 0)).sum

/-- Points spent above `b.mins` on inactive combat stats. -/
def inactiveSpent (b : Bounds) (active : StatIdx → Bool) (x : StatVec) : Nat :=
  ((List.finRange 5).map (fun i => if active i then 0 else x i - b.mins i)).sum

/-- Minimum feasible active-stat spend `p_min = max(0, R - C_I)` (truncated `Nat` subtraction). -/
def pMin (b : Bounds) (active : StatIdx → Bool) (R : Nat) : Nat :=
  R - inactiveCap b active

/-- Maximum feasible active-stat spend `p_max = min(R, C_A)`. -/
def pMax (b : Bounds) (active : StatIdx → Bool) (R : Nat) : Nat :=
  min R (activeCap b active)

/-- Active-set soundness obligation: any two in-bounds allocations agreeing on
    all active stats produce identical numeric comparison vectors. -/
def ActiveSound {N : Nat} (b : Bounds) (active : StatIdx → Bool)
    (M : StatVec → Fin N → Int) : Prop :=
  ∀ x y : StatVec, inBounds b x → inBounds b y →
    (∀ i : StatIdx, active i = true → x i = y i) →
    M x = M y

/-! ## 2. Partition identities and bounds -/

private theorem inactiveCap_eq_inactiveCapOn (b : Bounds) (active : StatIdx → Bool) :
    inactiveCap b active = inactiveCapOn b active (List.finRange 5) := rfl

private theorem inactiveSpent_eq_inactiveSpentOn (b : Bounds) (active : StatIdx → Bool)
    (x : StatVec) :
    inactiveSpent b active x = inactiveSpentOn b active x (List.finRange 5) := rfl

private theorem activeCap_eq_inactiveCap_not (b : Bounds) (active : StatIdx → Bool) :
    activeCap b active = inactiveCap b (fun i => !active i) := by
  simp only [activeCap, inactiveCap]
  congr 1
  apply List.map_congr_left
  intro i _
  by_cases h : active i = true <;> simp [h]

private theorem activeSpent_eq_inactiveSpent_not (b : Bounds) (active : StatIdx → Bool)
    (x : StatVec) :
    activeSpent b active x = inactiveSpent b (fun i => !active i) x := by
  simp only [activeSpent, inactiveSpent]
  congr 1
  apply List.map_congr_left
  intro i _
  by_cases h : active i = true <;> simp [h]

private theorem listSum_ite_add {α : Type} (xs : List α) (p : α → Bool) (f : α → Nat) :
    (xs.map (fun x => if p x then f x else 0)).sum +
    (xs.map (fun x => if p x then 0 else f x)).sum =
    (xs.map f).sum := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    simp only [List.map_cons, List.sum_cons]
    cases p x <;> simp <;> omega

theorem activeCap_add_inactiveCap (b : Bounds) (active : StatIdx → Bool) :
    activeCap b active + inactiveCap b active = b.totalCap := by
  exact listSum_ite_add (List.finRange 5) active b.cap

theorem activeSpent_add_inactiveSpent (b : Bounds) (active : StatIdx → Bool) (x : StatVec) :
    activeSpent b active x + inactiveSpent b active x = spent b x := by
  exact listSum_ite_add (List.finRange 5) active (fun i => x i - b.mins i)

theorem feasible_interval_nonempty (b : Bounds) (active : StatIdx → Bool) {R : Nat}
    (hR : R ≤ b.totalCap) :
    pMin b active R ≤ pMax b active R := by
  have hcap := activeCap_add_inactiveCap b active
  simp only [pMin, pMax]
  omega

private theorem inactiveSpentOn_le_capOn {b : Bounds} {active : StatIdx → Bool}
    {x : StatVec} {idxs : List StatIdx}
    (hx : ∀ i ∈ idxs, active i = false → b.mins i ≤ x i ∧ x i ≤ b.maxs i) :
    inactiveSpentOn b active x idxs ≤ inactiveCapOn b active idxs := by
  apply listSumNat_le_of_forall_le
  intro i hi
  cases ha : active i with
  | true => simp
  | false =>
    have hhi := (hx i hi ha).2
    simp only [Bool.false_eq_true, ↓reduceIte, Bounds.cap]
    omega

theorem activeSpent_le_activeCap {b : Bounds} {active : StatIdx → Bool} {x : StatVec}
    (hx : inBounds b x) :
    activeSpent b active x ≤ activeCap b active := by
  apply listSumNat_le_of_forall_le
  intro i _
  cases active i with
  | false => simp
  | true =>
    have hhi := (hx i).2
    simp only [↓reduceIte, Bounds.cap]
    omega

theorem inactiveSpent_le_inactiveCap {b : Bounds} {active : StatIdx → Bool} {x : StatVec}
    (hx : inBounds b x) :
    inactiveSpent b active x ≤ inactiveCap b active := by
  exact inactiveSpentOn_le_capOn (fun i _ _ => hx i)

private theorem inactiveSpentOn_congr (b : Bounds) (active : StatIdx → Bool)
    {x y : StatVec} {idxs : List StatIdx}
    (h : ∀ i ∈ idxs, active i = false → x i = y i) :
    inactiveSpentOn b active x idxs = inactiveSpentOn b active y idxs := by
  simp only [inactiveSpentOn]
  congr 1
  apply List.map_congr_left
  intro i hi
  cases ha : active i with
  | true => simp
  | false => simp [h i hi ha]

private theorem activeSpent_congr (b : Bounds) (active : StatIdx → Bool)
    {x y : StatVec} (h : ∀ i : StatIdx, active i = true → x i = y i) :
    activeSpent b active x = activeSpent b active y := by
  simp only [activeSpent]
  congr 1
  apply List.map_congr_left
  intro i _
  cases ha : active i with
  | false => simp
  | true => simp [h i ha]

/-! ## 3. Canonical inactive-stat fill (`preparation.rs::fill_inactive_stats`) -/

/-- Recursive worker processing stats in the given list order, allocating each
    inactive stat only the portion of `rem` that later inactive stats cannot hold. -/
def fillInactiveList (b : Bounds) (active : StatIdx → Bool) :
    List StatIdx → StatVec → Nat → StatVec
  | [], cur, _ => cur
  | i :: rest, cur, rem =>
    if active i then
      fillInactiveList b active rest cur rem
    else
      let laterCap := inactiveCapOn b active rest
      let cap := min (b.cap i) rem
      let add := min (rem - laterCap) cap
      fillInactiveList b active rest (updateStat cur i (b.mins i + add)) (rem - add)

/-- Functional mirror of `core/er_optimizer_core/src/optimizer/preparation.rs::fill_inactive_stats`.
    Assigns `q` points to inactive stats in ascending index order (`0..4`), letting
    later inactive stats absorb as much as possible so earlier stats stay minimal. -/
def fillInactive (b : Bounds) (active : StatIdx → Bool) (base : StatVec) (q : Nat) : StatVec :=
  fillInactiveList b active (List.finRange 5) base q

private theorem fillInactiveList_eq_of_not_mem (b : Bounds) (active : StatIdx → Bool)
    (idxs : List StatIdx) (cur : StatVec) (rem : Nat) {j : StatIdx} (hj : j ∉ idxs) :
    fillInactiveList b active idxs cur rem j = cur j := by
  induction idxs generalizing cur rem with
  | nil => rfl
  | cons i rest ih =>
    have hji : j ≠ i := fun h => hj (by simp [h])
    have hjr : j ∉ rest := fun h => hj (by simp [h])
    simp only [fillInactiveList]
    split
    · exact ih cur rem hjr
    · rw [ih _ _ hjr, updateStat_ne cur hji]

private theorem fillInactiveList_eq_of_active (b : Bounds) (active : StatIdx → Bool)
    (idxs : List StatIdx) (cur : StatVec) (rem : Nat) {j : StatIdx} (ha : active j = true) :
    fillInactiveList b active idxs cur rem j = cur j := by
  induction idxs generalizing cur rem with
  | nil => rfl
  | cons i rest ih =>
    simp only [fillInactiveList]
    by_cases hai : active i = true
    · simp only [hai, ↓reduceIte]
      exact ih cur rem
    · have hji : j ≠ i := fun h => hai (h ▸ ha)
      simp only [hai, Bool.false_eq_true, ↓reduceIte]
      rw [ih _ _, updateStat_ne cur hji]

private theorem fillInactiveList_valid (b : Bounds) (active : StatIdx → Bool)
    (idxs : List StatIdx) (cur : StatVec) (rem : Nat)
    (hnd : idxs.Nodup) (hrem : rem ≤ inactiveCapOn b active idxs) :
    let out := fillInactiveList b active idxs cur rem
    (∀ i ∈ idxs, active i = false → b.mins i ≤ out i ∧ out i ≤ b.maxs i) ∧
    inactiveSpentOn b active out idxs = rem := by
  induction idxs generalizing cur rem with
  | nil =>
    simp [fillInactiveList, inactiveCapOn, inactiveSpentOn] at hrem ⊢
    exact hrem.symm
  | cons i rest ih =>
    rw [List.nodup_cons] at hnd
    obtain ⟨hi_not_mem, hnd_rest⟩ := hnd
    cases ha : active i with
    | true =>
      have hrem' : rem ≤ inactiveCapOn b active rest := by
        simpa [inactiveCapOn, ha] using hrem
      obtain ⟨hb_rest, hs_rest⟩ := ih cur rem hnd_rest hrem'
      refine ⟨?_, ?_⟩
      · intro j hj hja
        cases List.mem_cons.mp hj with
        | inl hji => subst hji; rw [ha] at hja; cases hja
        | inr hjr => exact by simpa [fillInactiveList, ha] using hb_rest j hjr hja
      · simpa [fillInactiveList, ha, inactiveSpentOn] using hs_rest
    | false =>
      let laterCap := inactiveCapOn b active rest
      let cap := min (b.cap i) rem
      let add := min (rem - laterCap) cap
      have hcap_le : rem ≤ b.cap i + laterCap := by
        simpa [inactiveCapOn, ha, laterCap] using hrem
      have hadd_cap : add ≤ b.cap i := by dsimp [add, cap]; omega
      have hadd_rem : add ≤ rem := by dsimp [add, cap]; omega
      have hrem_rest : rem - add ≤ laterCap := by dsimp [add, cap]; omega
      let cur' := updateStat cur i (b.mins i + add)
      let rem' := rem - add
      obtain ⟨hb_rest, hs_rest⟩ := ih cur' rem' hnd_rest hrem_rest
      have hout_i : fillInactiveList b active (i :: rest) cur rem i = b.mins i + add := by
        simp only [fillInactiveList, ha, Bool.false_eq_true, ↓reduceIte]
        rw [fillInactiveList_eq_of_not_mem b active rest cur' rem' hi_not_mem]
        exact updateStat_same cur i (b.mins i + add)
      have hle_i := b.le_max i
      refine ⟨?_, ?_⟩
      · intro j hj hja
        cases List.mem_cons.mp hj with
        | inl hji =>
          subst hji
          rw [hout_i]
          simp only [Bounds.cap] at hadd_cap
          omega
        | inr hjr =>
          simpa [fillInactiveList, ha] using hb_rest j hjr hja
      · simp only [inactiveSpentOn, List.map_cons, List.sum_cons, ha, Bool.false_eq_true,
          ↓reduceIte]
        have heq_out :
            fillInactiveList b active (i :: rest) cur rem =
            fillInactiveList b active rest cur' rem' := by
          simp [fillInactiveList, ha, cur', rem', laterCap, cap, add]
        rw [hout_i, heq_out]
        have hsum_rest : inactiveSpentOn b active (fillInactiveList b active rest cur' rem') rest = rem' :=
          hs_rest
        dsimp only [inactiveSpentOn] at hsum_rest
        omega

/-- For any `q ≤ inactiveCap b active`, `fillInactive` preserves active stats,
    keeps all inactive stats inside `[b.mins, b.maxs]`, and spends exactly `q`
    inactive points. -/
theorem fillInactive_valid (b : Bounds) (active : StatIdx → Bool) (base : StatVec) (q : Nat)
    (hq : q ≤ inactiveCap b active) :
    let out := fillInactive b active base q
    (∀ i : StatIdx, active i = true → out i = base i) ∧
    (∀ i : StatIdx, active i = false → b.mins i ≤ out i ∧ out i ≤ b.maxs i) ∧
    inactiveSpent b active out = q := by
  have hnd : (List.finRange 5).Nodup := by decide
  obtain ⟨hbounds, hspent⟩ :=
    fillInactiveList_valid b active (List.finRange 5) base q hnd hq
  refine ⟨?_, ?_, ?_⟩
  · intro i hi
    exact fillInactiveList_eq_of_active b active (List.finRange 5) base q hi
  · intro i hi
    exact hbounds i (List.mem_finRange i) hi
  · exact hspent

private theorem fillInactiveList_lex_min (b : Bounds) (active : StatIdx → Bool)
    (idxs : List StatIdx) (cur x : StatVec) (rem : Nat)
    (hpw : idxs.Pairwise (· < ·))
    (hrem : rem ≤ inactiveCapOn b active idxs)
    (hx_inact : ∀ i ∈ idxs, active i = false → b.mins i ≤ x i ∧ x i ≤ b.maxs i)
    (hx_spent : inactiveSpentOn b active x idxs = rem) :
    let out := fillInactiveList b active idxs cur rem
    (∀ i ∈ idxs, active i = false → out i = x i) ∨
    (∃ i ∈ idxs, active i = false ∧
      (∀ j ∈ idxs, j < i → active j = false → out j = x j) ∧
      out i < x i) := by
  induction idxs generalizing cur rem with
  | nil => exact Or.inl (fun _ h => nomatch h)
  | cons i rest ih =>
    rw [List.pairwise_cons] at hpw
    obtain ⟨hi_lt_rest, hpw_rest⟩ := hpw
    have hi_not_mem : i ∉ rest := fun h => Nat.lt_irrefl i.val (hi_lt_rest i h)
    cases ha : active i with
    | true =>
      have hrem' : rem ≤ inactiveCapOn b active rest := by
        simpa [inactiveCapOn, ha] using hrem
      have hx_rest : ∀ j ∈ rest, active j = false → b.mins j ≤ x j ∧ x j ≤ b.maxs j :=
        fun j hj => hx_inact j (by simp [hj])
      have hx_spent' : inactiveSpentOn b active x rest = rem := by
        simpa [inactiveSpentOn, ha] using hx_spent
      rcases ih cur rem hpw_rest hrem' hx_rest hx_spent' with heq | ⟨k, hk, hka, hprev, hlt⟩
      · refine Or.inl (fun j hj hja => ?_)
        cases List.mem_cons.mp hj with
        | inl hji => subst hji; rw [ha] at hja; cases hja
        | inr hjr => simpa [fillInactiveList, ha] using heq j hjr hja
      · refine Or.inr ⟨k, by simp [hk], hka, ?_, by simpa [fillInactiveList, ha] using hlt⟩
        intro j hj hjk hja
        cases List.mem_cons.mp hj with
        | inl hji => subst hji; rw [ha] at hja; cases hja
        | inr hjr => simpa [fillInactiveList, ha] using hprev j hjr hjk hja
    | false =>
      let laterCap := inactiveCapOn b active rest
      let cap := min (b.cap i) rem
      let add := min (rem - laterCap) cap
      have hcap_le : rem ≤ b.cap i + laterCap := by
        simpa [inactiveCapOn, ha, laterCap] using hrem
      have hadd_cap : add ≤ b.cap i := by dsimp [add, cap]; omega
      have hadd_rem : add ≤ rem := by dsimp [add, cap]; omega
      have hrem_rest : rem - add ≤ laterCap := by dsimp [add, cap]; omega
      have hx_i := hx_inact i (by simp) ha
      have hx_rest : ∀ j ∈ rest, active j = false → b.mins j ≤ x j ∧ x j ≤ b.maxs j :=
        fun j hj => hx_inact j (by simp [hj])
      have hrest_spent_le : inactiveSpentOn b active x rest ≤ laterCap :=
        inactiveSpentOn_le_capOn hx_rest
      have hsplit : (x i - b.mins i) + inactiveSpentOn b active x rest = rem := by
        simpa [inactiveSpentOn, ha] using hx_spent
      have hadd_le_xi : add ≤ x i - b.mins i := by dsimp [add, cap]; omega
      let cur' := updateStat cur i (b.mins i + add)
      let rem' := rem - add
      have heq_out :
          fillInactiveList b active (i :: rest) cur rem =
          fillInactiveList b active rest cur' rem' := by
        simp [fillInactiveList, ha, cur', rem', laterCap, cap, add]
      have hout_i : fillInactiveList b active (i :: rest) cur rem i = b.mins i + add := by
        rw [heq_out, fillInactiveList_eq_of_not_mem b active rest cur' rem' hi_not_mem]
        exact updateStat_same cur i (b.mins i + add)
      by_cases hlt_i : b.mins i + add < x i
      · refine Or.inr ⟨i, by simp, ha, ?_, by rw [hout_i]; exact hlt_i⟩
        intro j hj hji _
        cases List.mem_cons.mp hj with
        | inl heq => subst heq; exact absurd hji (Fin.lt_irrefl _)
        | inr hjr => exact absurd (Fin.lt_trans hji (hi_lt_rest j hjr)) (Fin.lt_irrefl _)
      · have hout_eq_xi : b.mins i + add = x i := by omega
        have hx_spent_rest : inactiveSpentOn b active x rest = rem' := by omega
        rcases ih cur' rem' hpw_rest hrem_rest hx_rest hx_spent_rest with
          heq | ⟨k, hk, hka, hprev, hlt⟩
        · refine Or.inl (fun j hj hja => ?_)
          cases List.mem_cons.mp hj with
          | inl hji => subst hji; rw [hout_i, hout_eq_xi]
          | inr hjr => rw [heq_out]; exact heq j hjr hja
        · refine Or.inr ⟨k, by simp [hk], hka, ?_, by rw [heq_out]; exact hlt⟩
          intro j hj hjk hja
          cases List.mem_cons.mp hj with
          | inl hji => subst hji; rw [hout_i, hout_eq_xi]
          | inr hjr => rw [heq_out]; exact hprev j hjr hjk hja

/-- `fillInactive` produces the unique lexicographically smallest vector among
    all allocations matching `base` on active stats, staying in bounds on inactive
    stats, and spending `q` inactive points. -/
theorem fillInactive_lex_min (b : Bounds) (active : StatIdx → Bool) (base x : StatVec) (q : Nat)
    (hq : q ≤ inactiveCap b active)
    (hx_act : ∀ i : StatIdx, active i = true → x i = base i)
    (hx_inact : ∀ i : StatIdx, active i = false → b.mins i ≤ x i ∧ x i ≤ b.maxs i)
    (hx_spent : inactiveSpent b active x = q) :
    StatLe (fillInactive b active base q) x := by
  have hpw : (List.finRange 5).Pairwise (· < ·) := by decide
  have hout_act : ∀ i : StatIdx, active i = true → fillInactive b active base q i = x i := by
    intro i hi
    rw [fillInactive, fillInactiveList_eq_of_active b active (List.finRange 5) base q hi,
      hx_act i hi]
  rcases fillInactiveList_lex_min b active (List.finRange 5) base x q hpw hq
      (fun i _ hi => hx_inact i hi) hx_spent with heq | ⟨i, _, _, hprev, hlt⟩
  · left
    funext j
    cases ha : active j with
    | true => exact hout_act j ha
    | false => exact heq j (List.mem_finRange j) ha
  · right
    refine ⟨i, ?_, hlt⟩
    intro j hj
    cases ha : active j with
    | true => exact hout_act j ha
    | false => exact hprev j (List.mem_finRange j) hj ha

/-! ## 4. Exact characterization of the feasible active-spend interval -/

/-- Exact characterization of feasible active-stat spends for total budget `R`:
    `p` lies in `[pMin, pMax]` if and only if some in-bounds allocation spends
    `R` total points and `p` active points. -/
theorem feasible_spend_iff (b : Bounds) (active : StatIdx → Bool) (R p : Nat) :
    (pMin b active R ≤ p ∧ p ≤ pMax b active R) ↔
    ∃ x : StatVec, inBounds b x ∧ spent b x = R ∧ activeSpent b active x = p := by
  constructor
  · rintro ⟨hlo, hhi⟩
    simp only [pMin, pMax] at hlo hhi
    have hp_R : p ≤ R := by omega
    have hp_act : p ≤ activeCap b active := by omega
    have hq_inact : R - p ≤ inactiveCap b active := by omega
    let x₁ := fillInactive b active b.mins (R - p)
    obtain ⟨_, hx1_inact, hx1_spent⟩ := fillInactive_valid b active b.mins (R - p) hq_inact
    let notActive : StatIdx → Bool := fun i => !active i
    have hp_not : p ≤ inactiveCap b notActive := by
      rwa [← activeCap_eq_inactiveCap_not]
    let x := fillInactive b notActive x₁ p
    obtain ⟨hx_pres, hx_act, hx_spent⟩ := fillInactive_valid b notActive x₁ p hp_not
    have hx_inact_eq : ∀ i : StatIdx, active i = false → x i = x₁ i := by
      intro i hi
      exact hx_pres i (by simp [notActive, hi])
    have hx_bounds : inBounds b x := by
      intro i
      cases ha : active i with
      | true => exact hx_act i (by simp [notActive, ha])
      | false =>
        rw [hx_inact_eq i ha]
        exact hx1_inact i ha
    have hx_act_spent : activeSpent b active x = p := by
      rw [activeSpent_eq_inactiveSpent_not]
      exact hx_spent
    have hx_inact_spent : inactiveSpent b active x = R - p := by
      rw [inactiveSpent_eq_inactiveSpentOn,
        inactiveSpentOn_congr b active (fun i _ hi => hx_inact_eq i hi),
        ← inactiveSpent_eq_inactiveSpentOn]
      exact hx1_spent
    have hx_total : spent b x = R := by
      rw [← activeSpent_add_inactiveSpent b active x, hx_act_spent, hx_inact_spent]
      omega
    exact ⟨x, hx_bounds, hx_total, hx_act_spent⟩
  · rintro ⟨x, hx, hR, hp⟩
    have hsum := activeSpent_add_inactiveSpent b active x
    have hact_le := activeSpent_le_activeCap (active := active) hx
    have hinact_le := inactiveSpent_le_inactiveCap (active := active) hx
    simp only [pMin, pMax]
    omega

/-! ## 5. Optimality preservation of `fillInactive` -/

/-- Under active-set soundness, replacing any in-bounds allocation `x` spending `R`
    points with its canonical inactive completion preserves feasibility and budget,
    and can only preserve or improve the full optimizer key `LexKey`. -/
theorem inactive_completion_preserves_opt {N : Nat} (b : Bounds) (active : StatIdx → Bool)
    (M : StatVec → Fin N → Int) (hS : ActiveSound b active M)
    (x : StatVec) (R : Nat) (hx : inBounds b x) (hR : spent b x = R) :
    let p := activeSpent b active x
    let y := fillInactive b active x (R - p)
    inBounds b y ∧ spent b y = R ∧ LexLe ⟨M x, x⟩ ⟨M y, y⟩ := by
  dsimp only
  let p := activeSpent b active x
  let y := fillInactive b active x (R - p)
  have hsum : p + inactiveSpent b active x = R := by
    rw [← hR]
    exact activeSpent_add_inactiveSpent b active x
  have hq_eq : R - p = inactiveSpent b active x := by omega
  have hq_le : R - p ≤ inactiveCap b active := by
    rw [hq_eq]
    exact inactiveSpent_le_inactiveCap hx
  obtain ⟨hy_act, hy_inact, hy_inact_spent⟩ := fillInactive_valid b active x (R - p) hq_le
  have hy_bounds : inBounds b y := by
    intro i
    cases ha : active i with
    | true =>
      change b.mins i ≤ fillInactive b active x (R - p) i ∧
        fillInactive b active x (R - p) i ≤ b.maxs i
      rw [hy_act i ha]
      exact hx i
    | false => exact hy_inact i ha
  have hy_act_spent : activeSpent b active y = p :=
    activeSpent_congr b active hy_act
  have hy_spent : spent b y = R := by
    rw [← activeSpent_add_inactiveSpent b active y, hy_act_spent, hy_inact_spent]
    omega
  have hM : M x = M y :=
    hS x y hx hy_bounds (fun i hi => (hy_act i hi).symm)
  have hstat : StatLe y x :=
    fillInactive_lex_min b active x x (R - p) hq_le
      (fun _ _ => rfl) (fun i _ => hx i) hq_eq.symm
  refine ⟨hy_bounds, hy_spent, ?_⟩
  cases hstat with
  | inl heq =>
    left
    exact LexKey.ext hM heq.symm
  | inr hlt =>
    right
    exact Or.inr ⟨hM, hlt⟩

/-! ## 6. Closed-form inclusion-exclusion counting (`optimizer/counting.rs`) -/

/-- Exact binomial coefficient `C(n, k)` (Pascal recurrence, `Init`-only). -/
def binom : Nat → Nat → Nat
  | _, 0 => 1
  | 0, _ + 1 => 0
  | n + 1, k + 1 => binom n k + binom n (k + 1)

theorem binom_eq_zero_of_lt {n k : Nat} (h : n < k) : binom n k = 0 := by
  induction n generalizing k with
  | zero =>
    cases k with
    | zero => omega
    | succ _ => rfl
  | succ n ih =>
    cases k with
    | zero => omega
    | succ k' =>
      simp only [binom]
      rw [ih (by omega), ih (by omega)]

theorem binom_self (n : Nat) : binom n n = 1 := by
  induction n with
  | zero => rfl
  | succ n ih =>
    simp only [binom, ih, binom_eq_zero_of_lt (Nat.lt_succ_self n)]

/-- Hockey-stick identity: `∑_{k=0}^{n} C(k + m, m) = C(n + m + 1, m + 1)`. -/
theorem binomial_prefix_sum (n m : Nat) :
    ((List.range (n + 1)).map (fun k => binom (k + m) m)).sum =
      binom (n + m + 1) (m + 1) := by
  induction n with
  | zero =>
    simp [binom_self]
  | succ n ih =>
    rw [List.range_succ, List.map_append, List.sum_append,
      List.map_singleton, List.sum_singleton, ih]
    have h1 : n + 1 + m + 1 = (n + m + 1) + 1 := by omega
    have h2 : n + 1 + m = n + m + 1 := by omega
    rw [h1, h2]
    have hp : binom ((n + m + 1) + 1) (m + 1) =
        binom (n + m + 1) m + binom (n + m + 1) (m + 1) := rfl
    rw [hp]
    omega

/-- Signed binomial coefficient matching `counting.rs::binom_le5`: `0` when `n < k`. -/
def binomInt (n : Int) (k : Nat) : Int :=
  if n < (k : Int) then 0 else (binom n.toNat k : Int)

/-- Number of tuples `x` with `0 ≤ x_i ≤ c_i` and `∑ x_i = p`. -/
def exactCount : List Nat → Nat → Nat
  | [], p => if p = 0 then 1 else 0
  | c :: rest, p =>
    ((List.range (min c p + 1)).map (fun x => exactCount rest (p - x))).sum

/-- Cumulative count of tuples `x` with `0 ≤ x_i ≤ c_i` and `∑ x_i ≤ t`. -/
def boundedCount : List Nat → Nat → Nat
  | [], _ => 1
  | c :: rest, t =>
    ((List.range (min c t + 1)).map (fun x => boundedCount rest (t - x))).sum

/-- Recursive alternating subset sum
    `∑_{S ⊆ caps} (-1)^|S| * C(t - ∑_{i∈S}(c_i + 1) + k, k)`. -/
def inclExclAux (k : Nat) : List Nat → Int → Int
  | [], t => binomInt (t + (k : Int)) k
  | c :: rest, t =>
    inclExclAux k rest t - inclExclAux k rest (t - ((c + 1) : Int))

/-- Closed-form inclusion-exclusion count for `caps` and upper bound `t`. -/
def inclExclCount (caps : List Nat) (t : Nat) : Int :=
  inclExclAux caps.length caps (t : Int)

/-- Explicit bitmask alternating subset sum mirroring `counting.rs::cumulative`. -/
def inclExclMaskAux (k : Nat) (caps : List Nat) (t : Int) : Int :=
  ((List.range (2 ^ caps.length)).map (fun mask =>
    let excess := ((List.range caps.length).map (fun i =>
      if (mask / 2 ^ i) % 2 = 1 then caps.getD i 0 + 1 else 0)).sum
    let ones := ((List.range caps.length).map (fun i =>
      if (mask / 2 ^ i) % 2 = 1 then 1 else 0)).sum
    (if ones % 2 = 0 then (1 : Int) else -1) *
      binomInt (t - (excess : Int) + (k : Int)) k)).sum

/-- Bitmask inclusion-exclusion count for `caps` and upper bound `t`. -/
def inclExclMaskCount (caps : List Nat) (t : Nat) : Int :=
  inclExclMaskAux caps.length caps (t : Int)

private theorem listSumInt_sub (xs : List Nat) (f g : Nat → Int) :
    (xs.map (fun x => f x - g x)).sum = (xs.map f).sum - (xs.map g).sum := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    simp only [List.map_cons, List.sum_cons, ih]
    omega

private theorem listSumNat_cast (xs : List Nat) (f : Nat → Nat) :
    ((xs.map f).sum : Int) = (xs.map (fun x => (f x : Int))).sum := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    simp only [List.map_cons, List.sum_cons, Int.natCast_add, ih]

private theorem listSumNat_eq_zero (xs : List Nat) (f : Nat → Nat)
    (h : ∀ x ∈ xs, f x = 0) :
    (xs.map f).sum = 0 := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    simp only [List.map_cons, List.sum_cons]
    rw [h x (by simp), ih (fun y hy => h y (by simp [hy]))]

private theorem listSumInt_eq_zero (xs : List Nat) (f : Nat → Int)
    (h : ∀ x ∈ xs, f x = 0) :
    (xs.map f).sum = 0 := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    simp only [List.map_cons, List.sum_cons]
    rw [h x (by simp), ih (fun y hy => h y (by simp [hy]))]
    simp

private theorem listSumNat_range_reverse (n : Nat) (f : Nat → Nat) :
    ((List.range (n + 1)).map (fun x => f (n - x))).sum =
      ((List.range (n + 1)).map f).sum := by
  induction n with
  | zero => simp
  | succ n ih =>
    have h1 :
        ((List.range (n + 2)).map (fun x => f (n + 1 - x))).sum =
        f (n + 1) + ((List.range (n + 1)).map (fun x => f (n - x))).sum := by
      rw [List.range_succ_eq_map, List.map_cons, List.sum_cons]
      simp only [Nat.sub_zero, List.map_map]
      congr 1
      congr 1
      apply List.map_congr_left
      intro x _
      show f (n + 1 - (x + 1)) = f (n - x)
      congr 1
      omega
    rw [h1, ih, List.range_succ (n := n + 1), List.map_append, List.sum_append,
      List.map_singleton, List.sum_singleton]
    omega

private theorem listSumNat_range_split (n k : Nat) (h : k ≤ n) (f : Nat → Nat) :
    ((List.range (n + 1)).map f).sum =
      ((List.range (k + 1)).map f).sum +
      ((List.range (n - k)).map (fun j => f (k + 1 + j))).sum := by
  have hrange : List.range (n + 1) =
      List.range (k + 1) ++ (List.range (n - k)).map (fun j => k + 1 + j) := by
    have hlen : n + 1 = (k + 1) + (n - k) := by omega
    rw [hlen, List.range_add]
  rw [hrange, List.map_append, List.sum_append, List.map_map]
  rfl

private theorem listSumInt_range_shift_zero (t d : Nat) (f : Int → Int)
    (hneg : ∀ z : Int, z < 0 → f z = 0) :
    ((List.range (t + 1)).map (fun (u : Nat) => f ((u : Int) - (d : Int)))).sum =
      if (t : Int) - (d : Int) < 0 then 0
      else ((List.range (((t : Int) - (d : Int)).toNat + 1)).map (fun (v : Nat) => f (v : Int))).sum := by
  split
  · rename_i hlt
    exact listSumInt_eq_zero (List.range (t + 1)) (fun (u : Nat) => f ((u : Int) - (d : Int)))
      (fun u hu => hneg _ (by have := List.mem_range.mp hu; omega))
  · rename_i hge
    have hd_le : d ≤ t := by omega
    have htoNat : ((t : Int) - (d : Int)).toNat = t - d := by omega
    rw [htoNat]
    have hrange : List.range (t + 1) =
        List.range d ++ (List.range (t - d + 1)).map (fun v => d + v) := by
      have hlen : t + 1 = d + (t - d + 1) := by omega
      rw [hlen, List.range_add]
    rw [hrange, List.map_append, List.sum_append, List.map_map]
    have hzero : ((List.range d).map (fun (u : Nat) => f ((u : Int) - (d : Int)))).sum = 0 :=
      listSumInt_eq_zero (List.range d) (fun (u : Nat) => f ((u : Int) - (d : Int)))
        (fun u hu => hneg _ (by have := List.mem_range.mp hu; omega))
    rw [hzero, Int.zero_add]
    congr 1
    apply List.map_congr_left
    intro v _
    show f (((d + v : Nat) : Int) - (d : Int)) = f (v : Int)
    congr 1
    omega

theorem inclExclAux_eq_zero_of_neg (k : Nat) (caps : List Nat) {t : Int} (ht : t < 0) :
    inclExclAux k caps t = 0 := by
  induction caps generalizing t with
  | nil =>
    simp only [inclExclAux, binomInt]
    split
    · rfl
    · omega
  | cons c rest ih =>
    simp only [inclExclAux]
    rw [ih ht, ih (by omega)]
    simp

theorem inclExclAux_prefix_sum (k : Nat) (caps : List Nat) (t : Int) :
    (if t < 0 then (0 : Int)
     else ((List.range (t.toNat + 1)).map (fun (u : Nat) => inclExclAux k caps (u : Int))).sum) =
      inclExclAux (k + 1) caps t := by
  induction caps generalizing t with
  | nil =>
    split
    · rename_i hlt
      simp only [inclExclAux, binomInt]
      split
      · rfl
      · omega
    · rename_i hge
      simp only [inclExclAux, binomInt]
      have hmap :
          ((List.range (t.toNat + 1)).map (fun (u : Nat) =>
            if (u : Int) + (k : Int) < (k : Int) then (0 : Int)
            else (binom ((u : Int) + (k : Int)).toNat k : Int))).sum =
          (((List.range (t.toNat + 1)).map (fun (u : Nat) => binom (u + k) k)).sum : Int) := by
        rw [listSumNat_cast]
        congr 1
        apply List.map_congr_left
        intro u _
        have hnotlt : ¬((u : Int) + (k : Int) < (k : Int)) := by omega
        simp only [hnotlt, ↓reduceIte]
        have heq : ((u : Int) + (k : Int)).toNat = u + k := by omega
        rw [heq]
      rw [hmap, binomial_prefix_sum t.toNat k]
      have hnotlt2 : ¬(t + ((k + 1 : Nat) : Int) < ((k + 1 : Nat) : Int)) := by omega
      simp only [hnotlt2, ↓reduceIte]
      have heq2 : (t + ((k + 1 : Nat) : Int)).toNat = t.toNat + k + 1 := by omega
      rw [heq2]
  | cons c rest ih =>
    by_cases ht : t < 0
    · simp only [ht, ↓reduceIte]
      exact (inclExclAux_eq_zero_of_neg (k + 1) (c :: rest) ht).symm
    · simp only [ht, ↓reduceIte, inclExclAux]
      rw [listSumInt_sub]
      have h1 := ih t
      simp only [ht, ↓reduceIte] at h1
      rw [h1]
      have h2 := listSumInt_range_shift_zero t.toNat (c + 1)
        (fun z => inclExclAux k rest z)
        (fun _ hz => inclExclAux_eq_zero_of_neg k rest hz)
      have hshift_eq : (t.toNat : Int) - ((c + 1 : Nat) : Int) = t - ((c + 1 : Nat) : Int) := by
        omega
      rw [hshift_eq] at h2
      have hc_eq : ((c : Int) + 1) = ((c + 1 : Nat) : Int) := by omega
      have hsub_u :
          ((List.range (t.toNat + 1)).map (fun (u : Nat) => inclExclAux k rest ((u : Int) - ((c : Int) + 1)))).sum =
          ((List.range (t.toNat + 1)).map (fun (u : Nat) => inclExclAux k rest ((u : Int) - ((c + 1 : Nat) : Int)))).sum :=
        rfl
      rw [hsub_u, h2, hc_eq, ih (t - ((c + 1 : Nat) : Int))]

private theorem listSumInt_range_double (m : Nat) (f : Nat → Int) :
    ((List.range (2 * m)).map f).sum =
      ((List.range m).map (fun q => f (2 * q) + f (2 * q + 1))).sum := by
  induction m with
  | zero => simp
  | succ m ih =>
    have hlen : 2 * (m + 1) = 2 * m + 1 + 1 := by omega
    rw [hlen, List.range_succ, List.range_succ,
      List.map_append, List.sum_append, List.map_append, List.sum_append,
      List.map_singleton, List.sum_singleton, List.map_singleton, List.sum_singleton, ih,
      List.range_succ, List.map_append, List.sum_append, List.map_singleton, List.sum_singleton]
    omega

private theorem listSumInt_range_add (xs : List Nat) (f g : Nat → Int) :
    (xs.map (fun x => f x + g x)).sum = (xs.map f).sum + (xs.map g).sum := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    simp only [List.map_cons, List.sum_cons, ih]
    omega

private theorem listSumInt_range_neg (xs : List Nat) (f : Nat → Int) :
    (xs.map (fun x => -f x)).sum = -(xs.map f).sum := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    simp only [List.map_cons, List.sum_cons, ih]
    omega

private theorem mask_even_excess (c : Nat) (rest : List Nat) (q : Nat) :
    ((List.range (rest.length + 1)).map (fun i =>
      if ((2 * q) / 2 ^ i) % 2 = 1 then (c :: rest).getD i 0 + 1 else 0)).sum =
    ((List.range rest.length).map (fun i =>
      if (q / 2 ^ i) % 2 = 1 then rest.getD i 0 + 1 else 0)).sum := by
  rw [List.range_succ_eq_map, List.map_cons, List.sum_cons]
  have h0 : ((2 * q) / 2 ^ 0) % 2 = 0 := by rw [Nat.pow_zero, Nat.div_one]; omega
  rw [h0]
  simp only [Nat.zero_ne_one, ↓reduceIte, Nat.zero_add, List.map_map]
  congr 1
  apply List.map_congr_left
  intro i _
  show (if (2 * q / 2 ^ (i + 1)) % 2 = 1 then (c :: rest).getD (i + 1) 0 + 1 else 0) =
       (if (q / 2 ^ i) % 2 = 1 then rest.getD i 0 + 1 else 0)
  have hdiv : 2 * q / 2 ^ (i + 1) = q / 2 ^ i := by
    rw [Nat.pow_succ, Nat.mul_comm (2 ^ i) 2, Nat.mul_div_mul_left _ _ (by omega)]
  rw [hdiv]; rfl

private theorem mask_even_ones (rest : List Nat) (q : Nat) :
    ((List.range (rest.length + 1)).map (fun i =>
      if ((2 * q) / 2 ^ i) % 2 = 1 then 1 else 0)).sum =
    ((List.range rest.length).map (fun i =>
      if (q / 2 ^ i) % 2 = 1 then 1 else 0)).sum := by
  rw [List.range_succ_eq_map, List.map_cons, List.sum_cons]
  have h0 : ((2 * q) / 2 ^ 0) % 2 = 0 := by rw [Nat.pow_zero, Nat.div_one]; omega
  rw [h0]
  simp only [Nat.zero_ne_one, ↓reduceIte, Nat.zero_add, List.map_map]
  congr 1
  apply List.map_congr_left
  intro i _
  show (if (2 * q / 2 ^ (i + 1)) % 2 = 1 then 1 else 0) =
       (if (q / 2 ^ i) % 2 = 1 then 1 else 0)
  have hdiv : 2 * q / 2 ^ (i + 1) = q / 2 ^ i := by
    rw [Nat.pow_succ, Nat.mul_comm (2 ^ i) 2, Nat.mul_div_mul_left _ _ (by omega)]
  rw [hdiv]

private theorem mask_odd_excess (c : Nat) (rest : List Nat) (q : Nat) :
    ((List.range (rest.length + 1)).map (fun i =>
      if ((2 * q + 1) / 2 ^ i) % 2 = 1 then (c :: rest).getD i 0 + 1 else 0)).sum =
    (c + 1) + ((List.range rest.length).map (fun i =>
      if (q / 2 ^ i) % 2 = 1 then rest.getD i 0 + 1 else 0)).sum := by
  rw [List.range_succ_eq_map, List.map_cons, List.sum_cons]
  have h0 : ((2 * q + 1) / 2 ^ 0) % 2 = 1 := by rw [Nat.pow_zero, Nat.div_one]; omega
  rw [h0]
  simp only [↓reduceIte, List.getD_cons_zero, List.map_map]
  congr 1
  congr 1
  apply List.map_congr_left
  intro i _
  show (if ((2 * q + 1) / 2 ^ (i + 1)) % 2 = 1 then (c :: rest).getD (i + 1) 0 + 1 else 0) =
       (if (q / 2 ^ i) % 2 = 1 then rest.getD i 0 + 1 else 0)
  have hdiv : (2 * q + 1) / 2 ^ (i + 1) = q / 2 ^ i := by
    rw [Nat.pow_succ, Nat.mul_comm (2 ^ i) 2, ← Nat.div_div_eq_div_mul]
    congr 1
    omega
  rw [hdiv]; rfl

private theorem mask_odd_ones (rest : List Nat) (q : Nat) :
    ((List.range (rest.length + 1)).map (fun i =>
      if ((2 * q + 1) / 2 ^ i) % 2 = 1 then 1 else 0)).sum =
    1 + ((List.range rest.length).map (fun i =>
      if (q / 2 ^ i) % 2 = 1 then 1 else 0)).sum := by
  rw [List.range_succ_eq_map, List.map_cons, List.sum_cons]
  have h0 : ((2 * q + 1) / 2 ^ 0) % 2 = 1 := by rw [Nat.pow_zero, Nat.div_one]; omega
  rw [h0]
  simp only [↓reduceIte, List.map_map]
  congr 1
  congr 1
  apply List.map_congr_left
  intro i _
  show (if ((2 * q + 1) / 2 ^ (i + 1)) % 2 = 1 then 1 else 0) =
       (if (q / 2 ^ i) % 2 = 1 then 1 else 0)
  have hdiv : (2 * q + 1) / 2 ^ (i + 1) = q / 2 ^ i := by
    rw [Nat.pow_succ, Nat.mul_comm (2 ^ i) 2, ← Nat.div_div_eq_div_mul]
    congr 1
    omega
  rw [hdiv]

private theorem sign_flip_mul (ones : Nat) (v : Int) :
    (if (1 + ones) % 2 = 0 then (1 : Int) else -1) * v =
      -((if ones % 2 = 0 then (1 : Int) else -1) * v) := by
  by_cases hp : ones % 2 = 0
  · have hp1 : (1 + ones) % 2 ≠ 0 := by omega
    simp [hp, hp1]
  · have hp1 : (1 + ones) % 2 = 0 := by omega
    simp [hp, hp1]

/-- The recursive alternating subset sum equals the explicit bitmask sum
    used in `counting.rs::cumulative`. -/
theorem inclExclAux_eq_maskAux (k : Nat) (caps : List Nat) (t : Int) :
    inclExclAux k caps t = inclExclMaskAux k caps t := by
  induction caps generalizing t with
  | nil =>
    simp [inclExclAux, inclExclMaskAux]
  | cons c rest ih =>
    simp only [inclExclAux, inclExclMaskAux, List.length_cons]
    have hpow : 2 ^ (rest.length + 1) = 2 * 2 ^ rest.length := by
      rw [Nat.pow_succ]; omega
    rw [hpow, listSumInt_range_double, listSumInt_range_add]
    have hmap1 :
        ((List.range (2 ^ rest.length)).map (fun q =>
          (if ((List.range (rest.length + 1)).map (fun i =>
              if ((2 * q) / 2 ^ i) % 2 = 1 then 1 else 0)).sum % 2 = 0
            then (1 : Int) else -1) *
            binomInt (t - (((List.range (rest.length + 1)).map (fun i =>
              if ((2 * q) / 2 ^ i) % 2 = 1 then (c :: rest).getD i 0 + 1 else 0)).sum : Int)
              + (k : Int)) k)).sum =
        ((List.range (2 ^ rest.length)).map (fun q =>
          (if ((List.range rest.length).map (fun i =>
              if (q / 2 ^ i) % 2 = 1 then 1 else 0)).sum % 2 = 0
            then (1 : Int) else -1) *
            binomInt (t - (((List.range rest.length).map (fun i =>
              if (q / 2 ^ i) % 2 = 1 then rest.getD i 0 + 1 else 0)).sum : Int)
              + (k : Int)) k)).sum := by
      congr 1
      apply List.map_congr_left
      intro q _
      rw [mask_even_excess c rest q, mask_even_ones rest q]
    have hmap2 :
        ((List.range (2 ^ rest.length)).map (fun q =>
          (if ((List.range (rest.length + 1)).map (fun i =>
              if ((2 * q + 1) / 2 ^ i) % 2 = 1 then 1 else 0)).sum % 2 = 0
            then (1 : Int) else -1) *
            binomInt (t - (((List.range (rest.length + 1)).map (fun i =>
              if ((2 * q + 1) / 2 ^ i) % 2 = 1 then (c :: rest).getD i 0 + 1 else 0)).sum : Int)
              + (k : Int)) k)).sum =
        -((List.range (2 ^ rest.length)).map (fun q =>
          (if ((List.range rest.length).map (fun i =>
              if (q / 2 ^ i) % 2 = 1 then 1 else 0)).sum % 2 = 0
            then (1 : Int) else -1) *
            binomInt ((t - ((c + 1 : Nat) : Int)) - (((List.range rest.length).map (fun i =>
              if (q / 2 ^ i) % 2 = 1 then rest.getD i 0 + 1 else 0)).sum : Int)
              + (k : Int)) k)).sum := by
      rw [← listSumInt_range_neg]
      congr 1
      apply List.map_congr_left
      intro q _
      rw [mask_odd_excess c rest q, mask_odd_ones rest q, sign_flip_mul]
      congr 2
      congr 1
      omega
    rw [hmap1, hmap2]
    have ih1 := ih t
    have ih2 := ih (t - ((c + 1 : Nat) : Int))
    simp only [inclExclMaskAux] at ih1 ih2
    have hsub : t - ((c : Int) + 1) = t - ((c + 1 : Nat) : Int) := by omega
    rw [hsub, ih1, ih2]
    omega

theorem inclExclCount_eq_maskCount (caps : List Nat) (t : Nat) :
    inclExclCount caps t = inclExclMaskCount caps t :=
  inclExclAux_eq_maskAux caps.length caps (t : Int)

/-- Main inclusion-exclusion theorem: the cumulative DP count equals the
    closed-form alternating subset sum. -/
theorem count_relevant_distributions_inclusion_exclusion (caps : List Nat) (t : Nat) :
    (boundedCount caps t : Int) = inclExclCount caps t := by
  induction caps generalizing t with
  | nil =>
    simp [boundedCount, inclExclCount, inclExclAux, binomInt, binom]
  | cons c rest ih =>
    simp only [boundedCount, inclExclCount, List.length_cons, inclExclAux]
    have hsplit :
        (((List.range (min c t + 1)).map (fun x => boundedCount rest (t - x))).sum : Int) =
        (((List.range (t + 1)).map (fun x => boundedCount rest (t - x))).sum : Int) -
        (if c + 1 ≤ t then
          (((List.range (t - (c + 1) + 1)).map (fun j =>
            boundedCount rest (t - (c + 1) - j))).sum : Int)
         else 0) := by
      by_cases hle : c + 1 ≤ t
      · have hmin : min c t = c := by omega
        rw [hmin]
        simp only [hle, ↓reduceIte]
        have hs := listSumNat_range_split t c (by omega) (fun x => boundedCount rest (t - x))
        have htail :
            ((List.range (t - c)).map (fun j => boundedCount rest (t - (c + 1 + j)))).sum =
            ((List.range (t - (c + 1) + 1)).map (fun j =>
              boundedCount rest (t - (c + 1) - j))).sum := by
          have hlen : t - c = t - (c + 1) + 1 := by omega
          rw [hlen]
          congr 1
          apply List.map_congr_left
          intro j _
          congr 1
          omega
        rw [htail] at hs
        omega
      · have hmin : min c t = t := by omega
        rw [hmin]
        simp [hle]
    rw [hsplit]
    have hrev1 :
        ((List.range (t + 1)).map (fun x => boundedCount rest (t - x))).sum =
        ((List.range (t + 1)).map (fun u => boundedCount rest u)).sum :=
      listSumNat_range_reverse t (fun u => boundedCount rest u)
    rw [hrev1, listSumNat_cast]
    have hcast1 :
        ((List.range (t + 1)).map (fun (u : Nat) => (boundedCount rest u : Int))).sum =
        ((List.range (t + 1)).map (fun (u : Nat) => inclExclAux rest.length rest (u : Int))).sum := by
      congr 1
      apply List.map_congr_left
      intro u _
      exact ih u
    rw [hcast1]
    have hp1 := inclExclAux_prefix_sum rest.length rest (t : Int)
    have ht_nonneg : ¬((t : Int) < 0) := by omega
    simp only [ht_nonneg, ↓reduceIte] at hp1
    rw [Int.toNat_natCast] at hp1
    rw [hp1]
    congr 1
    by_cases hle : c + 1 ≤ t
    · simp only [hle, ↓reduceIte]
      have hrev2 :
          ((List.range (t - (c + 1) + 1)).map (fun j =>
            boundedCount rest (t - (c + 1) - j))).sum =
          ((List.range (t - (c + 1) + 1)).map (fun u => boundedCount rest u)).sum :=
        listSumNat_range_reverse (t - (c + 1)) (fun u => boundedCount rest u)
      rw [hrev2, listSumNat_cast]
      have hcast2 :
          ((List.range (t - (c + 1) + 1)).map (fun (u : Nat) => (boundedCount rest u : Int))).sum =
          ((List.range (t - (c + 1) + 1)).map (fun (u : Nat) =>
            inclExclAux rest.length rest (u : Int))).sum := by
        congr 1
        apply List.map_congr_left
        intro u _
        exact ih u
      rw [hcast2]
      have hp2 := inclExclAux_prefix_sum rest.length rest ((t : Int) - ((c + 1 : Nat) : Int))
      have hsub_nonneg : ¬((t : Int) - ((c + 1 : Nat) : Int) < 0) := by omega
      have hsub_toNat : ((t : Int) - ((c + 1 : Nat) : Int)).toNat = t - (c + 1) := by omega
      simp only [hsub_nonneg, ↓reduceIte] at hp2
      rw [hsub_toNat] at hp2
      have hsub_cast : (t : Int) - ((c : Int) + 1) = (t : Int) - ((c + 1 : Nat) : Int) := by omega
      rw [hsub_cast]
      exact hp2
    · simp only [hle, ↓reduceIte]
      exact (inclExclAux_eq_zero_of_neg (rest.length + 1) rest (by omega)).symm

private theorem listSumNat_add (xs : List Nat) (a b : Nat → Nat) :
    (xs.map (fun x => a x + b x)).sum = (xs.map a).sum + (xs.map b).sum := by
  induction xs with
  | nil => simp
  | cons y ys ihy => simp only [List.map_cons, List.sum_cons, ihy]; omega

private theorem listSumNat_swap_triangle (t c : Nat) (f : Nat → Nat → Nat) :
    ((List.range (min c t + 1)).map (fun x =>
      ((List.range (t - x + 1)).map (fun q => f x q)).sum)).sum =
    ((List.range (t + 1)).map (fun p =>
      ((List.range (min c p + 1)).map (fun x => f x (p - x))).sum)).sum := by
  induction t with
  | zero => simp
  | succ t ih =>
    have hsplit_rhs :
        ((List.range (t + 2)).map (fun p =>
          ((List.range (min c p + 1)).map (fun x => f x (p - x))).sum)).sum =
        ((List.range (t + 1)).map (fun p =>
          ((List.range (min c p + 1)).map (fun x => f x (p - x))).sum)).sum +
        ((List.range (min c (t + 1) + 1)).map (fun x => f x (t + 1 - x))).sum := by
      rw [List.range_succ, List.map_append, List.sum_append, List.map_singleton, List.sum_singleton]
    rw [hsplit_rhs, ← ih]
    by_cases hc : c ≤ t
    · have hm1 : min c (t + 1) = c := by omega
      have hm2 : min c t = c := by omega
      rw [hm1, hm2]
      have hstep : ∀ x ∈ List.range (c + 1),
          ((List.range (t + 1 - x + 1)).map (fun q => f x q)).sum =
          ((List.range (t - x + 1)).map (fun q => f x q)).sum + f x (t + 1 - x) := by
        intro x hx
        have hxl : x ≤ c := by have := List.mem_range.mp hx; omega
        have hlen : t + 1 - x + 1 = (t - x + 1) + 1 := by omega
        rw [hlen, List.range_succ, List.map_append, List.sum_append,
          List.map_singleton, List.sum_singleton]
        congr 2
        omega
      rw [← listSumNat_add]
      congr 1
      apply List.map_congr_left
      exact hstep
    · have hm1 : min c (t + 1) = t + 1 := by omega
      have hm2 : min c t = t := by omega
      rw [hm1, hm2]
      rw [List.range_succ (n := t + 1), List.map_append, List.sum_append,
        List.map_singleton, List.sum_singleton, List.map_append, List.sum_append,
        List.map_singleton, List.sum_singleton]
      have hlast : ((List.range (t + 1 - (t + 1) + 1)).map (fun q => f (t + 1) q)).sum =
          f (t + 1) 0 := by simp
      have hsub : t + 1 - (t + 1) = 0 := by omega
      rw [hlast, hsub]
      have hstep : ∀ x ∈ List.range (t + 1),
          ((List.range (t + 1 - x + 1)).map (fun q => f x q)).sum =
          ((List.range (t - x + 1)).map (fun q => f x q)).sum + f x (t + 1 - x) := by
        intro x hx
        have hxl : x ≤ t := by have := List.mem_range.mp hx; omega
        have hlen : t + 1 - x + 1 = (t - x + 1) + 1 := by omega
        rw [hlen, List.range_succ, List.map_append, List.sum_append,
          List.map_singleton, List.sum_singleton]
        congr 2
        omega
      have hprefix :
          ((List.range (t + 1)).map (fun x =>
            ((List.range (t + 1 - x + 1)).map (fun q => f x q)).sum)).sum =
          ((List.range (t + 1)).map (fun x =>
            ((List.range (t - x + 1)).map (fun q => f x q)).sum)).sum +
          ((List.range (t + 1)).map (fun x => f x (t + 1 - x))).sum := by
        rw [← listSumNat_add]
        congr 1
        apply List.map_congr_left
        exact hstep
      rw [hprefix]
      omega

theorem boundedCount_eq_sum_exactCount (caps : List Nat) (t : Nat) :
    boundedCount caps t =
      ((List.range (t + 1)).map (fun p => exactCount caps p)).sum := by
  induction caps generalizing t with
  | nil =>
    simp only [boundedCount, exactCount]
    rw [List.range_succ_eq_map, List.map_cons, List.sum_cons]
    simp only [↓reduceIte, List.map_map]
    have hzero : ((List.range t).map ((fun p => if p = 0 then 1 else 0) ∘ Nat.succ)).sum = 0 :=
      listSumNat_eq_zero (List.range t) _ (fun _ _ => rfl)
    rw [hzero]
  | cons c rest ih =>
    simp only [boundedCount, exactCount]
    have hrewrite :
        ((List.range (min c t + 1)).map (fun x => boundedCount rest (t - x))).sum =
        ((List.range (min c t + 1)).map (fun x =>
          ((List.range (t - x + 1)).map (fun q => exactCount rest q)).sum)).sum := by
      congr 1
      apply List.map_congr_left
      intro x _
      exact ih (t - x)
    rw [hrewrite]
    exact listSumNat_swap_triangle t c (fun _ q => exactCount rest q)

/-- Interval counting theorem: summing `exactCount` across `[pMin, pMax]` equals
    the difference of cumulative inclusion-exclusion counts. -/
theorem count_relevant_distributions_interval (caps : List Nat) (pMin pMax : Nat)
    (h : pMin ≤ pMax) :
    (((List.range (pMax - pMin + 1)).map (fun d => exactCount caps (pMin + d))).sum : Int) =
      inclExclCount caps pMax -
        (if pMin = 0 then 0 else inclExclCount caps (pMin - 1)) := by
  rw [← count_relevant_distributions_inclusion_exclusion caps pMax]
  rw [boundedCount_eq_sum_exactCount caps pMax]
  cases pMin with
  | zero =>
    simp
  | succ k =>
    simp only [Nat.add_one_ne_zero, ↓reduceIte, Nat.add_sub_cancel]
    rw [← count_relevant_distributions_inclusion_exclusion caps k]
    rw [boundedCount_eq_sum_exactCount caps k]
    have hs := listSumNat_range_split pMax k (by omega) (fun p => exactCount caps p)
    have htail :
        ((List.range (pMax - k)).map (fun j => exactCount caps (k + 1 + j))).sum =
        ((List.range (pMax - (k + 1) + 1)).map (fun d => exactCount caps (k + 1 + d))).sum := by
      have hlen : pMax - k = pMax - (k + 1) + 1 := by omega
      rw [hlen]
    rw [htail] at hs
    omega

/-- Interval counting theorem directly for the bitmask form used in
    `counting.rs::cumulative`. -/
theorem count_relevant_distributions_interval_mask (caps : List Nat) (pMin pMax : Nat)
    (h : pMin ≤ pMax) :
    (((List.range (pMax - pMin + 1)).map (fun d => exactCount caps (pMin + d))).sum : Int) =
      inclExclMaskCount caps pMax -
        (if pMin = 0 then 0 else inclExclMaskCount caps (pMin - 1)) := by
  rw [count_relevant_distributions_interval caps pMin pMax h,
    inclExclCount_eq_maskCount caps pMax]
  split
  · rfl
  · rw [inclExclCount_eq_maskCount caps (pMin - 1)]

end EldenRingOpt
