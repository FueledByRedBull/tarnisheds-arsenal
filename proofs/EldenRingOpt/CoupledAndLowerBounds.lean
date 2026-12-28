/-
  Module 6: Non-additive correction bonuses, coupled-stat tail completion,
  fixed-loadout AR/bleed Pareto completeness, exact sacrifice ceiling, and
  information-theoretic lower bounds (`docs/design/optimizer-math.md` §3, §5, §8).

  Pure Lean 4 (`Init` only), zero `sorry`, zero custom axioms.
-/
import EldenRingOpt.Basic

namespace EldenRingOpt

/-! ## 1. Non-additive correction bonus & coupled-stat tail completion (§3, §5) -/

@[simp]
theorem corrBonus_nil : corrBonus [] = 0 := rfl

private theorem foldl_min_le_init (xs : List Int) (init : Int) :
    xs.foldl min init ≤ init := by
  induction xs generalizing init with
  | nil => exact Int.le_refl init
  | cons x xs ih =>
    simp only [List.foldl_cons]
    have h1 := ih (min init x)
    have h2 : min init x ≤ init := by omega
    exact Int.le_trans h1 h2

private theorem foldl_min_le_mem (xs : List Int) (init x : Int) (hx : x ∈ xs) :
    xs.foldl min init ≤ x := by
  induction xs generalizing init with
  | nil => cases hx
  | cons y ys ih =>
    simp only [List.foldl_cons]
    cases List.mem_cons.mp hx with
    | inl hxy =>
      subst hxy
      have h1 := foldl_min_le_init ys (min init x)
      have h2 : min init x ≤ x := by omega
      exact Int.le_trans h1 h2
    | inr hys =>
      exact ih (min init y) hys

private theorem foldl_min_ge_of_forall_ge (xs : List Int) (init bound : Int)
    (hinit : bound ≤ init) (hxs : ∀ x ∈ xs, bound ≤ x) :
    bound ≤ xs.foldl min init := by
  induction xs generalizing init with
  | nil => exact hinit
  | cons x xs ih =>
    simp only [List.foldl_cons]
    apply ih
    · have hx := hxs x (List.mem_cons_self ..)
      omega
    · intro y hy
      exact hxs y (List.mem_cons_of_mem x hy)

private theorem sum_nonneg_of_forall_nonneg (xs : List Int)
    (hxs : ∀ x ∈ xs, 0 ≤ x) : 0 ≤ xs.sum := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    simp only [List.sum_cons]
    have hx := hxs x (List.mem_cons_self ..)
    have hrest := ih (fun y hy => hxs y (List.mem_cons_of_mem x hy))
    omega

private theorem foldl_min_zero_nonneg_imp_sum_nonneg (xs : List Int)
    (h : 0 ≤ xs.foldl min 0) : 0 ≤ xs.sum := by
  apply sum_nonneg_of_forall_nonneg
  intro x hx
  have hle := foldl_min_le_mem xs 0 x hx
  omega

private theorem foldl_min_map_mul_pos (s : Int) (hs : 0 < s) (xs : List Int) (init : Int) :
    (xs.map (s * ·)).foldl min (s * init) = s * xs.foldl min init := by
  induction xs generalizing init with
  | nil => rfl
  | cons x xs ih =>
    simp only [List.map_cons, List.foldl_cons]
    have hmin : min (s * init) (s * x) = s * min init x := by
      by_cases h : init ≤ x
      · have hs' : s * init ≤ s * x := Int.mul_le_mul_of_nonneg_left h (Int.le_of_lt hs)
        rw [Int.min_eq_left hs', Int.min_eq_left h]
      · have h' : x ≤ init := Int.le_of_not_le h
        have hs' : s * x ≤ s * init := Int.mul_le_mul_of_nonneg_left h' (Int.le_of_lt hs)
        rw [Int.min_eq_right hs', Int.min_eq_right h']
    rw [hmin]
    exact ih (min init x)

private theorem listSumInt_map_mul (s : Int) (xs : List Int) :
    (xs.map (s * ·)).sum = s * xs.sum := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    simp only [List.map_cons, List.sum_cons, ih, Int.mul_add]

/-- Positive scaling commutes with `corrBonus`, preserving the minimum-vs-sum branch. -/
theorem corrBonus_scale_pos (s : Int) (hs : 0 < s) (xs : List Int) :
    corrBonus (xs.map (s * ·)) = s * corrBonus xs := by
  unfold corrBonus
  have hmin : (xs.map (s * ·)).foldl min 0 = s * xs.foldl min 0 := by
    have h := foldl_min_map_mul_pos s hs xs 0
    simpa [Int.mul_zero] using h
  rw [hmin]
  by_cases hneg : xs.foldl min 0 < 0
  · have hsneg : s * xs.foldl min 0 < 0 := by
      have hlt := Int.mul_lt_mul_of_pos_left hneg hs
      simpa [Int.mul_zero] using hlt
    simp [hneg, hsneg]
  · have hnn : 0 ≤ xs.foldl min 0 := Int.not_lt.mp hneg
    have hsnn : 0 ≤ s * xs.foldl min 0 := Int.mul_nonneg (Int.le_of_lt hs) hnn
    have hsnot : ¬ (s * xs.foldl min 0 < 0) := Int.not_lt.mpr hsnn
    simp [hneg, hsnot, listSumInt_map_mul]

/-- Pure-`Init` pairwise list relation (equivalent to Mathlib's `List.Forall₂`). -/
inductive Forall₂ {α β : Type} (R : α → β → Prop) : List α → List β → Prop where
  | nil : Forall₂ R [] []
  | cons {a : α} {b : β} {as : List α} {bs : List β} :
      R a b → Forall₂ R as bs → Forall₂ R (a :: as) (b :: bs)

private theorem foldl_min_le_of_forall2 {xs ys : List Int} {a b : Int}
    (hab : a ≤ b) (h : Forall₂ (· ≤ ·) xs ys) :
    xs.foldl min a ≤ ys.foldl min b := by
  induction h generalizing a b with
  | nil => exact hab
  | cons hxy _ ih =>
    simp only [List.foldl_cons]
    exact ih (by omega)

private theorem sum_le_of_forall2 {xs ys : List Int}
    (h : Forall₂ (· ≤ ·) xs ys) : xs.sum ≤ ys.sum := by
  induction h with
  | nil => simp
  | cons hxy _ ih =>
    simp only [List.sum_cons]
    omega

/-- `corrBonus` is monotone under pointwise `≤` across lists of equal length,
    including transitions from a negative minimum to a nonnegative sum. -/
theorem corrBonus_mono {xs ys : List Int} (h : Forall₂ (· ≤ ·) xs ys) :
    corrBonus xs ≤ corrBonus ys := by
  unfold corrBonus
  have hmin : xs.foldl min 0 ≤ ys.foldl min 0 :=
    foldl_min_le_of_forall2 (Int.le_refl 0) h
  by_cases hx : xs.foldl min 0 < 0
  · by_cases hy : ys.foldl min 0 < 0
    · simpa [hx, hy] using hmin
    · have hynn : 0 ≤ ys.foldl min 0 := Int.not_lt.mp hy
      have hysum : 0 ≤ ys.sum := foldl_min_zero_nonneg_imp_sum_nonneg ys hynn
      simp only [hx, hy, ↓reduceIte]
      omega
  · have hxnn : 0 ≤ xs.foldl min 0 := Int.not_lt.mp hx
    have hynot : ¬ (ys.foldl min 0 < 0) := by omega
    have hsum : xs.sum ≤ ys.sum := sum_le_of_forall2 h
    simpa [hx, hynot] using hsum

/-- Characterization: if `corrBonus xs` is evaluated on a list with some negative
    element, it equals the minimum element; otherwise it equals the sum. -/
theorem corrBonus_eq_sum_of_forall_nonneg {xs : List Int} (h : ∀ x ∈ xs, 0 ≤ x) :
    corrBonus xs = xs.sum := by
  unfold corrBonus
  have hnn : 0 ≤ xs.foldl min 0 := foldl_min_ge_of_forall_ge xs 0 0 (Int.le_refl 0) h
  simp [Int.not_lt.mpr hnn]

/-- Merge coupled-stat values `xC` (where `C i = true`) with uncoupled-stat
    values `xU` (where `C i = false`). -/
def mergeStats (C : StatIdx → Bool) (xC xU : StatVec) : StatVec :=
  fun i => if C i then xC i else xU i

@[simp]
theorem mergeStats_of_true (C : StatIdx → Bool) (xC xU : StatVec) {i : StatIdx}
    (hi : C i = true) : mergeStats C xC xU i = xC i := by
  simp [mergeStats, hi]

@[simp]
theorem mergeStats_of_false (C : StatIdx → Bool) (xC xU : StatVec) {i : StatIdx}
    (hi : C i = false) : mergeStats C xC xU i = xU i := by
  simp [mergeStats, hi]

/-- Replacing `u₁` and `u₂` on coupled stats `C` with the same fixed vector `xC`
    preserves strict stat tie-break order whenever `u₁` and `u₂` agree outside
    a disjoint uncoupled set `U`. -/
theorem statLt_mergeStats {C U : StatIdx → Bool} (xC u₁ u₂ : StatVec)
    (hdisj : ∀ i : StatIdx, C i = true → U i = false)
    (hagree : ∀ i : StatIdx, U i = false → u₁ i = u₂ i)
    (hlt : StatLt u₁ u₂) :
    StatLt (mergeStats C xC u₁) (mergeStats C xC u₂) := by
  obtain ⟨i, hi_eq, hi_lt⟩ := hlt
  have hCi : C i = false := by
    cases h : C i
    · rfl
    · have heq := hagree i (hdisj i h)
      omega
  refine ⟨i, fun j hj => ?_, ?_⟩
  · cases h : C j
    · simp [mergeStats, h, hi_eq j hj]
    · simp [mergeStats, h]
  · simp [mergeStats, hCi, hi_lt]

/-- `mergeStats` preserves box bounds when both components lie in bounds. -/
theorem inBounds_mergeStats {b : Bounds} {C : StatIdx → Bool} {xC xU : StatVec}
    (hC : inBounds b xC) (hU : inBounds b xU) :
    inBounds b (mergeStats C xC xU) := by
  intro i
  cases h : C i
  · simpa [mergeStats, h] using hU i
  · simpa [mergeStats, h] using hC i

private theorem spent_eq_sum_of_agree {b : Bounds} {C U : StatIdx → Bool}
    (xC u₁ u₂ : StatVec)
    (hdisj : ∀ i : StatIdx, C i = true → U i = false)
    (hagree : ∀ i : StatIdx, U i = false → u₁ i = u₂ i)
    (hspend : spent b u₁ = spent b u₂) :
    spent b (mergeStats C xC u₁) = spent b (mergeStats C xC u₂) := by
  have hterm : ∀ i : StatIdx,
      (mergeStats C xC u₁ i - b.mins i) + (u₂ i - b.mins i) =
      (mergeStats C xC u₂ i - b.mins i) + (u₁ i - b.mins i) := by
    intro i
    cases h : C i
    · simp [mergeStats, h]; omega
    · have heq := hagree i (hdisj i h)
      simp [mergeStats, h, heq]
  have h0 := hterm 0; have h1 := hterm 1; have h2 := hterm 2
  have h3 := hterm 3; have h4 := hterm 4
  rw [spent_eq_add, spent_eq_add] at hspend ⊢
  omega

/-- Adding a fixed coupled metric vector and merging fixed coupled stats `xC`
    preserves `LexLe` between two uncoupled allocations agreeing outside `U`. -/
theorem lexLe_mergeStats_add_metrics {N : Nat} {C U : StatIdx → Bool}
    (xC : StatVec) (δ : Fin N → Int) {a b : LexKey N}
    (hdisj : ∀ i : StatIdx, C i = true → U i = false)
    (hagree : ∀ i : StatIdx, U i = false → a.stats i = b.stats i)
    (hle : LexLe a b) :
    LexLe ⟨fun r => a.metrics r + δ r, mergeStats C xC a.stats⟩
          ⟨fun r => b.metrics r + δ r, mergeStats C xC b.stats⟩ := by
  have hadd := lexLe_add_metrics δ hle
  cases hadd with
  | inl heq =>
    have hm := congrArg LexKey.metrics heq
    have hs := congrArg LexKey.stats heq
    exact Or.inl (LexKey.ext hm (by dsimp at hs; rw [hs]))
  | inr hlt =>
    rcases hlt with hm | ⟨hm, hs⟩
    · exact Or.inr (Or.inl hm)
    · exact Or.inr (Or.inr ⟨hm,
        statLt_mergeStats xC b.stats a.stats hdisj
          (fun i hi => (hagree i hi).symm) hs⟩)

/-- Coupled-stat tail completion optimality (§5):
    When stats are partitioned into disjoint coupled `C` and uncoupled `U`, with
    coupled stats fixed to `xC` and the full metric vector decomposing into a
    coupled contribution plus a separable uncoupled tail contribution, replacing
    any feasible uncoupled tail `xU` of spend `q` with the DP-optimal tail
    `tailOpt q` keeps the merged allocation feasible with identical spend and
    weakly improves (or preserves) the full `LexKey`. -/
theorem coupled_tail_completion_optimal {N : Nat} (b : Bounds)
    (C U : StatIdx → Bool)
    (hdisj : ∀ i : StatIdx, C i = true → U i = false)
    (fullMetrics coupledPart tailMetrics : StatVec → (Fin N → Int))
    (hdecomp : ∀ xC xU : StatVec,
      fullMetrics (mergeStats C xC xU) = fun r => tailMetrics xU r + coupledPart xC r)
    (tailOpt : Nat → Option (LexKey N))
    (q : Nat) (xC xU : StatVec) (best : LexKey N)
    (hopt_eq : tailOpt q = some best)
    (hbest_metrics : best.metrics = tailMetrics best.stats)
    (hbest_bounds : inBounds b best.stats)
    (hbest_spend : spent b best.stats = q)
    (hbest_dom : ∀ u : StatVec, inBounds b u → spent b u = q →
      (∀ i : StatIdx, U i = false → u i = b.mins i) →
      LexLe ⟨tailMetrics u, u⟩ best)
    (hbest_outside : ∀ i : StatIdx, U i = false → best.stats i = b.mins i)
    (hxC_bounds : inBounds b xC)
    (hxU_bounds : inBounds b xU)
    (hxU_spend : spent b xU = q)
    (hxU_outside : ∀ i : StatIdx, U i = false → xU i = b.mins i) :
    inBounds b (mergeStats C xC best.stats) ∧
    spent b (mergeStats C xC best.stats) = spent b (mergeStats C xC xU) ∧
    LexLe ⟨fullMetrics (mergeStats C xC xU), mergeStats C xC xU⟩
          ⟨fullMetrics (mergeStats C xC best.stats), mergeStats C xC best.stats⟩ := by
  have _ := hopt_eq
  have hagree : ∀ i : StatIdx, U i = false → xU i = best.stats i := by
    intro i hi
    rw [hxU_outside i hi, hbest_outside i hi]
  have hdom : LexLe ⟨tailMetrics xU, xU⟩ ⟨tailMetrics best.stats, best.stats⟩ := by
    have h := hbest_dom xU hxU_bounds hxU_spend hxU_outside
    rwa [show best = ⟨tailMetrics best.stats, best.stats⟩ from
      LexKey.ext hbest_metrics rfl] at h
  refine ⟨inBounds_mergeStats hxC_bounds hbest_bounds, ?_, ?_⟩
  · exact spent_eq_sum_of_agree xC best.stats xU hdisj
      (fun i hi => (hagree i hi).symm) (by rw [hbest_spend, hxU_spend])
  · rw [hdecomp xC xU, hdecomp xC best.stats]
    exact lexLe_mergeStats_add_metrics xC (coupledPart xC) hdisj hagree hdom

/-! ## 2. Fixed-loadout AR/bleed Pareto frontier & exact sacrifice ceiling (§8) -/

/-- A fixed-loadout evaluation point with exact AR, bleed, and combat-stat vector. -/
@[ext]
structure ArBleedPoint where
  ar : Int
  bleed : Int
  stats : StatVec

/-- Pareto dominance: `a` dominates `b` iff `a` is at least as good in both AR
    and bleed and strictly better in at least one. -/
def dominates (a b : ArBleedPoint) : Prop :=
  b.ar ≤ a.ar ∧ b.bleed ≤ a.bleed ∧ (b.ar < a.ar ∨ b.bleed < a.bleed)

theorem dominates_irrefl (a : ArBleedPoint) : ¬ dominates a a := by
  rintro ⟨_, _, h | h⟩ <;> omega

theorem dominates_trans {a b c : ArBleedPoint}
    (hab : dominates a b) (hbc : dominates b c) : dominates a c := by
  obtain ⟨h1, h2, h3⟩ := hab
  obtain ⟨h4, h5, h6⟩ := hbc
  refine ⟨Int.le_trans h4 h1, Int.le_trans h5 h2, ?_⟩
  rcases h3 with hlt | hlt <;> rcases h6 with hlt' | hlt' <;> omega

/-- A point is Pareto-undominated in `D` iff it belongs to `D` and no point in `D`
    dominates it. -/
def undominated (D : List ArBleedPoint) (p : ArBleedPoint) : Prop :=
  p ∈ D ∧ ∀ q ∈ D, ¬ dominates q p

/-- Fixed-loadout Pareto completeness (§8): when bleed depends only on ARC
    (`p.stats 4`), retaining a highest-AR representative for every feasible ARC
    value preserves every Pareto-undominated `(ar, bleed)` pair in both directions. -/
theorem pareto_arc_representative_complete
    (D R : List ArBleedPoint)
    (bleed_arc_only : ∀ p ∈ D, ∀ q ∈ D, p.stats 4 = q.stats 4 → p.bleed = q.bleed)
    (hR_sub : ∀ r ∈ R, r ∈ D)
    (hR_rep : ∀ p ∈ D, ∃ r ∈ R, r.stats 4 = p.stats 4 ∧ p.ar ≤ r.ar) :
    (∀ p, undominated D p → ∃ r, undominated R r ∧ r.ar = p.ar ∧ r.bleed = p.bleed) ∧
    (∀ r, undominated R r → undominated D r) := by
  constructor
  · intro p ⟨hpD, hpUndom⟩
    obtain ⟨r, hrR, hrArc, hrAr⟩ := hR_rep p hpD
    have hrD : r ∈ D := hR_sub r hrR
    have hrBleed : r.bleed = p.bleed := bleed_arc_only r hrD p hpD hrArc
    have hArEq : r.ar = p.ar := by
      by_cases hlt : p.ar < r.ar
      · exact absurd ⟨hrAr, by omega, Or.inl hlt⟩ (hpUndom r hrD)
      · omega
    refine ⟨r, ⟨hrR, fun r' hr'R hdom => ?_⟩, hArEq, hrBleed⟩
    have hr'D : r' ∈ D := hR_sub r' hr'R
    have hdom_p : dominates r' p := by
      obtain ⟨h1, h2, h3⟩ := hdom
      exact ⟨by omega, by omega, by omega⟩
    exact hpUndom r' hr'D hdom_p
  · intro r ⟨hrR, hrUndom⟩
    have hrD : r ∈ D := hR_sub r hrR
    refine ⟨hrD, fun q hqD hdom => ?_⟩
    obtain ⟨r', hr'R, hr'Arc, hr'Ar⟩ := hR_rep q hqD
    have hr'D : r' ∈ D := hR_sub r' hr'R
    have hr'Bleed : r'.bleed = q.bleed := bleed_arc_only r' hr'D q hqD hr'Arc
    have hdom_r : dominates r' r := by
      obtain ⟨h1, h2, h3⟩ := hdom
      exact ⟨by omega, by omega, by omega⟩
    exact hrUndom r' hr'R hdom_r

/-- Exact natural-number ceiling division, returning `0` on a zero denominator
    (matching zero maximum AR having zero sacrifice loss). -/
def ceilDiv (num den : Nat) : Nat :=
  if den = 0 then 0 else (num + den - 1) / den

private theorem ceilDiv_le_iff_pos (num den b : Nat) (hden : 0 < den) :
    ceilDiv num den ≤ b ↔ num ≤ b * den := by
  unfold ceilDiv
  simp only [Nat.ne_of_gt hden, ↓reduceIte]
  constructor
  · intro h
    have hmul : den * ((num + den - 1) / den) ≤ den * b := Nat.mul_le_mul_left den h
    have hrem : (num + den - 1) % den < den := Nat.mod_lt _ hden
    have hdiv := Nat.div_add_mod (num + den - 1) den
    have hcomm : den * b = b * den := Nat.mul_comm den b
    omega
  · intro h
    have hlt : num + den - 1 < (b + 1) * den := by
      have : (b + 1) * den = b * den + den := Nat.succ_mul b den
      omega
    have hdivlt : (num + den - 1) / den < b + 1 := (Nat.div_lt_iff_lt_mul hden).mpr hlt
    omega

/-- Exact sacrifice ceiling equivalence (§8): for any `ar ≤ maxAr` (including
    `maxAr = 0`), a point satisfies the hundredths-of-a-percent sacrifice limit `b`
    if and only if its precomputed ceiling loss is at most `b`. -/
theorem sacrifice_ceiling_iff (ar maxAr b : Nat) (hle : ar ≤ maxAr) :
    10000 * (maxAr - ar) ≤ b * maxAr ↔ ceilDiv (10000 * (maxAr - ar)) maxAr ≤ b := by
  by_cases hzero : maxAr = 0
  · subst hzero
    have har : ar = 0 := by omega
    subst har
    simp [ceilDiv]
  · have hpos : 0 < maxAr := Nat.pos_of_ne_zero hzero
    exact (ceilDiv_le_iff_pos (10000 * (maxAr - ar)) maxAr b hpos).symm

/-! ## 3. Formal information-theoretic lower bounds -/

/-- Single-step adversary lemma: for any finite domain `S`, any unqueried point
    `xStar ∈ S`, and any output `out ≠ xStar`, there exists an adversarial
    objective agreeing with `f` on every queried point that strictly prefers
    `xStar` over `out`. -/
theorem adversary_query_lower_bound {α : Type} [DecidableEq α]
    (f : α → Int) (S queried : List α) (xStar out : α)
    (hmem : xStar ∈ S) (hnotq : xStar ∉ queried) (hne : out ≠ xStar) :
    ∃ fAdv : α → Int, (∀ y ∈ queried, fAdv y = f y) ∧ fAdv out < fAdv xStar := by
  have _ := hmem
  refine ⟨fun y => if y = xStar then f out + 1 else f y, ?_, ?_⟩
  · intro y hy
    have hne_y : y ≠ xStar := fun h => hnotq (h ▸ hy)
    simp [hne_y]
  · simp [hne]; omega

/-- Deterministic adaptive query decision tree over oracle `α → Int` returning `β`. -/
inductive QueryTree (α β : Type) where
  | ret (out : β) : QueryTree α β
  | query (x : α) (next : Int → QueryTree α β) : QueryTree α β

/-- Execute a `QueryTree` against an oracle function `f`. -/
def evalTree {α β : Type} : QueryTree α β → (α → Int) → β
  | .ret out, _ => out
  | .query x next, f => evalTree (next (f x)) f

/-- Record the exact list of oracle points queried along the execution path on `f`. -/
def visitedPoints {α β : Type} : QueryTree α β → (α → Int) → List α
  | .ret _, _ => []
  | .query x next, f => x :: visitedPoints (next (f x)) f

/-- Two oracles agreeing on every point visited under `f` produce the same output. -/
theorem evalTree_congr {α β : Type} (tree : QueryTree α β) (f g : α → Int)
    (hagree : ∀ y ∈ visitedPoints tree f, g y = f y) :
    evalTree tree g = evalTree tree f := by
  induction tree with
  | ret out => rfl
  | query x next ih =>
    simp only [visitedPoints, List.mem_cons, forall_eq_or_imp] at hagree
    simp only [evalTree, hagree.1]
    exact ih (f x) hagree.2

private theorem length_le_of_nodup_subset {α : Type} [DecidableEq α] :
    ∀ (A B : List α), A.Nodup → (∀ x ∈ A, x ∈ B) → A.length ≤ B.length
  | [], _, _, _ => Nat.zero_le _
  | a :: as, B, hnd, hsub => by
    have ha_not_in : a ∉ as := (List.nodup_cons.mp hnd).1
    have has_nd : as.Nodup := (List.nodup_cons.mp hnd).2
    have ha_in_B : a ∈ B := hsub a (List.mem_cons_self ..)
    have hsub' : ∀ x ∈ as, x ∈ B.erase a := fun x hx => by
      have hxa : x ≠ a := fun h => ha_not_in (h ▸ hx)
      exact (List.mem_erase_of_ne hxa).mpr (hsub x (List.mem_cons_of_mem a hx))
    have ih := length_le_of_nodup_subset as (B.erase a) has_nd hsub'
    have hlen_erase : (B.erase a).length = B.length - 1 := List.length_erase_of_mem ha_in_B
    have hpos : 0 < B.length := List.length_pos_of_mem ha_in_B
    simp only [List.length_cons]
    omega

/-- On the constant-zero oracle, any exact adaptive argmax tree over `S` must
    query every element of `S` except possibly the single element it returns. -/
theorem decision_tree_must_query_all_on_zero {α : Type} [DecidableEq α]
    (tree : QueryTree α α) (S : List α)
    (hcorrect : ∀ f : α → Int, ∀ x ∈ S, f x ≤ f (evalTree tree f)) :
    ∀ x ∈ S, x ∈ visitedPoints tree (fun _ => 0) ∨ x = evalTree tree (fun _ => 0) := by
  let f0 : α → Int := fun _ => 0
  intro x hx
  by_cases hq : x ∈ visitedPoints tree f0
  · exact Or.inl hq
  · by_cases heq : x = evalTree tree f0
    · exact Or.inr heq
    · have hne : evalTree tree f0 ≠ x := fun h => heq h.symm
      obtain ⟨fAdv, hagree, hlt⟩ :=
        adversary_query_lower_bound f0 S (visitedPoints tree f0) x (evalTree tree f0) hx hq hne
      have heval : evalTree tree fAdv = evalTree tree f0 := evalTree_congr tree f0 fAdv hagree
      have hopt := hcorrect fAdv x hx
      rw [heval] at hopt
      omega

/-- Tight `|S| - 1` query lower bound for deterministic adaptive black-box argmax. -/
theorem decision_tree_argmax_lower_bound {α : Type} [DecidableEq α]
    (tree : QueryTree α α) (S : List α) (hnd : S.Nodup)
    (hcorrect : ∀ f : α → Int, ∀ x ∈ S, f x ≤ f (evalTree tree f)) :
    S.length ≤ (visitedPoints tree (fun _ => 0)).length + 1 := by
  let f0 : α → Int := fun _ => 0
  have hsub : ∀ x ∈ S, x ∈ evalTree tree f0 :: visitedPoints tree f0 := by
    intro x hx
    rcases decision_tree_must_query_all_on_zero tree S hcorrect x hx with hq | heq
    · exact List.mem_cons_of_mem _ hq
    · exact heq ▸ List.mem_cons_self ..
  simpa [List.length_cons] using
    length_le_of_nodup_subset S (evalTree tree f0 :: visitedPoints tree f0) hnd hsub

/-- Tight `|S|` query lower bound for deterministic adaptive black-box algorithms
    that must output both an argmax and its exact maximum value. -/
theorem decision_tree_maxval_lower_bound {α : Type} [DecidableEq α]
    (tree : QueryTree α (α × Int)) (S : List α) (hnd : S.Nodup)
    (hcorrect : ∀ f : α → Int,
      (evalTree tree f).2 = f (evalTree tree f).1 ∧
      ∀ x ∈ S, f x ≤ (evalTree tree f).2) :
    S.length ≤ (visitedPoints tree (fun _ => 0)).length := by
  let f0 : α → Int := fun _ => 0
  have hsub : ∀ x ∈ S, x ∈ visitedPoints tree f0 := by
    intro x hx
    by_cases hq : x ∈ visitedPoints tree f0
    · exact hq
    · let val := (evalTree tree f0).2
      let fAdv : α → Int := fun y => if y = x then val + 1 else f0 y
      have hagree : ∀ y ∈ visitedPoints tree f0, fAdv y = f0 y := by
        intro y hy
        have hne_y : y ≠ x := fun h => hq (h ▸ hy)
        simp [fAdv, hne_y]
      have heval : evalTree tree fAdv = evalTree tree f0 := evalTree_congr tree f0 fAdv hagree
      have hle := (hcorrect fAdv).2 x hx
      rw [heval] at hle
      simp [fAdv, val] at hle
      omega
  exact length_le_of_nodup_subset S (visitedPoints tree f0) hnd hsub

/-- Sound-bound pruning necessity (weak tie cutoff): no exact solver can skip a
    candidate `w₀` with `cutoff ≤ U w₀`, because an adversary can raise `score w₀`
    to `U w₀` without violating soundness or altering any other candidate. -/
theorem pruning_necessity_lower_bound {α : Type} [DecidableEq α]
    (W : List α) (score U : α → Int) (hsound : ∀ w, score w ≤ U w)
    (w₀ : α) (hw₀ : w₀ ∈ W) (cutoff : Int) (hcut : cutoff ≤ U w₀) :
    ∃ scoreAdv : α → Int,
      (∀ w, w ≠ w₀ → scoreAdv w = score w) ∧
      (∀ w, scoreAdv w ≤ U w) ∧
      scoreAdv w₀ = U w₀ ∧
      cutoff ≤ scoreAdv w₀ := by
  have _ := hw₀
  refine ⟨fun w => if w = w₀ then U w₀ else score w, ?_, ?_, ?_, ?_⟩
  · intro w hne; simp [hne]
  · intro w
    by_cases h : w = w₀
    · subst h; simp
    · simp [h, hsound w]
  · simp
  · simp [hcut]

/-- Sound-bound pruning necessity (strict cutoff): when `cutoff < U w₀`, an
    adversary can raise `score w₀` to `U w₀`, strictly exceeding `cutoff` while
    preserving soundness and all other candidate scores. -/
theorem pruning_necessity_strict {α : Type} [DecidableEq α]
    (W : List α) (score U : α → Int) (hsound : ∀ w, score w ≤ U w)
    (w₀ : α) (hw₀ : w₀ ∈ W) (cutoff : Int) (hcut : cutoff < U w₀) :
    ∃ scoreAdv : α → Int,
      (∀ w, w ≠ w₀ → scoreAdv w = score w) ∧
      (∀ w, scoreAdv w ≤ U w) ∧
      scoreAdv w₀ = U w₀ ∧
      cutoff < scoreAdv w₀ := by
  have _ := hw₀
  refine ⟨fun w => if w = w₀ then U w₀ else score w, ?_, ?_, ?_, ?_⟩
  · intro w hne; simp [hne]
  · intro w
    by_cases h : w = w₀
    · subst h; simp
    · simp [h, hsound w]
  · simp
  · simp [hcut]

end EldenRingOpt
