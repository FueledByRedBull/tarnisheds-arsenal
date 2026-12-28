/-
  Shared foundations for the formal verification of Tarnished's Arsenal's
  exact lexicographic optimizer (`docs/design/optimizer-math.md` §2/§4).

  Pure Lean 4 (`Init` only), zero `sorry`, zero custom axioms.
-/

namespace EldenRingOpt

/-! ## 1. Combat stat vectors and bounds -/

/-- Index over the five combat stats: STR (0), DEX (1), INT (2), FAI (3), ARC (4). -/
abbrev StatIdx := Fin 5

/-- Allocation vector mapping each combat stat to its integer level. -/
abbrev StatVec := StatIdx → Nat

/-- Functional update of a single combat stat (avoids Mathlib's `Function.update`). -/
def updateStat (x : StatVec) (i : StatIdx) (v : Nat) : StatVec :=
  fun j => if j = i then v else x j

@[simp]
theorem updateStat_same (x : StatVec) (i : StatIdx) (v : Nat) :
    updateStat x i v i = v := by
  simp [updateStat]

@[simp]
theorem updateStat_ne (x : StatVec) {i j : StatIdx} (h : j ≠ i) (v : Nat) :
    updateStat x i v j = x j := by
  simp [updateStat, h]

@[simp]
theorem updateStat_self (x : StatVec) (i : StatIdx) :
    updateStat x i (x i) = x := by
  funext j
  by_cases h : j = i
  · subst h; simp
  · simp [h]

theorem updateStat_twice (x : StatVec) (i : StatIdx) (v w : Nat) :
    updateStat (updateStat x i v) i w = updateStat x i w := by
  funext j
  by_cases h : j = i
  · subst h; simp
  · simp [h]

theorem updateStat_comm (x : StatVec) {i j : StatIdx} (h : i ≠ j) (v w : Nat) :
    updateStat (updateStat x i v) j w = updateStat (updateStat x j w) i v := by
  funext k
  by_cases hki : k = i
  · subst hki; simp [h]
  · by_cases hkj : k = j
    · subst hkj; simp [Ne.symm h]
    · simp [hki, hkj]

/-- Lower and upper bounds for the five combat stats after floors, locks, and requirements. -/
structure Bounds where
  mins : StatVec
  maxs : StatVec
  le_max : ∀ i : StatIdx, mins i ≤ maxs i

/-- Remaining point capacity of stat `i`. -/
def Bounds.cap (b : Bounds) (i : StatIdx) : Nat :=
  b.maxs i - b.mins i

/-- Total remaining point capacity across all five combat stats. -/
def Bounds.totalCap (b : Bounds) : Nat :=
  ((List.finRange 5).map b.cap).sum

/-- Predicate asserting `x` lies within the box `[b.mins, b.maxs]`. -/
def inBounds (b : Bounds) (x : StatVec) : Prop :=
  ∀ i : StatIdx, b.mins i ≤ x i ∧ x i ≤ b.maxs i

instance instDecidableInBounds (b : Bounds) (x : StatVec) : Decidable (inBounds b x) :=
  inferInstanceAs (Decidable (∀ i : StatIdx, b.mins i ≤ x i ∧ x i ≤ b.maxs i))

/-- Total points spent above `b.mins` across all five combat stats. -/
def spent (b : Bounds) (x : StatVec) : Nat :=
  ((List.finRange 5).map (fun i => x i - b.mins i)).sum

theorem spent_eq_add (b : Bounds) (x : StatVec) :
    spent b x =
      (x 0 - b.mins 0) + (x 1 - b.mins 1) + (x 2 - b.mins 2) +
      (x 3 - b.mins 3) + (x 4 - b.mins 4) := by
  simp [spent, List.finRange, List.sum_cons, List.sum_nil]
  omega

theorem totalCap_eq_add (b : Bounds) :
    b.totalCap = b.cap 0 + b.cap 1 + b.cap 2 + b.cap 3 + b.cap 4 := by
  simp [Bounds.totalCap, List.finRange, List.sum_cons, List.sum_nil]
  omega

@[simp]
theorem spent_mins (b : Bounds) : spent b b.mins = 0 := by
  simp [spent_eq_add]

theorem inBounds_mins (b : Bounds) : inBounds b b.mins :=
  fun i => ⟨Nat.le_refl _, b.le_max i⟩

theorem inBounds_maxs (b : Bounds) : inBounds b b.maxs :=
  fun i => ⟨b.le_max i, Nat.le_refl _⟩

theorem inBounds_updateStat {b : Bounds} {x : StatVec} {i : StatIdx} {v : Nat}
    (hx : inBounds b x) (hlo : b.mins i ≤ v) (hhi : v ≤ b.maxs i) :
    inBounds b (updateStat x i v) := by
  intro j
  by_cases h : j = i
  · subst h; simpa using And.intro hlo hhi
  · simpa [h] using hx j

theorem spent_le_totalCap {b : Bounds} {x : StatVec} (hx : inBounds b x) :
    spent b x ≤ b.totalCap := by
  rw [spent_eq_add, totalCap_eq_add]
  have h0 := (hx 0).2; have h1 := (hx 1).2; have h2 := (hx 2).2
  have h3 := (hx 3).2; have h4 := (hx 4).2
  simp only [Bounds.cap]
  omega

theorem spent_updateStat_add (b : Bounds) (x : StatVec) (i : StatIdx) (v : Nat) :
    spent b (updateStat x i v) + (x i - b.mins i) = spent b x + (v - b.mins i) := by
  rw [spent_eq_add, spent_eq_add]
  match i with
  | ⟨0, _⟩ => simp [updateStat]; omega
  | ⟨1, _⟩ => simp [updateStat]; omega
  | ⟨2, _⟩ => simp [updateStat]; omega
  | ⟨3, _⟩ => simp [updateStat]; omega
  | ⟨4, _⟩ => simp [updateStat]; omega

/-! ## 2. List summation and max helpers -/

theorem listSumInt_map_add {α : Type} (xs : List α) (f g : α → Int) :
    (xs.map (fun x => f x + g x)).sum = (xs.map f).sum + (xs.map g).sum := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    simp only [List.map_cons, List.sum_cons, ih]
    omega

theorem listSumInt_le_of_forall_le {α : Type} (xs : List α) (f g : α → Int)
    (h : ∀ x ∈ xs, f x ≤ g x) :
    (xs.map f).sum ≤ (xs.map g).sum := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    simp only [List.map_cons, List.sum_cons]
    have hx := h x (by simp)
    have hxs := ih (fun y hy => h y (by simp [hy]))
    omega

theorem listSumNat_le_of_forall_le {α : Type} (xs : List α) (f g : α → Nat)
    (h : ∀ x ∈ xs, f x ≤ g x) :
    (xs.map f).sum ≤ (xs.map g).sum := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    simp only [List.map_cons, List.sum_cons]
    have hx := h x (by simp)
    have hxs := ih (fun y hy => h y (by simp [hy]))
    omega

theorem listSumInt_natAbs_le {α : Type} (xs : List α) (f : α → Int) :
    (xs.map f).sum.natAbs ≤ (xs.map (fun x => (f x).natAbs)).sum := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    simp only [List.map_cons, List.sum_cons]
    have htri := Int.natAbs_add_le (f x) (xs.map f).sum
    omega

theorem init_le_foldl_max (xs : List Nat) (init : Nat) :
    init ≤ xs.foldl max init := by
  induction xs generalizing init with
  | nil => exact Nat.le_refl init
  | cons x xs ih =>
    simp only [List.foldl_cons]
    have h1 : init ≤ max init x := by omega
    have h2 : max init x ≤ xs.foldl max (max init x) := ih (max init x)
    omega

theorem le_foldl_max (xs : List Nat) (init x : Nat) (hx : x = init ∨ x ∈ xs) :
    x ≤ xs.foldl max init := by
  induction xs generalizing init with
  | nil =>
    cases hx with
    | inl h => subst h; exact Nat.le_refl _
    | inr h => cases h
  | cons y ys ih =>
    simp only [List.foldl_cons]
    cases hx with
    | inl h =>
      subst h
      have h1 : x ≤ max x y := by omega
      have h2 := init_le_foldl_max ys (max x y)
      omega
    | inr h =>
      cases List.mem_cons.mp h with
      | inl hxy =>
        subst hxy
        have h1 : x ≤ max init x := by omega
        have h2 := init_le_foldl_max ys (max init x)
        omega
      | inr hys =>
        exact ih (max init y) (Or.inr hys)

theorem foldl_max_le (xs : List Nat) (init bound : Nat)
    (hinit : init ≤ bound) (hxs : ∀ x ∈ xs, x ≤ bound) :
    xs.foldl max init ≤ bound := by
  induction xs generalizing init with
  | nil => exact hinit
  | cons y ys ih =>
    simp only [List.foldl_cons]
    apply ih
    · have hy := hxs y (by simp)
      omega
    · intro z hz
      exact hxs z (by simp [hz])

/-! ## 3. Constructive first-difference helper -/

private theorem findFirstDiffAux {N : Nat} {α : Type} [DecidableEq α]
    (a b : Fin N → α) (m : Nat) (hm : m ≤ N)
    (hprev : ∀ j : Fin N, j.val < m → a j = b j) :
    (∀ j : Fin N, a j = b j) ∨
    ∃ i : Fin N, (∀ j : Fin N, j < i → a j = b j) ∧ a i ≠ b i := by
  if hlt : m < N then
    let i : Fin N := ⟨m, hlt⟩
    if heq : a i = b i then
      exact findFirstDiffAux a b (m + 1) (by omega) (fun j hj => by
        by_cases hjm : j.val < m
        · exact hprev j hjm
        · have hjeq : j = i := Fin.ext (by dsimp [i]; omega)
          rw [hjeq]; exact heq)
    else
      exact Or.inr ⟨i, fun j hj => hprev j hj, heq⟩
  else
    exact Or.inl (fun j => hprev j (by omega))
termination_by N - m

private theorem findFirstDiff {N : Nat} {α : Type} [DecidableEq α] (a b : Fin N → α) :
    a = b ∨ ∃ i : Fin N, (∀ j : Fin N, j < i → a j = b j) ∧ a i ≠ b i := by
  cases findFirstDiffAux a b 0 (Nat.zero_le N) (fun j hj => absurd hj (Nat.not_lt_zero j.val)) with
  | inl heq => exact Or.inl (funext heq)
  | inr hne => exact Or.inr hne

/-! ## 4. Lexicographic orders on integer metric vectors -/

/-- Strict lexicographic order on `Fin N → Int`. -/
def VecLt {N : Nat} (a b : Fin N → Int) : Prop :=
  ∃ i : Fin N, (∀ j : Fin N, j < i → a j = b j) ∧ a i < b i

/-- Weak lexicographic order on `Fin N → Int`. -/
def VecLe {N : Nat} (a b : Fin N → Int) : Prop :=
  a = b ∨ VecLt a b

/-- Strict lexicographic order on the first `k` components of `Fin N → Int`. -/
def VecPrefixLt {N : Nat} (k : Nat) (a b : Fin N → Int) : Prop :=
  ∃ i : Fin N, i.val < k ∧ (∀ j : Fin N, j < i → a j = b j) ∧ a i < b i

theorem vecLt_irrefl {N : Nat} (a : Fin N → Int) : ¬ VecLt a a := by
  rintro ⟨i, _, hlt⟩
  exact Int.lt_irrefl (a i) hlt

theorem vecLt_trans {N : Nat} {a b c : Fin N → Int}
    (hab : VecLt a b) (hbc : VecLt b c) : VecLt a c := by
  obtain ⟨i, hi_eq, hi_lt⟩ := hab
  obtain ⟨k, hk_eq, hk_lt⟩ := hbc
  by_cases hik : i < k
  · refine ⟨i, fun j hj => ?_, ?_⟩
    · rw [hi_eq j hj, hk_eq j (Fin.lt_trans hj hik)]
    · rw [← hk_eq i hik]; exact hi_lt
  · by_cases hki : k < i
    · refine ⟨k, fun j hj => ?_, ?_⟩
      · rw [hi_eq j (Fin.lt_trans hj hki), hk_eq j hj]
      · rw [hi_eq k hki]; exact hk_lt
    · have heq : i = k := Fin.ext (by omega)
      subst heq
      refine ⟨i, fun j hj => ?_, Int.lt_trans hi_lt hk_lt⟩
      rw [hi_eq j hj, hk_eq j hj]

theorem vecLt_trichotomy {N : Nat} (a b : Fin N → Int) :
    VecLt a b ∨ a = b ∨ VecLt b a := by
  cases findFirstDiff a b with
  | inl heq => exact Or.inr (Or.inl heq)
  | inr hdiff =>
    obtain ⟨i, hi_eq, hi_ne⟩ := hdiff
    rcases Int.lt_or_gt_of_ne hi_ne with hlt | hgt
    · exact Or.inl ⟨i, hi_eq, hlt⟩
    · exact Or.inr (Or.inr ⟨i, fun j hj => (hi_eq j hj).symm, hgt⟩)

theorem vecLe_refl {N : Nat} (a : Fin N → Int) : VecLe a a :=
  Or.inl rfl

theorem vecLe_trans {N : Nat} {a b c : Fin N → Int}
    (hab : VecLe a b) (hbc : VecLe b c) : VecLe a c := by
  cases hab with
  | inl h => subst h; exact hbc
  | inr h =>
    cases hbc with
    | inl h' => subst h'; exact Or.inr h
    | inr h' => exact Or.inr (vecLt_trans h h')

theorem vecLe_total {N : Nat} (a b : Fin N → Int) : VecLe a b ∨ VecLe b a := by
  rcases vecLt_trichotomy a b with h | h | h
  · exact Or.inl (Or.inr h)
  · exact Or.inl (Or.inl h)
  · exact Or.inr (Or.inr h)

theorem vecLe_antisymm {N : Nat} {a b : Fin N → Int}
    (hab : VecLe a b) (hba : VecLe b a) : a = b := by
  cases hab with
  | inl h => exact h
  | inr h =>
    cases hba with
    | inl h' => exact h'.symm
    | inr h' => exact absurd (vecLt_trans h h') (vecLt_irrefl a)

theorem vecLt_add_right {N : Nat} {a b : Fin N → Int} (δ : Fin N → Int)
    (h : VecLt a b) : VecLt (fun i => a i + δ i) (fun i => b i + δ i) := by
  obtain ⟨i, hi_eq, hi_lt⟩ := h
  exact ⟨i, fun j hj => by simp [hi_eq j hj], Int.add_lt_add_right hi_lt (δ i)⟩

theorem vecLt_add_left {N : Nat} {a b : Fin N → Int} (δ : Fin N → Int)
    (h : VecLt a b) : VecLt (fun i => δ i + a i) (fun i => δ i + b i) := by
  obtain ⟨i, hi_eq, hi_lt⟩ := h
  exact ⟨i, fun j hj => by simp [hi_eq j hj], Int.add_lt_add_left hi_lt (δ i)⟩

theorem vecEq_scale_pos {N : Nat} (scale : Fin N → Int) (hpos : ∀ i : Fin N, 0 < scale i)
    (a b : Fin N → Int) :
    (fun i => scale i * a i) = (fun i => scale i * b i) ↔ a = b := by
  constructor
  · intro h
    funext i
    have hi : scale i * a i = scale i * b i := congrFun h i
    have hne : scale i ≠ 0 := Int.ne_of_gt (hpos i)
    exact Int.eq_of_mul_eq_mul_left hne hi
  · intro h
    rw [h]

theorem vecLt_scale_pos {N : Nat} (scale : Fin N → Int) (hpos : ∀ i : Fin N, 0 < scale i)
    {a b : Fin N → Int} (h : VecLt a b) :
    VecLt (fun i => scale i * a i) (fun i => scale i * b i) := by
  obtain ⟨i, hi_eq, hi_lt⟩ := h
  exact ⟨i,
    fun j hj => by simp [hi_eq j hj],
    Int.mul_lt_mul_of_pos_left hi_lt (hpos i)⟩

theorem vecLt_scale_pos_iff {N : Nat} (scale : Fin N → Int) (hpos : ∀ i : Fin N, 0 < scale i)
    (a b : Fin N → Int) :
    VecLt (fun i => scale i * a i) (fun i => scale i * b i) ↔ VecLt a b := by
  constructor
  · rintro ⟨i, hi_eq, hi_lt⟩
    refine ⟨i, fun j hj => ?_, ?_⟩
    · exact Int.eq_of_mul_eq_mul_left (Int.ne_of_gt (hpos j)) (hi_eq j hj)
    · exact Int.lt_of_mul_lt_mul_left hi_lt (Int.le_of_lt (hpos i))
  · exact vecLt_scale_pos scale hpos

theorem vecPrefixLt_irrefl {N : Nat} (k : Nat) (a : Fin N → Int) : ¬ VecPrefixLt k a a := by
  rintro ⟨i, _, _, hlt⟩
  exact Int.lt_irrefl (a i) hlt

theorem vecPrefixLt_trans {N : Nat} {k : Nat} {a b c : Fin N → Int}
    (hab : VecPrefixLt k a b) (hbc : VecPrefixLt k b c) : VecPrefixLt k a c := by
  obtain ⟨i, hi_k, hi_eq, hi_lt⟩ := hab
  obtain ⟨m, hm_k, hm_eq, hm_lt⟩ := hbc
  by_cases him : i < m
  · refine ⟨i, hi_k, fun j hj => ?_, ?_⟩
    · rw [hi_eq j hj, hm_eq j (Fin.lt_trans hj him)]
    · rw [← hm_eq i him]; exact hi_lt
  · by_cases hmi : m < i
    · refine ⟨m, hm_k, fun j hj => ?_, ?_⟩
      · rw [hi_eq j (Fin.lt_trans hj hmi), hm_eq j hj]
      · rw [hi_eq m hmi]; exact hm_lt
    · have heq : i = m := Fin.ext (by omega)
      subst heq
      refine ⟨i, hi_k, fun j hj => ?_, Int.lt_trans hi_lt hm_lt⟩
      rw [hi_eq j hj, hm_eq j hj]

theorem vecPrefixLt_add_right {N : Nat} {k : Nat} {a b : Fin N → Int} (δ : Fin N → Int)
    (h : VecPrefixLt k a b) :
    VecPrefixLt k (fun i => a i + δ i) (fun i => b i + δ i) := by
  obtain ⟨i, hi_k, hi_eq, hi_lt⟩ := h
  exact ⟨i, hi_k, fun j hj => by simp [hi_eq j hj], Int.add_lt_add_right hi_lt (δ i)⟩

theorem vecPrefixLt_scale_pos {N : Nat} (scale : Fin N → Int) (hpos : ∀ i : Fin N, 0 < scale i)
    {k : Nat} {a b : Fin N → Int} (h : VecPrefixLt k a b) :
    VecPrefixLt k (fun i => scale i * a i) (fun i => scale i * b i) := by
  obtain ⟨i, hi_k, hi_eq, hi_lt⟩ := h
  exact ⟨i, hi_k,
    fun j hj => by simp [hi_eq j hj],
    Int.mul_lt_mul_of_pos_left hi_lt (hpos i)⟩

theorem vecLt_of_prefixLt {N : Nat} {k : Nat} {a b : Fin N → Int}
    (h : VecPrefixLt k a b) : VecLt a b := by
  obtain ⟨i, _, hi_eq, hi_lt⟩ := h
  exact ⟨i, hi_eq, hi_lt⟩

/-! ## 5. Lexicographic order on combat-stat vectors -/

/-- Strict lexicographic order on combat-stat vectors (smaller wins tie-breaks). -/
def StatLt (a b : StatVec) : Prop :=
  ∃ i : StatIdx, (∀ j : StatIdx, j < i → a j = b j) ∧ a i < b i

/-- Weak lexicographic order on combat-stat vectors. -/
def StatLe (a b : StatVec) : Prop :=
  a = b ∨ StatLt a b

theorem statLt_irrefl (a : StatVec) : ¬ StatLt a a := by
  rintro ⟨i, _, hlt⟩
  exact Nat.lt_irrefl (a i) hlt

theorem statLt_trans {a b c : StatVec} (hab : StatLt a b) (hbc : StatLt b c) : StatLt a c := by
  obtain ⟨i, hi_eq, hi_lt⟩ := hab
  obtain ⟨k, hk_eq, hk_lt⟩ := hbc
  by_cases hik : i < k
  · refine ⟨i, fun j hj => ?_, ?_⟩
    · rw [hi_eq j hj, hk_eq j (Fin.lt_trans hj hik)]
    · rw [← hk_eq i hik]; exact hi_lt
  · by_cases hki : k < i
    · refine ⟨k, fun j hj => ?_, ?_⟩
      · rw [hi_eq j (Fin.lt_trans hj hki), hk_eq j hj]
      · rw [hi_eq k hki]; exact hk_lt
    · have heq : i = k := Fin.le_antisymm (Fin.not_lt.mp hki) (Fin.not_lt.mp hik)
      subst heq
      refine ⟨i, fun j hj => ?_, Nat.lt_trans hi_lt hk_lt⟩
      rw [hi_eq j hj, hk_eq j hj]

theorem statLt_trichotomy (a b : StatVec) :
    StatLt a b ∨ a = b ∨ StatLt b a := by
  cases findFirstDiff a b with
  | inl heq => exact Or.inr (Or.inl heq)
  | inr hdiff =>
    obtain ⟨i, hi_eq, hi_ne⟩ := hdiff
    rcases Nat.lt_or_gt_of_ne hi_ne with hlt | hgt
    · exact Or.inl ⟨i, hi_eq, hlt⟩
    · exact Or.inr (Or.inr ⟨i, fun j hj => (hi_eq j hj).symm, hgt⟩)

/-- Updating stat `k` to the same value on both sides preserves `StatLt` when
    stats `≥ k` already agree (e.g. during stat-order DP on partial allocations). -/
theorem statLt_update_same_ge {x y : StatVec} {k : StatIdx} (v : Nat)
    (hge : ∀ j : StatIdx, k ≤ j → x j = y j) (hlt : StatLt x y) :
    StatLt (updateStat x k v) (updateStat y k v) := by
  obtain ⟨i, hi_eq, hi_lt⟩ := hlt
  have hik : i < k := by
    by_cases hlt : i < k
    · exact hlt
    · have hki : k ≤ i := Fin.not_lt.mp hlt
      have heq := hge i hki
      omega
  refine ⟨i, fun j hj => ?_, ?_⟩
  · have hjk : j ≠ k := Fin.ne_of_lt (Fin.lt_trans hj hik)
    simp [hjk, hi_eq j hj]
  · have hne : i ≠ k := Fin.ne_of_lt hik
    simp [hne, hi_lt]

/-- Updating stat `k` to the same value on both sides preserves `StatLe` when
    stats `> k` agree. -/
theorem statLe_update_same_gt {x y : StatVec} {k : StatIdx} (v : Nat)
    (hgt : ∀ j : StatIdx, k < j → x j = y j) (hlt : StatLt x y) :
    StatLe (updateStat x k v) (updateStat y k v) := by
  obtain ⟨i, hi_eq, hi_lt⟩ := hlt
  by_cases hik : i < k
  · right
    refine ⟨i, fun j hj => ?_, ?_⟩
    · have hjk : j ≠ k := Fin.ne_of_lt (Fin.lt_trans hj hik)
      simp [hjk, hi_eq j hj]
    · have hne : i ≠ k := Fin.ne_of_lt hik
      simp [hne, hi_lt]
  · have heq_ik : i = k := by
      by_cases heq : i = k
      · exact heq
      · have hki : k < i := Nat.lt_of_le_of_ne (Fin.not_lt.mp hik) (fun h => heq (Fin.ext h).symm)
        have h := hgt i hki
        omega
    subst heq_ik
    left
    funext j
    by_cases hji : j < i
    · have hne : j ≠ i := Fin.ne_of_lt hji
      simp [hne, hi_eq j hji]
    · by_cases hjeq : j = i
      · subst hjeq; simp
      · have hij : i < j := Nat.lt_of_le_of_ne (Fin.not_lt.mp hji) (fun h => hjeq (Fin.ext h).symm)
        simp [hjeq, hgt j hij]

/-- Updating stat `k` to `v < w` makes the vector strictly smaller when stats `< k` agree. -/
theorem statLt_update_lt_of_eq_lt {x y : StatVec} {k : StatIdx} {v w : Nat}
    (hlt_eq : ∀ j : StatIdx, j < k → x j = y j) (hvw : v < w) :
    StatLt (updateStat x k v) (updateStat y k w) := by
  refine ⟨k, fun j hj => ?_, ?_⟩
  · have hne : j ≠ k := Fin.ne_of_lt hj
    simp [hne, hlt_eq j hj]
  · simp [hvw]

/-! ## 6. Full optimizer key `K_o(x) = (M_o(x), -x)` -/

/-- Full comparison key pairing `N` exact integer metrics with a combat-stat vector. -/
@[ext]
structure LexKey (N : Nat) where
  metrics : Fin N → Int
  stats : StatVec

/-- Strict preference order: `LexLt a b` means `b` strictly beats `a`.
    Higher metrics win; on metric ties, lexicographically smaller combat stats win. -/
def LexLt {N : Nat} (a b : LexKey N) : Prop :=
  VecLt a.metrics b.metrics ∨ (a.metrics = b.metrics ∧ StatLt b.stats a.stats)

/-- Weak preference order: `LexLe a b` means `b` is at least as good as `a`. -/
def LexLe {N : Nat} (a b : LexKey N) : Prop :=
  a = b ∨ LexLt a b

theorem lexLt_irrefl {N : Nat} (a : LexKey N) : ¬ LexLt a a := by
  rintro (h | ⟨_, hs⟩)
  · exact vecLt_irrefl a.metrics h
  · exact statLt_irrefl a.stats hs

theorem lexLt_trans {N : Nat} {a b c : LexKey N}
    (hab : LexLt a b) (hbc : LexLt b c) : LexLt a c := by
  rcases hab with hm1 | ⟨he1, hs1⟩ <;> rcases hbc with hm2 | ⟨he2, hs2⟩
  · exact Or.inl (vecLt_trans hm1 hm2)
  · exact Or.inl (he2 ▸ hm1)
  · exact Or.inl (he1.symm ▸ hm2)
  · exact Or.inr ⟨he1.trans he2, statLt_trans hs2 hs1⟩

theorem lexLt_trichotomy {N : Nat} (a b : LexKey N) :
    LexLt a b ∨ a = b ∨ LexLt b a := by
  rcases vecLt_trichotomy a.metrics b.metrics with hm | hm | hm
  · exact Or.inl (Or.inl hm)
  · rcases statLt_trichotomy b.stats a.stats with hs | hs | hs
    · exact Or.inl (Or.inr ⟨hm, hs⟩)
    · exact Or.inr (Or.inl (LexKey.ext hm hs.symm))
    · exact Or.inr (Or.inr (Or.inr ⟨hm.symm, hs⟩))
  · exact Or.inr (Or.inr (Or.inl hm))

theorem lexLe_refl {N : Nat} (a : LexKey N) : LexLe a a :=
  Or.inl rfl

theorem lexLe_trans {N : Nat} {a b c : LexKey N}
    (hab : LexLe a b) (hbc : LexLe b c) : LexLe a c := by
  cases hab with
  | inl h => subst h; exact hbc
  | inr h =>
    cases hbc with
    | inl h' => subst h'; exact Or.inr h
    | inr h' => exact Or.inr (lexLt_trans h h')

theorem lexLe_total {N : Nat} (a b : LexKey N) : LexLe a b ∨ LexLe b a := by
  rcases lexLt_trichotomy a b with h | h | h
  · exact Or.inl (Or.inr h)
  · exact Or.inl (Or.inl h)
  · exact Or.inr (Or.inr h)

theorem lexLe_antisymm {N : Nat} {a b : LexKey N}
    (hab : LexLe a b) (hba : LexLe b a) : a = b := by
  cases hab with
  | inl h => exact h
  | inr h =>
    cases hba with
    | inl h' => exact h'.symm
    | inr h' => exact absurd (lexLt_trans h h') (lexLt_irrefl a)

/-- Adding a metric delta and updating stat `k` to the same value `v` preserves
    strict preference when stats `≥ k` already agree. -/
theorem lexLt_add_delta {N : Nat} {a b : LexKey N} (δ : Fin N → Int) {k : StatIdx} (v : Nat)
    (hge : ∀ j : StatIdx, k ≤ j → a.stats j = b.stats j) (hlt : LexLt a b) :
    LexLt ⟨fun r => a.metrics r + δ r, updateStat a.stats k v⟩
          ⟨fun r => b.metrics r + δ r, updateStat b.stats k v⟩ := by
  rcases hlt with hm | ⟨he, hs⟩
  · exact Or.inl (vecLt_add_right δ hm)
  · refine Or.inr ⟨?_, ?_⟩
    · funext r; simp [he]
    · exact statLt_update_same_ge v (fun j hj => (hge j hj).symm) hs

/-- Adding a metric delta and updating stat `k` to the same value `v` preserves
    weak preference when stats `≥ k` already agree. -/
theorem lexLe_add_delta {N : Nat} {a b : LexKey N} (δ : Fin N → Int) {k : StatIdx} (v : Nat)
    (hge : ∀ j : StatIdx, k ≤ j → a.stats j = b.stats j) (hle : LexLe a b) :
    LexLe ⟨fun r => a.metrics r + δ r, updateStat a.stats k v⟩
          ⟨fun r => b.metrics r + δ r, updateStat b.stats k v⟩ := by
  cases hle with
  | inl h => subst h; exact lexLe_refl _
  | inr h => exact Or.inr (lexLt_add_delta δ v hge h)

/-- Adding a metric delta without changing stats preserves strict preference. -/
theorem lexLt_add_metrics {N : Nat} {a b : LexKey N} (δ : Fin N → Int)
    (hlt : LexLt a b) :
    LexLt ⟨fun r => a.metrics r + δ r, a.stats⟩
          ⟨fun r => b.metrics r + δ r, b.stats⟩ := by
  rcases hlt with hm | ⟨he, hs⟩
  · exact Or.inl (vecLt_add_right δ hm)
  · exact Or.inr ⟨by funext r; simp [he], hs⟩

/-- Adding a metric delta without changing stats preserves weak preference. -/
theorem lexLe_add_metrics {N : Nat} {a b : LexKey N} (δ : Fin N → Int)
    (hle : LexLe a b) :
    LexLe ⟨fun r => a.metrics r + δ r, a.stats⟩
          ⟨fun r => b.metrics r + δ r, b.stats⟩ := by
  cases hle with
  | inl h => subst h; exact lexLe_refl _
  | inr h => exact Or.inr (lexLt_add_metrics δ h)

/-- A strict improvement on any leading metric prefix strictly improves the full key. -/
theorem lexLt_of_prefixLt {N : Nat} {k : Nat} {a b : LexKey N}
    (h : VecPrefixLt k a.metrics b.metrics) : LexLt a b :=
  Or.inl (vecLt_of_prefixLt h)

/-! ## 7. Computable decidability instances -/

instance instDecidableEqFunFin {N : Nat} {α : Type} [DecidableEq α] (a b : Fin N → α) :
    Decidable (a = b) :=
  decidable_of_iff (∀ i : Fin N, a i = b i)
    ⟨funext, fun h i => congrFun h i⟩

instance instDecidableRelVecLt {N : Nat} : DecidableRel (@VecLt N) :=
  fun a b => inferInstanceAs (Decidable (∃ i : Fin N, (∀ j : Fin N, j < i → a j = b j) ∧ a i < b i))

instance instDecidableRelVecLe {N : Nat} : DecidableRel (@VecLe N) :=
  fun a b => inferInstanceAs (Decidable (a = b ∨ VecLt a b))

instance instDecidableRelStatLt : DecidableRel StatLt :=
  fun a b => inferInstanceAs (Decidable (∃ i : StatIdx, (∀ j : StatIdx, j < i → a j = b j) ∧ a i < b i))

instance instDecidableRelStatLe : DecidableRel StatLe :=
  fun a b => inferInstanceAs (Decidable (a = b ∨ StatLt a b))

instance instDecidableEqLexKey {N : Nat} : DecidableEq (LexKey N) :=
  fun a b =>
    decidable_of_iff (a.metrics = b.metrics ∧ a.stats = b.stats)
      ⟨fun ⟨hm, hs⟩ => LexKey.ext hm hs, fun h => h ▸ ⟨rfl, rfl⟩⟩

instance instDecidableRelLexLt {N : Nat} : DecidableRel (@LexLt N) :=
  fun a b => inferInstanceAs (Decidable (VecLt a.metrics b.metrics ∨ (a.metrics = b.metrics ∧ StatLt b.stats a.stats)))

instance instDecidableRelLexLe {N : Nat} : DecidableRel (@LexLe N) :=
  fun a b => inferInstanceAs (Decidable (a = b ∨ LexLt a b))

/-! ## 8. Selection helpers for DP recurrences -/

/-- Return the preferred (greater under `LexLe`) of two optional keys. -/
def bestLex {N : Nat} : Option (LexKey N) → Option (LexKey N) → Option (LexKey N)
  | none, b => b
  | a, none => a
  | some a, some b => if LexLt a b then some b else some a

theorem bestLex_eq_left_or_right {N : Nat} (oa ob : Option (LexKey N)) :
    bestLex oa ob = oa ∨ bestLex oa ob = ob := by
  cases oa with
  | none => exact Or.inr rfl
  | some a =>
    cases ob with
    | none => exact Or.inl rfl
    | some b =>
      by_cases h : LexLt a b <;> simp [bestLex, h]

theorem bestLex_none_iff {N : Nat} (oa ob : Option (LexKey N)) :
    bestLex oa ob = none ↔ oa = none ∧ ob = none := by
  cases oa with
  | none => cases ob <;> simp [bestLex]
  | some a =>
    cases ob with
    | none => simp [bestLex]
    | some b =>
      unfold bestLex
      split <;> simp

theorem bestLex_ge_left {N : Nat} {oa ob : Option (LexKey N)} {a : LexKey N}
    (ha : oa = some a) : ∃ c : LexKey N, bestLex oa ob = some c ∧ LexLe a c := by
  subst ha
  cases ob with
  | none => exact ⟨a, rfl, lexLe_refl a⟩
  | some b =>
    unfold bestLex
    by_cases h : LexLt a b
    · exact ⟨b, by simp [h], Or.inr h⟩
    · exact ⟨a, by simp [h], lexLe_refl a⟩

theorem bestLex_ge_right {N : Nat} {oa ob : Option (LexKey N)} {b : LexKey N}
    (hb : ob = some b) : ∃ c : LexKey N, bestLex oa ob = some c ∧ LexLe b c := by
  subst hb
  cases oa with
  | none => exact ⟨b, rfl, lexLe_refl b⟩
  | some a =>
    unfold bestLex
    by_cases h : LexLt a b
    · exact ⟨b, by simp [h], lexLe_refl b⟩
    · refine ⟨a, by simp [h], ?_⟩
      rcases lexLt_trichotomy a b with hlt | heq | hgt
      · exact absurd hlt h
      · exact Or.inl heq.symm
      · exact Or.inr hgt

/-- Select the element of `xs` maximizing `f : α → Option (LexKey N)` under `LexLe`. -/
def bestOver {α : Type} {N : Nat} (f : α → Option (LexKey N)) : List α → Option (LexKey N)
  | [] => none
  | x :: xs => bestLex (f x) (bestOver f xs)

theorem bestOver_mem {α : Type} {N : Nat} (f : α → Option (LexKey N)) (xs : List α)
    {k : LexKey N} (h : bestOver f xs = some k) :
    ∃ x ∈ xs, f x = some k := by
  induction xs with
  | nil => simp [bestOver] at h
  | cons x xs ih =>
    simp only [bestOver] at h
    rcases bestLex_eq_left_or_right (f x) (bestOver f xs) with hleft | hright
    · exact ⟨x, by simp, hleft.symm.trans h⟩
    · obtain ⟨y, hy, hfy⟩ := ih (hright.symm.trans h)
      exact ⟨y, by simp [hy], hfy⟩

theorem bestOver_ge {α : Type} {N : Nat} (f : α → Option (LexKey N)) (xs : List α)
    {x : α} (hx : x ∈ xs) {k : LexKey N} (hk : f x = some k) :
    ∃ m : LexKey N, bestOver f xs = some m ∧ LexLe k m := by
  induction xs with
  | nil => cases hx
  | cons y ys ih =>
    simp only [bestOver]
    cases List.mem_cons.mp hx with
    | inl hxy =>
      subst hxy
      exact bestLex_ge_left hk
    | inr hys =>
      obtain ⟨m, hm, hkm⟩ := ih hys
      obtain ⟨c, hc, hmc⟩ := bestLex_ge_right hm
      exact ⟨c, hc, lexLe_trans hkm hmc⟩

theorem bestOver_eq_none_iff {α : Type} {N : Nat} (f : α → Option (LexKey N)) (xs : List α) :
    bestOver f xs = none ↔ ∀ x ∈ xs, f x = none := by
  induction xs with
  | nil => simp [bestOver]
  | cons x xs ih =>
    simp only [bestOver, bestLex_none_iff, ih, List.mem_cons, forall_eq_or_imp]

/-! ## 9. Non-additive correction bonus -/

/-- Non-additive correction bonus: returns the most negative element if any
    element is strictly negative, otherwise returns the sum of all elements
    (0 on the empty list). -/
def corrBonus (xs : List Int) : Int :=
  let m := xs.foldl min 0
  if m < 0 then m else xs.sum

end EldenRingOpt
