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

end EldenRingOpt
