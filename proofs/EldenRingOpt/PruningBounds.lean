/-
  Formal soundness proofs for Tarnished's Arsenal's pruning bounds:
  - independent per-stat upper bounds (allowing non-monotonic curves),
  - integer ceiling scaling (`ceil_q32`) upper bounds,
  - top-K sum dominance and concave upper hull (UCH) greedy bounds
    (exact spend, at-most spend, interval spend, tightness on the hull),
  - range-level `p_min = 0` soundness and constructive counterexample for `p_min > 0`,
  - coupled-stat `corrBonus` nonnegative relaxation,
  - upgrade-chain dominance, weapon-grouped and loadout-grouped (`run ≥ K`) skips,
  - level-range bound transfer.

  Pure Lean 4 (`Init` only), zero `sorry`, zero custom axioms.
-/

import EldenRingOpt.Basic

namespace EldenRingOpt

/-! ## 1. Independent per-stat upper bounds -/

/-- For nonnegative coefficients and arbitrary (possibly non-monotonic) per-stat curves
    bounded above on `0..=caps i` by `curveMax i`, summing the per-stat maxima yields a
    sound upper bound on the separable objective. -/
theorem indep_upper_bound_sound
    (base : Int) (coeffs : StatIdx → Int) (caps : StatIdx → Nat)
    (curve : StatIdx → Nat → Int) (curveMax : StatIdx → Int) (vs : StatVec)
    (hNonneg : ∀ i : StatIdx, 0 ≤ coeffs i)
    (hCap : ∀ i : StatIdx, vs i ≤ caps i)
    (hMax : ∀ i : StatIdx, ∀ v : Nat, v ≤ caps i → curve i v ≤ curveMax i) :
    base + ((List.finRange 5).map (fun i => coeffs i * curve i (vs i))).sum ≤
      base + ((List.finRange 5).map (fun i => coeffs i * curveMax i)).sum := by
  have hsum :
      ((List.finRange 5).map (fun i => coeffs i * curve i (vs i))).sum ≤
      ((List.finRange 5).map (fun i => coeffs i * curveMax i)).sum :=
    listSumInt_le_of_forall_le (List.finRange 5)
      (fun i => coeffs i * curve i (vs i))
      (fun i => coeffs i * curveMax i)
      (fun i _ => Int.mul_le_mul_of_nonneg_left (hMax i (vs i) (hCap i)) (hNonneg i))
  omega

/-! ## 2. Top-K sums and `countP`-dominance -/

/-- Descending integer comparator used to sort marginals in `topKSum`. -/
private def descLe (a b : Int) : Bool := decide (b ≤ a)

private theorem descLe_trans (a b c : Int) :
    descLe a b = true → descLe b c = true → descLe a c = true := by
  simp only [descLe, decide_eq_true_eq]
  intro h1 h2
  exact Int.le_trans h2 h1

private theorem descLe_total (a b : Int) :
    (descLe a b || descLe b a) = true := by
  simp only [descLe, Bool.or_eq_true, decide_eq_true_eq]
  omega

/-- Sum of the `p` largest elements of `all` (sorted descending). -/
def topKSum (all : List Int) (p : Nat) : Int :=
  ((all.mergeSort (fun a b => decide (b ≤ a))).take p).sum

/-- Sum of the nonnegative elements among the `p` largest elements of `all`. -/
def topKPosSum (all : List Int) (p : Nat) : Int :=
  (((all.mergeSort (fun a b => decide (b ≤ a))).take p).map (fun x => max 0 x)).sum

/-- Sum of the mandatory top `pMin` elements plus any nonnegative elements in `[pMin, pMax)`. -/
def topKIntervalSum (all : List Int) (pMin pMax : Nat) : Int :=
  let ys := all.mergeSort (fun a b => decide (b ≤ a))
  (ys.take pMin).sum + (((ys.drop pMin).take (pMax - pMin)).map (fun x => max 0 x)).sum

private theorem mergeSort_desc_perm (xs : List Int) :
    (xs.mergeSort (fun a b => decide (b ≤ a))).Perm xs :=
  List.mergeSort_perm xs (fun a b => decide (b ≤ a))

private theorem mergeSort_desc_pairwise (xs : List Int) :
    (xs.mergeSort (fun a b => decide (b ≤ a))).Pairwise (fun a b => b ≤ a) := by
  have hp := List.pairwise_mergeSort descLe_trans descLe_total xs
  exact hp.imp (by simp [descLe])

private theorem perm_sum_eq_int {xs ys : List Int} (h : xs.Perm ys) :
    xs.sum = ys.sum := by
  induction h with
  | nil => rfl
  | cons _ _ ih => simp [ih]
  | swap _ _ _ => simp only [List.sum_cons]; omega
  | trans _ _ ih1 ih2 => exact ih1.trans ih2

private theorem countP_eq_of_perm {α : Type} {xs ys : List α} (p : α → Bool)
    (h : xs.Perm ys) : xs.countP p = ys.countP p :=
  h.countP_eq p

private theorem pairwise_ge_getElem {xs : List Int}
    (hp : xs.Pairwise (fun a b => b ≤ a)) {i j : Nat}
    (hi : i < xs.length) (hj : j < xs.length) (hij : i ≤ j) :
    xs[j] ≤ xs[i] := by
  by_cases heq : i = j
  · subst heq; exact Int.le_refl _
  · have hlt : i < j := Nat.lt_of_le_of_ne hij heq
    exact List.pairwise_iff_getElem.mp hp i j hi hj hlt

private theorem countP_ge_of_prefix_ge {xs : List Int} (t : Int) (k : Nat)
    (hk : k < xs.length) (h : ∀ j : Nat, j ≤ k → ∀ hj : j < xs.length, t ≤ xs[j]) :
    k + 1 ≤ xs.countP (fun x => decide (t ≤ x)) := by
  induction xs generalizing k with
  | nil => cases hk
  | cons x xs ih =>
    simp only [List.countP_cons]
    have h0 : t ≤ x := by
      have := h 0 (Nat.zero_le k) (by simp)
      simpa using this
    have ht : decide (t ≤ x) = true := decide_eq_true h0
    simp only [ht, ↓reduceIte]
    cases k with
    | zero => omega
    | succ k' =>
      have hk' : k' < xs.length := by
        simp only [List.length_cons] at hk; omega
      have hsub : ∀ j : Nat, j ≤ k' → ∀ hj : j < xs.length, t ≤ xs[j] := by
        intro j hjk' hj
        have := h (j + 1) (by omega) (by simp; omega)
        simpa using this
      have := ih k' hk' hsub
      omega

private theorem countP_le_of_suffix_lt {xs : List Int} (t : Int) (k : Nat)
    (h : ∀ j : Nat, k ≤ j → ∀ hj : j < xs.length, xs[j] < t) :
    xs.countP (fun x => decide (t ≤ x)) ≤ k := by
  induction xs generalizing k with
  | nil => simp
  | cons x xs ih =>
    simp only [List.countP_cons]
    cases k with
    | zero =>
      have h0 : x < t := by
        have := h 0 (Nat.le_refl 0) (by simp)
        simpa using this
      have hf : decide (t ≤ x) = false := decide_eq_false (by omega)
      simp only [hf, Bool.false_eq_true, ↓reduceIte]
      have hsub : ∀ j : Nat, 0 ≤ j → ∀ hj : j < xs.length, xs[j] < t := by
        intro j _ hj
        have := h (j + 1) (Nat.zero_le _) (by simp; omega)
        simpa using this
      have := ih 0 hsub
      omega
    | succ k' =>
      have hsub : ∀ j : Nat, k' ≤ j → ∀ hj : j < xs.length, xs[j] < t := by
        intro j hkj hj
        have := h (j + 1) (by omega) (by simp; omega)
        simpa using this
      have := ih k' hsub
      split <;> omega

private theorem list_sum_le_of_getElem_le {xs ys : List Int}
    (hlen : xs.length = ys.length)
    (hle : ∀ i : Nat, ∀ (hx : i < xs.length) (hy : i < ys.length), xs[i] ≤ ys[i]) :
    xs.sum ≤ ys.sum := by
  induction xs generalizing ys with
  | nil =>
    cases ys with
    | nil => simp
    | cons _ _ => simp at hlen
  | cons x xs ih =>
    cases ys with
    | nil => simp at hlen
    | cons y ys =>
      simp only [List.sum_cons]
      have hlen' : xs.length = ys.length := by simpa using hlen
      have h0 : x ≤ y := by
        have := hle 0 (by simp) (by simp)
        simpa using this
      have hrest : xs.sum ≤ ys.sum := ih hlen' (fun i hi hj => by
        have := hle (i + 1) (by simp; omega) (by simp; omega)
        simpa using this)
      omega

private theorem list_sum_le_max_zero_sum (xs : List Int) :
    xs.sum ≤ (xs.map (fun x => max 0 x)).sum := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    simp only [List.map_cons, List.sum_cons]
    omega

private theorem list_max_zero_sum_nonneg (xs : List Int) :
    0 ≤ (xs.map (fun x => max 0 x)).sum := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    simp only [List.map_cons, List.sum_cons]
    omega

private theorem list_take_max_zero_sum_mono (xs : List Int) {k p : Nat} (hkp : k ≤ p) :
    ((xs.take k).map (fun x => max 0 x)).sum ≤
      ((xs.take p).map (fun x => max 0 x)).sum := by
  induction xs generalizing k p with
  | nil => simp
  | cons x xs ih =>
    cases k with
    | zero =>
      simp only [List.take_zero, List.map_nil, List.sum_nil]
      exact list_max_zero_sum_nonneg ((x :: xs).take p)
    | succ k' =>
      cases p with
      | zero => omega
      | succ p' =>
        simp only [List.take_succ_cons, List.map_cons, List.sum_cons]
        have := ih (by omega : k' ≤ p')
        omega

private theorem countP_le_length {α : Type} (xs : List α) (p : α → Bool) :
    xs.countP p ≤ xs.length := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    simp only [List.countP_cons, List.length_cons]
    split <;> omega

private theorem list_exists_min_int (xs : List Int) (hne : xs ≠ []) :
    ∃ m : Int, ∀ x ∈ xs, m ≤ x := by
  induction xs with
  | nil => exact absurd rfl hne
  | cons x xs ih =>
    cases xs with
    | nil =>
      refine ⟨x, fun y hy => ?_⟩
      simp only [List.mem_cons, List.not_mem_nil, or_false] at hy
      rw [hy]; exact Int.le_refl x
    | cons z zs =>
      obtain ⟨m, hm⟩ := ih (by simp)
      refine ⟨min x m, fun y hy => ?_⟩
      cases List.mem_cons.mp hy with
      | inl hyx => rw [hyx]; omega
      | inr hyt => have := hm y hyt; omega

/-- `countP`-dominance implies `chosen.sum ≤ topKSum all p` whenever `chosen.length = p`. -/
theorem submultiset_sum_le_topKSum
    (chosen all : List Int) (p : Nat)
    (hlen : chosen.length = p)
    (hdom : ∀ t : Int, chosen.countP (fun x => decide (t ≤ x)) ≤
      all.countP (fun x => decide (t ≤ x))) :
    chosen.sum ≤ topKSum all p := by
  let xs := chosen.mergeSort (fun a b => decide (b ≤ a))
  let ys := all.mergeSort (fun a b => decide (b ≤ a))
  have hxs_perm : xs.Perm chosen := mergeSort_desc_perm chosen
  have hys_perm : ys.Perm all := mergeSort_desc_perm all
  have hxs_pw : xs.Pairwise (fun a b => b ≤ a) := mergeSort_desc_pairwise chosen
  have hys_pw : ys.Pairwise (fun a b => b ≤ a) := mergeSort_desc_pairwise all
  have hxs_len : xs.length = p := by rw [hxs_perm.length_eq, hlen]
  have hxs_sum : xs.sum = chosen.sum := perm_sum_eq_int hxs_perm
  have hdom' : ∀ t : Int, xs.countP (fun x => decide (t ≤ x)) ≤
      ys.countP (fun x => decide (t ≤ x)) := by
    intro t
    rw [countP_eq_of_perm _ hxs_perm, countP_eq_of_perm _ hys_perm]
    exact hdom t
  cases Nat.eq_zero_or_pos p with
  | inl hp0 =>
    subst hp0
    have hnil : xs = [] := List.eq_nil_of_length_eq_zero hxs_len
    simp [topKSum, ← hxs_sum, hnil]
  | inr hpos =>
    have hne : chosen ≠ [] := by
      intro h; simp [h] at hlen; omega
    obtain ⟨m, hm⟩ := list_exists_min_int chosen hne
    have hcount_all : chosen.countP (fun x => decide (m ≤ x)) = p := by
      rw [List.countP_eq_length.mpr (fun x hx => decide_eq_true (hm x hx)), hlen]
    have hp_le_ys : p ≤ ys.length := by
      have h1 : p ≤ all.countP (fun x => decide (m ≤ x)) := by
        rw [← hcount_all]; exact hdom m
      have h2 : all.countP (fun x => decide (m ≤ x)) ≤ all.length := countP_le_length all _
      rw [hys_perm.length_eq]
      omega
    have htake_len : xs.length = (ys.take p).length := by
      rw [hxs_len, List.length_take_of_le hp_le_ys]
    have hpw_le : ∀ i : Nat, ∀ (hi : i < xs.length) (hj : i < (ys.take p).length),
        xs[i] ≤ (ys.take p)[i] := by
      intro i hi hj
      have hiy : i < ys.length := by
        have := List.length_take_le p ys; omega
      have htake_eq : (ys.take p)[i] = ys[i] := List.getElem_take
      rw [htake_eq]
      by_cases hle : xs[i] ≤ ys[i]
      · exact hle
      · exfalso
        have hgt : ys[i] < xs[i] := by omega
        let t := xs[i]
        have hge_xs : i + 1 ≤ xs.countP (fun x => decide (t ≤ x)) :=
          countP_ge_of_prefix_ge t i hi (fun j hji hjx =>
            pairwise_ge_getElem hxs_pw hjx hi hji)
        have hle_ys : ys.countP (fun x => decide (t ≤ x)) ≤ i :=
          countP_le_of_suffix_lt t i (fun j hij hjy => by
            have := pairwise_ge_getElem hys_pw hiy hjy hij
            omega)
        have hdt := hdom' t
        omega
    change chosen.sum ≤ (ys.take p).sum
    rw [← hxs_sum]
    exact list_sum_le_of_getElem_le htake_len hpw_le

private theorem topKSum_le_topKPosSum (all : List Int) {k p : Nat} (hkp : k ≤ p) :
    topKSum all k ≤ topKPosSum all p := by
  let ys := all.mergeSort (fun a b => decide (b ≤ a))
  have h1 : (ys.take k).sum ≤ ((ys.take k).map (fun x => max 0 x)).sum :=
    list_sum_le_max_zero_sum (ys.take k)
  have h2 : ((ys.take k).map (fun x => max 0 x)).sum ≤
      ((ys.take p).map (fun x => max 0 x)).sum :=
    list_take_max_zero_sum_mono ys hkp
  exact Int.le_trans h1 h2

private theorem topKSum_le_topKIntervalSum (all : List Int) {pMin k pMax : Nat}
    (hlo : pMin ≤ k) (hhi : k ≤ pMax) :
    topKSum all k ≤ topKIntervalSum all pMin pMax := by
  let ys := all.mergeSort (fun a b => decide (b ≤ a))
  have hsplit : ys.take k = ys.take pMin ++ (ys.drop pMin).take (k - pMin) := by
    have hk : k = pMin + (k - pMin) := by omega
    rw [hk]
    simpa [Nat.add_sub_cancel_left] using (List.take_add (l := ys) (i := pMin) (j := k - pMin))
  have hsum_split : (ys.take k).sum =
      (ys.take pMin).sum + ((ys.drop pMin).take (k - pMin)).sum := by
    rw [hsplit, List.sum_append]
  have h1 : ((ys.drop pMin).take (k - pMin)).sum ≤
      (((ys.drop pMin).take (k - pMin)).map (fun x => max 0 x)).sum :=
    list_sum_le_max_zero_sum _
  have h2 : (((ys.drop pMin).take (k - pMin)).map (fun x => max 0 x)).sum ≤
      (((ys.drop pMin).take (pMax - pMin)).map (fun x => max 0 x)).sum :=
    list_take_max_zero_sum_mono (ys.drop pMin) (by omega)
  change (ys.take k).sum ≤
    (ys.take pMin).sum + (((ys.drop pMin).take (pMax - pMin)).map (fun x => max 0 x)).sum
  omega

/-! ## 3. Concave upper envelopes (UCH) and greedy bounds -/

/-- Concave upper envelope bounding an arbitrary (possibly non-monotonic) per-stat curve
    `delta i v` on `0..=caps i` via base value `h0 i` and non-increasing marginals `marg i`. -/
structure ConcaveUpperEnvelope (caps : StatIdx → Nat) (delta : StatIdx → Nat → Int) where
  h0 : StatIdx → Int
  marg : StatIdx → Nat → Int
  env : ∀ i : StatIdx, ∀ v : Nat, v ≤ caps i →
    delta i v ≤ h0 i + ((List.range v).map (marg i)).sum
  antitone : ∀ i : StatIdx, ∀ k₁ k₂ : Nat, k₁ ≤ k₂ → k₂ < caps i →
    marg i k₂ ≤ marg i k₁

/-- Concatenation of all available per-stat marginals across the five combat stats. -/
def allMarginals (caps : StatIdx → Nat) (marg : StatIdx → Nat → Int) : List Int :=
  (List.finRange 5).flatMap (fun i => (List.range (caps i)).map (marg i))

/-- Concatenation of the marginals consumed by stat vector `vs`. -/
def chosenMarginals (vs : StatVec) (marg : StatIdx → Nat → Int) : List Int :=
  (List.finRange 5).flatMap (fun i => (List.range (vs i)).map (marg i))

/-- Concatenation of the unconsumed marginals remaining between `vs` and `caps`. -/
def remMarginals (caps : StatIdx → Nat) (vs : StatVec) (marg : StatIdx → Nat → Int) : List Int :=
  (List.finRange 5).flatMap (fun i => ((List.range (caps i)).drop (vs i)).map (marg i))

private theorem countP_flatMap {α β : Type} (xs : List α) (f : α → List β) (p : β → Bool) :
    (xs.flatMap f).countP p = (xs.map (fun x => (f x).countP p)).sum := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    simp [List.flatMap_cons, List.countP_append, ih]

private theorem sum_flatMap_int {α : Type} (xs : List α) (f : α → List Int) :
    (xs.flatMap f).sum = (xs.map (fun x => (f x).sum)).sum := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    simp [List.flatMap_cons, List.sum_append, ih]

private theorem length_flatMap {α β : Type} (xs : List α) (f : α → List β) :
    (xs.flatMap f).length = (xs.map (fun x => (f x).length)).sum := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    simp [List.flatMap_cons, List.length_append, ih]

private theorem range_split_drop {a b : Nat} (hab : a ≤ b) :
    List.range b = List.range a ++ (List.range b).drop a := by
  have htake : (List.range b).take a = List.range a := by
    rw [List.take_range, Nat.min_eq_left hab]
  rw [← htake]
  exact (List.take_append_drop a (List.range b)).symm

private theorem chosenMarginals_length (vs : StatVec) (marg : StatIdx → Nat → Int) :
    (chosenMarginals vs marg).length = ((List.finRange 5).map vs).sum := by
  simp [chosenMarginals]

private theorem chosenMarginals_sum (vs : StatVec) (marg : StatIdx → Nat → Int) :
    (chosenMarginals vs marg).sum =
      ((List.finRange 5).map (fun i => ((List.range (vs i)).map (marg i)).sum)).sum := by
  simp [chosenMarginals, sum_flatMap_int]

private theorem chosenMarginals_countP_le_allMarginals
    (caps : StatIdx → Nat) (vs : StatVec) (marg : StatIdx → Nat → Int)
    (hcap : ∀ i : StatIdx, vs i ≤ caps i) (p : Int → Bool) :
    (chosenMarginals vs marg).countP p ≤ (allMarginals caps marg).countP p := by
  simp only [chosenMarginals, allMarginals, countP_flatMap]
  refine listSumNat_le_of_forall_le (List.finRange 5) _ _ (fun i _ => ?_)
  have hsplit := range_split_drop (hcap i)
  have heq : ((List.range (caps i)).map (marg i)).countP p =
      ((List.range (vs i)).map (marg i)).countP p +
      (((List.range (caps i)).drop (vs i)).map (marg i)).countP p := by
    calc ((List.range (caps i)).map (marg i)).countP p
        = ((List.range (vs i) ++ (List.range (caps i)).drop (vs i)).map (marg i)).countP p := by
          rw [← hsplit]
      _ = ((List.range (vs i)).map (marg i)).countP p +
          (((List.range (caps i)).drop (vs i)).map (marg i)).countP p := by
          rw [List.map_append, List.countP_append]
  omega

private theorem delta_sum_le_env_sum
    {caps : StatIdx → Nat} {delta : StatIdx → Nat → Int}
    (env : ConcaveUpperEnvelope caps delta)
    (vs : StatVec) (hcap : ∀ i : StatIdx, vs i ≤ caps i) :
    ((List.finRange 5).map (fun i => delta i (vs i))).sum ≤
      ((List.finRange 5).map env.h0).sum + (chosenMarginals vs env.marg).sum := by
  have h1 :
      ((List.finRange 5).map (fun i => delta i (vs i))).sum ≤
      ((List.finRange 5).map (fun i => env.h0 i + ((List.range (vs i)).map (env.marg i)).sum)).sum :=
    listSumInt_le_of_forall_le (List.finRange 5) _ _ (fun i _ => env.env i (vs i) (hcap i))
  rw [listSumInt_map_add (List.finRange 5) env.h0 (fun i => ((List.range (vs i)).map (env.marg i)).sum)] at h1
  rw [chosenMarginals_sum]
  exact h1

/-- Exact-spend UCH upper bound: for any allocation `vs` with `vs i ≤ caps i` and
    `∑ vs i = p` (even for non-monotonic `delta`), the objective is bounded above by
    `∑ env.h0 i + topKSum (allMarginals caps env.marg) p`. -/
theorem concave_hull_greedy_upper_bound
    {caps : StatIdx → Nat} {delta : StatIdx → Nat → Int}
    (env : ConcaveUpperEnvelope caps delta)
    (vs : StatVec) (p : Nat)
    (hcap : ∀ i : StatIdx, vs i ≤ caps i)
    (hspend : ((List.finRange 5).map vs).sum = p) :
    ((List.finRange 5).map (fun i => delta i (vs i))).sum ≤
      ((List.finRange 5).map env.h0).sum + topKSum (allMarginals caps env.marg) p := by
  have h1 := delta_sum_le_env_sum env vs hcap
  have h2 : (chosenMarginals vs env.marg).sum ≤ topKSum (allMarginals caps env.marg) p :=
    submultiset_sum_le_topKSum (chosenMarginals vs env.marg) (allMarginals caps env.marg) p
      (by rw [chosenMarginals_length, hspend])
      (fun t => chosenMarginals_countP_le_allMarginals caps vs env.marg hcap (fun x => decide (t ≤ x)))
  omega

/-- At-most-spend UCH upper bound: for any allocation `vs` with `∑ vs i ≤ p`,
    taking only nonnegative marginals among the top `p` yields a sound upper bound. -/
theorem concave_hull_greedy_le_budget_upper_bound
    {caps : StatIdx → Nat} {delta : StatIdx → Nat → Int}
    (env : ConcaveUpperEnvelope caps delta)
    (vs : StatVec) (p : Nat)
    (hcap : ∀ i : StatIdx, vs i ≤ caps i)
    (hspend : ((List.finRange 5).map vs).sum ≤ p) :
    ((List.finRange 5).map (fun i => delta i (vs i))).sum ≤
      ((List.finRange 5).map env.h0).sum + topKPosSum (allMarginals caps env.marg) p := by
  have h1 := concave_hull_greedy_upper_bound env vs ((List.finRange 5).map vs).sum hcap rfl
  have h2 := topKSum_le_topKPosSum (allMarginals caps env.marg) hspend
  omega

/-- Interval-spend UCH upper bound: for any allocation `vs` with `pMin ≤ ∑ vs i ≤ pMax`,
    taking the mandatory top `pMin` marginals plus any nonnegative marginals in `[pMin, pMax)`
    yields a sound upper bound. -/
theorem concave_hull_greedy_interval_upper_bound
    {caps : StatIdx → Nat} {delta : StatIdx → Nat → Int}
    (env : ConcaveUpperEnvelope caps delta)
    (vs : StatVec) (pMin pMax : Nat)
    (hcap : ∀ i : StatIdx, vs i ≤ caps i)
    (hlo : pMin ≤ ((List.finRange 5).map vs).sum)
    (hhi : ((List.finRange 5).map vs).sum ≤ pMax) :
    ((List.finRange 5).map (fun i => delta i (vs i))).sum ≤
      ((List.finRange 5).map env.h0).sum + topKIntervalSum (allMarginals caps env.marg) pMin pMax := by
  have h1 := concave_hull_greedy_upper_bound env vs ((List.finRange 5).map vs).sum hcap rfl
  have h2 := topKSum_le_topKIntervalSum (allMarginals caps env.marg) hlo hhi
  omega

/-! ## 4. Tightness of greedy UCH on the concave upper envelope -/

private theorem perm_append_flatMap {α β : Type} (xs : List α) (f g : α → List β) :
    ((xs.flatMap f) ++ (xs.flatMap g)).Perm (xs.flatMap (fun x => f x ++ g x)) := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    simp only [List.flatMap_cons, List.append_assoc]
    have hmid : (xs.flatMap f ++ (g x ++ xs.flatMap g)).Perm
        (g x ++ (xs.flatMap f ++ xs.flatMap g)) := by
      have h1 : (xs.flatMap f ++ (g x ++ xs.flatMap g)).Perm
          ((xs.flatMap f ++ g x) ++ xs.flatMap g) := by simp [List.append_assoc]
      have h2 : ((xs.flatMap f ++ g x) ++ xs.flatMap g).Perm
          ((g x ++ xs.flatMap f) ++ xs.flatMap g) :=
        List.Perm.append_right _ List.perm_append_comm
      have h3 : ((g x ++ xs.flatMap f) ++ xs.flatMap g).Perm
          (g x ++ (xs.flatMap f ++ xs.flatMap g)) := by simp [List.append_assoc]
      exact h1.trans (h2.trans h3)
    have htail := List.Perm.append_left (g x) ih
    exact List.Perm.append_left (f x) (hmid.trans htail)

private theorem perm_chosen_append_rem
    (caps : StatIdx → Nat) (vs : StatVec) (marg : StatIdx → Nat → Int)
    (hcap : ∀ i : StatIdx, vs i ≤ caps i) :
    (chosenMarginals vs marg ++ remMarginals caps vs marg).Perm (allMarginals caps marg) := by
  have hp := perm_append_flatMap (List.finRange 5)
    (fun i => (List.range (vs i)).map (marg i))
    (fun i => ((List.range (caps i)).drop (vs i)).map (marg i))
  have heq : (List.finRange 5).flatMap
      (fun i => (List.range (vs i)).map (marg i) ++ ((List.range (caps i)).drop (vs i)).map (marg i)) =
      allMarginals caps marg := by
    unfold allMarginals
    congr 1
    funext i
    rw [← List.map_append, ← range_split_drop (hcap i)]
  rw [heq] at hp
  exact hp

private theorem pairwise_desc_unique_of_perm {xs ys : List Int}
    (hp : xs.Perm ys)
    (hxs : xs.Pairwise (fun a b => b ≤ a))
    (hys : ys.Pairwise (fun a b => b ≤ a)) :
    xs = ys := by
  exact hp.eq_of_pairwise (fun _ _ _ _ h1 h2 => Int.le_antisymm h2 h1) hxs hys

private theorem pairwise_append_of_cross {xs ys : List Int}
    (hxs : xs.Pairwise (fun a b => b ≤ a))
    (hys : ys.Pairwise (fun a b => b ≤ a))
    (hcross : ∀ x ∈ xs, ∀ y ∈ ys, y ≤ x) :
    (xs ++ ys).Pairwise (fun a b => b ≤ a) := by
  rw [List.pairwise_append]
  exact ⟨hxs, hys, hcross⟩

private theorem flatMap_congr_mem {α β : Type} (xs : List α) (f g : α → List β)
    (h : ∀ x ∈ xs, f x = g x) : xs.flatMap f = xs.flatMap g := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    simp [List.flatMap_cons, h x (by simp), ih (fun y hy => h y (by simp [hy]))]

private theorem drop_range_cons {k n : Nat} (h : k < n) :
    (List.range n).drop k = k :: (List.range n).drop (k + 1) := by
  have hlt : k < (List.range n).length := by simpa using h
  have := List.drop_eq_getElem_cons hlt
  simpa using this

private theorem range_succ_eq_append (k : Nat) :
    List.range (k + 1) = List.range k ++ [k] := by
  exact List.range_succ

private theorem perm_update_chosen
    (vs : StatVec) (marg : StatIdx → Nat → Int) (iStar : StatIdx) :
    (chosenMarginals (updateStat vs iStar (vs iStar + 1)) marg).Perm
      (marg iStar (vs iStar) :: chosenMarginals vs marg) := by
  have haux : ∀ (idxs : List StatIdx), idxs.Nodup → iStar ∈ idxs →
      (idxs.flatMap (fun i => (List.range (updateStat vs iStar (vs iStar + 1) i)).map (marg i))).Perm
        (marg iStar (vs iStar) :: idxs.flatMap (fun i => (List.range (vs i)).map (marg i))) := by
    intro idxs hnd hmem
    induction idxs with
    | nil => cases hmem
    | cons i is ih =>
      simp only [List.nodup_cons] at hnd
      cases List.mem_cons.mp hmem with
      | inl heq =>
        subst heq
        simp only [List.flatMap_cons, updateStat_same, range_succ_eq_append,
          List.map_append, List.map_singleton]
        have htail : is.flatMap (fun j => (List.range (updateStat vs iStar (vs iStar + 1) j)).map (marg j)) =
            is.flatMap (fun j => (List.range (vs j)).map (marg j)) :=
          flatMap_congr_mem is _ _ (fun j hj => by
            have hne : j ≠ iStar := fun h => hnd.1 (h ▸ hj)
            simp [hne])
        rw [htail]
        have h1 : ((List.range (vs iStar)).map (marg iStar) ++ [marg iStar (vs iStar)]).Perm
            (marg iStar (vs iStar) :: (List.range (vs iStar)).map (marg iStar)) := by
          simp
        exact (List.Perm.append_right _ h1).trans (by simp)
      | inr htail_mem =>
        have hne : i ≠ iStar := fun h => hnd.1 (h ▸ htail_mem)
        simp only [List.flatMap_cons, updateStat_ne _ hne]
        have hih := ih hnd.2 htail_mem
        have h1 := List.Perm.append_left ((List.range (vs i)).map (marg i)) hih
        have h2 : ((List.range (vs i)).map (marg i) ++
            marg iStar (vs iStar) :: is.flatMap (fun j => (List.range (vs j)).map (marg j))).Perm
            (marg iStar (vs iStar) :: ((List.range (vs i)).map (marg i) ++
            is.flatMap (fun j => (List.range (vs j)).map (marg j)))) := by
          exact List.perm_middle
        exact h1.trans h2
  exact haux (List.finRange 5) (List.nodup_finRange 5) (List.mem_finRange iStar)

private theorem perm_update_rem
    (caps : StatIdx → Nat) (vs : StatVec) (marg : StatIdx → Nat → Int)
    (iStar : StatIdx) (hlt : vs iStar < caps iStar) :
    (remMarginals caps vs marg).Perm
      (marg iStar (vs iStar) :: remMarginals caps (updateStat vs iStar (vs iStar + 1)) marg) := by
  have haux : ∀ (idxs : List StatIdx), idxs.Nodup → iStar ∈ idxs →
      (idxs.flatMap (fun i => ((List.range (caps i)).drop (vs i)).map (marg i))).Perm
        (marg iStar (vs iStar) ::
          idxs.flatMap (fun i => ((List.range (caps i)).drop (updateStat vs iStar (vs iStar + 1) i)).map (marg i))) := by
    intro idxs hnd hmem
    induction idxs with
    | nil => cases hmem
    | cons i is ih =>
      simp only [List.nodup_cons] at hnd
      cases List.mem_cons.mp hmem with
      | inl heq =>
        subst heq
        simp only [List.flatMap_cons, updateStat_same, drop_range_cons hlt, List.map_cons]
        have htail : is.flatMap (fun j => ((List.range (caps j)).drop (updateStat vs iStar (vs iStar + 1) j)).map (marg j)) =
            is.flatMap (fun j => ((List.range (caps j)).drop (vs j)).map (marg j)) :=
          flatMap_congr_mem is _ _ (fun j hj => by
            have hne : j ≠ iStar := fun h => hnd.1 (h ▸ hj)
            simp [hne])
        rw [htail]
        exact List.Perm.refl _
      | inr htail_mem =>
        have hne : i ≠ iStar := fun h => hnd.1 (h ▸ htail_mem)
        simp only [List.flatMap_cons, updateStat_ne _ hne]
        have hih := ih hnd.2 htail_mem
        have h1 := List.Perm.append_left (((List.range (caps i)).drop (vs i)).map (marg i)) hih
        exact h1.trans List.perm_middle
  exact haux (List.finRange 5) (List.nodup_finRange 5) (List.mem_finRange iStar)

private theorem exists_best_open_stat
    {caps : StatIdx → Nat} {delta : StatIdx → Nat → Int}
    (env : ConcaveUpperEnvelope caps delta)
    (vs : StatVec) (hcap : ∀ i : StatIdx, vs i ≤ caps i)
    (hrem : ((List.finRange 5).map vs).sum < ((List.finRange 5).map caps).sum) :
    ∃ iStar : StatIdx, vs iStar < caps iStar ∧
      ∀ y ∈ remMarginals caps vs env.marg, y ≤ env.marg iStar (vs iStar) := by
  have hex_open : ∃ i : StatIdx, vs i < caps i := by
    by_cases h : ∃ i : StatIdx, vs i < caps i
    · exact h
    · exfalso
      have hall : ∀ i : StatIdx, vs i = caps i := by
        intro i
        have hc := hcap i
        have hn : ¬ vs i < caps i := fun hlt => h ⟨i, hlt⟩
        omega
      have heq : (List.finRange 5).map vs = (List.finRange 5).map caps :=
        List.map_congr_left (fun i _ => hall i)
      rw [heq] at hrem
      omega
  have hmax_over : ∀ (idxs : List StatIdx), (∃ i ∈ idxs, vs i < caps i) →
      ∃ iStar ∈ idxs, vs iStar < caps iStar ∧
        ∀ j ∈ idxs, vs j < caps j → env.marg j (vs j) ≤ env.marg iStar (vs iStar) := by
    intro idxs hex
    induction idxs with
    | nil =>
      obtain ⟨i, hi, _⟩ := hex
      cases hi
    | cons i is ih =>
      by_cases hi_open : vs i < caps i
      · by_cases his_open : ∃ j ∈ is, vs j < caps j
        · obtain ⟨i2, hi2_mem, hi2_open, hi2_max⟩ := ih his_open
          by_cases hle : env.marg i2 (vs i2) ≤ env.marg i (vs i)
          · refine ⟨i, by simp, hi_open, fun j hj hj_open => ?_⟩
            cases List.mem_cons.mp hj with
            | inl hji => subst hji; exact Int.le_refl _
            | inr hjis => exact Int.le_trans (hi2_max j hjis hj_open) hle
          · refine ⟨i2, by simp [hi2_mem], hi2_open, fun j hj hj_open => ?_⟩
            cases List.mem_cons.mp hj with
            | inl hji => subst hji; omega
            | inr hjis => exact hi2_max j hjis hj_open
        · refine ⟨i, by simp, hi_open, fun j hj hj_open => ?_⟩
          cases List.mem_cons.mp hj with
          | inl hji => subst hji; exact Int.le_refl _
          | inr hjis => exact absurd ⟨j, hjis, hj_open⟩ his_open
      · have his_open : ∃ j ∈ is, vs j < caps j := by
          obtain ⟨j, hj, hjo⟩ := hex
          cases List.mem_cons.mp hj with
          | inl hji => subst hji; exact absurd hjo hi_open
          | inr hjis => exact ⟨j, hjis, hjo⟩
        obtain ⟨i2, hi2_mem, hi2_open, hi2_max⟩ := ih his_open
        refine ⟨i2, by simp [hi2_mem], hi2_open, fun j hj hj_open => ?_⟩
        cases List.mem_cons.mp hj with
        | inl hji => subst hji; exact absurd hj_open hi_open
        | inr hjis => exact hi2_max j hjis hj_open
  obtain ⟨i0, hi0⟩ := hex_open
  obtain ⟨iStar, _, hiStar_open, hiStar_max⟩ :=
    hmax_over (List.finRange 5) ⟨i0, List.mem_finRange i0, hi0⟩
  refine ⟨iStar, hiStar_open, fun y hy => ?_⟩
  simp only [remMarginals, List.mem_flatMap, List.mem_map] at hy
  obtain ⟨j, hj_mem, k, hk_drop, rfl⟩ := hy
  have hk_range : k ∈ List.range (caps j) := List.mem_of_mem_drop hk_drop
  have hk_lt : k < caps j := List.mem_range.mp hk_range
  have hvs_le_k : vs j ≤ k := by
    obtain ⟨idx, hidx_lt, hidx_eq⟩ := List.mem_iff_getElem.mp hk_drop
    rw [List.getElem_drop, List.getElem_range] at hidx_eq
    omega
  have hj_open : vs j < caps j := by omega
  have hanti : env.marg j k ≤ env.marg j (vs j) := env.antitone j (vs j) k hvs_le_k hk_lt
  exact Int.le_trans hanti (hiStar_max j hj_mem hj_open)

private theorem exists_greedy_split
    {caps : StatIdx → Nat} {delta : StatIdx → Nat → Int}
    (env : ConcaveUpperEnvelope caps delta)
    (p : Nat) (hp : p ≤ ((List.finRange 5).map caps).sum) :
    ∃ vStar : StatVec,
      (∀ i : StatIdx, vStar i ≤ caps i) ∧
      ((List.finRange 5).map vStar).sum = p ∧
      (∀ x ∈ chosenMarginals vStar env.marg,
        ∀ y ∈ remMarginals caps vStar env.marg, y ≤ x) := by
  induction p with
  | zero =>
    refine ⟨fun _ => 0, fun _ => Nat.zero_le _, by simp [List.finRange], ?_⟩
    intro x hx
    simp [chosenMarginals, List.finRange] at hx
  | succ p' ih =>
    obtain ⟨v, hcap, hspend, hsplit⟩ := ih (by omega)
    have hrem : ((List.finRange 5).map v).sum < ((List.finRange 5).map caps).sum := by omega
    obtain ⟨iStar, hiStar_open, hiStar_max⟩ := exists_best_open_stat env v hcap hrem
    let v' := updateStat v iStar (v iStar + 1)
    have hcap' : ∀ i : StatIdx, v' i ≤ caps i := by
      intro i
      by_cases h : i = iStar
      · subst h; dsimp [v']; simp; omega
      · dsimp [v']; simp [h, hcap i]
    have hspend' : ((List.finRange 5).map v').sum = p' + 1 := by
      have hlen_p := perm_update_chosen v env.marg iStar
      have hl := hlen_p.length_eq
      rw [chosenMarginals_length, List.length_cons, chosenMarginals_length, hspend] at hl
      exact hl
    have hsplit' : ∀ x ∈ chosenMarginals v' env.marg,
        ∀ y ∈ remMarginals caps v' env.marg, y ≤ x := by
      intro x hx y hy
      have hx_mem : x ∈ env.marg iStar (v iStar) :: chosenMarginals v env.marg :=
        (perm_update_chosen v env.marg iStar).mem_iff.mp hx
      have hy_mem : y ∈ remMarginals caps v env.marg :=
        (perm_update_rem caps v env.marg iStar hiStar_open).mem_iff.mpr (List.mem_cons_of_mem _ hy)
      cases List.mem_cons.mp hx_mem with
      | inl hxeq =>
        subst hxeq
        exact hiStar_max y hy_mem
      | inr hxold =>
        exact hsplit x hxold y hy_mem
    exact ⟨v', hcap', hspend', hsplit'⟩

/-- Tightness theorem: for any `p ≤ ∑ caps i`, there exists a feasible allocation `vStar`
    with `vStar i ≤ caps i` and `∑ vStar i = p` attaining exact equality on the concave
    upper envelope. -/
theorem concave_hull_greedy_exact_on_hull
    {caps : StatIdx → Nat} {delta : StatIdx → Nat → Int}
    (env : ConcaveUpperEnvelope caps delta)
    (p : Nat) (hp : p ≤ ((List.finRange 5).map caps).sum) :
    ∃ vStar : StatVec,
      (∀ i : StatIdx, vStar i ≤ caps i) ∧
      ((List.finRange 5).map vStar).sum = p ∧
      ((List.finRange 5).map (fun i => env.h0 i + ((List.range (vStar i)).map (env.marg i)).sum)).sum =
        ((List.finRange 5).map env.h0).sum + topKSum (allMarginals caps env.marg) p := by
  obtain ⟨vStar, hcap, hspend, hsplit⟩ := exists_greedy_split env p hp
  let xs := (chosenMarginals vStar env.marg).mergeSort (fun a b => decide (b ≤ a))
  let rs := (remMarginals caps vStar env.marg).mergeSort (fun a b => decide (b ≤ a))
  let ys := (allMarginals caps env.marg).mergeSort (fun a b => decide (b ≤ a))
  have hxs_perm : xs.Perm (chosenMarginals vStar env.marg) := mergeSort_desc_perm _
  have hrs_perm : rs.Perm (remMarginals caps vStar env.marg) := mergeSort_desc_perm _
  have hys_perm : ys.Perm (allMarginals caps env.marg) := mergeSort_desc_perm _
  have hxs_pw : xs.Pairwise (fun a b => b ≤ a) := mergeSort_desc_pairwise _
  have hrs_pw : rs.Pairwise (fun a b => b ≤ a) := mergeSort_desc_pairwise _
  have hys_pw : ys.Pairwise (fun a b => b ≤ a) := mergeSort_desc_pairwise _
  have hcross : ∀ x ∈ xs, ∀ y ∈ rs, y ≤ x := fun x hx y hy =>
    hsplit x (hxs_perm.mem_iff.mp hx) y (hrs_perm.mem_iff.mp hy)
  have hcomb_pw : (xs ++ rs).Pairwise (fun a b => b ≤ a) :=
    pairwise_append_of_cross hxs_pw hrs_pw hcross
  have hcomb_perm : (xs ++ rs).Perm ys :=
    ((hxs_perm.append hrs_perm).trans (perm_chosen_append_rem caps vStar env.marg hcap)).trans hys_perm.symm
  have hys_eq : ys = xs ++ rs := (pairwise_desc_unique_of_perm hcomb_perm hcomb_pw hys_pw).symm
  have hxs_len : xs.length = p := by rw [hxs_perm.length_eq, chosenMarginals_length, hspend]
  have htop_eq : topKSum (allMarginals caps env.marg) p = (chosenMarginals vStar env.marg).sum := by
    change (ys.take p).sum = _
    rw [hys_eq, ← hxs_len, List.take_left, perm_sum_eq_int hxs_perm]
  refine ⟨vStar, hcap, hspend, ?_⟩
  rw [listSumInt_map_add (List.finRange 5) env.h0 (fun i => ((List.range (vStar i)).map (env.marg i)).sum),
    htop_eq, chosenMarginals_sum]

/-! ## 5. Integer ceiling scaling (`ceil_q32`) upper bounds -/

/-- Single-stat integer ceiling scaling soundness: if `S > 0`, `den > 0`, `w ≥ 0`,
    and integer ceiling `c` satisfies `S * num ≤ c * den`, then `S * (w * num) ≤ (w * c) * den`. -/
theorem ceil_scale_curve_upper_bound
    (S w num den c : Int)
    (_hS : 0 < S) (_hden : 0 < den) (hw : 0 ≤ w)
    (hceil : S * num ≤ c * den) :
    S * (w * num) ≤ (w * c) * den := by
  have h1 : w * (S * num) ≤ w * (c * den) := Int.mul_le_mul_of_nonneg_left hceil hw
  have hL : S * (w * num) = w * (S * num) := by
    rw [← Int.mul_assoc, Int.mul_comm S w, Int.mul_assoc]
  have hR : (w * c) * den = w * (c * den) := Int.mul_assoc w c den
  rw [hL, hR]
  exact h1

/-- Summing ceiling-scaled curves across the five combat stats with a `ConcaveUpperEnvelope`
    on the weighted scaled integer curves soundly upper-bounds `S` times the exact weighted sum
    (divided by `den > 0`, cleared of denominators). -/
theorem ceil_scale_concave_upper_bound
    (S den : Int) (w : StatIdx → Int) (caps : StatIdx → Nat)
    (num : StatIdx → Nat → Int) (scaled : StatIdx → Nat → Int)
    (env : ConcaveUpperEnvelope caps (fun i v => w i * scaled i v)) (vs : StatVec) (p : Nat)
    (hS : 0 < S) (hden : 0 < den)
    (hw : ∀ i : StatIdx, 0 ≤ w i)
    (hceil : ∀ i : StatIdx, ∀ v : Nat, v ≤ caps i → S * num i v ≤ scaled i v * den)
    (hcap : ∀ i : StatIdx, vs i ≤ caps i)
    (hspend : ((List.finRange 5).map vs).sum = p) :
    S * ((List.finRange 5).map (fun i => w i * num i (vs i))).sum ≤
      den * (((List.finRange 5).map env.h0).sum + topKSum (allMarginals caps env.marg) p) := by
  have hsum_scaled :
      S * ((List.finRange 5).map (fun i => w i * num i (vs i))).sum ≤
      ((List.finRange 5).map (fun i => (w i * scaled i (vs i)) * den)).sum := by
    have hL : S * ((List.finRange 5).map (fun i => w i * num i (vs i))).sum =
        ((List.finRange 5).map (fun i => S * (w i * num i (vs i)))).sum := by
      simp [List.finRange, List.sum_cons, List.sum_nil]
      rw [Int.mul_add, Int.mul_add, Int.mul_add, Int.mul_add]
    rw [hL]
    exact listSumInt_le_of_forall_le (List.finRange 5) _ _ (fun i _ =>
      ceil_scale_curve_upper_bound S (w i) (num i (vs i)) den (scaled i (vs i))
        hS hden (hw i) (hceil i (vs i) (hcap i)))
  have hfactor :
      ((List.finRange 5).map (fun i => (w i * scaled i (vs i)) * den)).sum =
      den * ((List.finRange 5).map (fun i => w i * scaled i (vs i))).sum := by
    simp [List.finRange, List.sum_cons, List.sum_nil]
    rw [Int.mul_add, Int.mul_add, Int.mul_add, Int.mul_add]
    simp [Int.mul_comm]
  rw [hfactor] at hsum_scaled
  have huch := concave_hull_greedy_upper_bound env vs p hcap hspend
  have hden_uch := Int.mul_le_mul_of_nonneg_left huch (Int.le_of_lt hden)
  exact Int.le_trans hsum_scaled hden_uch

/-! ## 6. Range-level `p_min = 0` invariant and counterexample -/

/-- For any level range `rLow ≤ rHigh` and any spend `pLow ≤ pMaxHigh` (with `vs` within `caps`),
    the `[0, pMaxHigh]` UCH bound soundly upper-bounds the exact spend `pLow`. -/
theorem interval_budget_pmin_zero_sound_for_ranges
    {caps : StatIdx → Nat} {delta : StatIdx → Nat → Int}
    (env : ConcaveUpperEnvelope caps delta)
    (rLow rHigh pLow pMaxHigh : Nat) (vs : StatVec)
    (_hRange : rLow ≤ rHigh)
    (hCap : ∀ i : StatIdx, vs i ≤ caps i)
    (hSpend : ((List.finRange 5).map vs).sum = pLow)
    (hLeMax : pLow ≤ pMaxHigh) :
    ((List.finRange 5).map (fun i => delta i (vs i))).sum ≤
      ((List.finRange 5).map env.h0).sum + topKIntervalSum (allMarginals caps env.marg) 0 pMaxHigh := by
  exact concave_hull_greedy_interval_upper_bound env vs 0 pMaxHigh hCap
    (Nat.zero_le _) (by omega)

/-- Constructive counterexample showing that using `pMinHigh > 0` on a non-monotonic curve
    can strictly underestimate a lower-level allocation with spend `pLow = 0`.
    This formally justifies the `RangeRouteBounds::Record` `p_min = 0` invariant. -/
theorem interval_budget_nonzero_pmin_unsound_witness :
    ∃ (caps : StatIdx → Nat) (delta : StatIdx → Nat → Int)
      (env : ConcaveUpperEnvelope caps delta)
      (vs : StatVec) (pLow pMinHigh pMaxHigh : Nat),
      0 < pMinHigh ∧
      pLow < pMinHigh ∧
      pMinHigh ≤ pMaxHigh ∧
      (∀ i : StatIdx, vs i ≤ caps i) ∧
      ((List.finRange 5).map vs).sum = pLow ∧
      ((List.finRange 5).map env.h0).sum +
        topKIntervalSum (allMarginals caps env.marg) pMinHigh pMaxHigh <
      ((List.finRange 5).map (fun i => delta i (vs i))).sum := by
  let caps : StatIdx → Nat := fun _ => 1
  let delta : StatIdx → Nat → Int := fun _ v => if v = 0 then 10 else 0
  let env : ConcaveUpperEnvelope caps delta := {
    h0 := fun _ => 10
    marg := fun _ _ => -10
    env := fun _ v hv => by
      cases v with
      | zero => simp [delta]
      | succ v' =>
        have : v' = 0 := by dsimp [caps] at hv; omega
        subst this
        simp [delta]
    antitone := fun _ _ _ _ _ => Int.le_refl (-10)
  }
  refine ⟨caps, delta, env, fun _ => 0, 0, 1, 1, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · decide
  · decide
  · decide
  · intro _; exact Nat.zero_le 1
  · simp [List.finRange]
  · have hsort : (allMarginals caps env.marg).mergeSort (fun a b => decide (b ≤ a)) =
        [-10, -10, -10, -10, -10] := by
      have hall : allMarginals caps env.marg = [-10, -10, -10, -10, -10] := by
        simp [allMarginals, caps, env, List.finRange]
      rw [hall]
      exact pairwise_desc_unique_of_perm (mergeSort_desc_perm _) (mergeSort_desc_pairwise _)
        (by decide)
    simp only [caps, delta, env, topKIntervalSum, hsort, List.finRange,
      List.sum_cons, List.sum_nil, List.take_succ_cons, List.take_zero,
      List.drop_succ_cons, List.drop_zero, ↓reduceIte]
    decide

/-! ## 7. Coupled-stat `corrBonus` nonnegative relaxation -/

/-- Relaxing a coupled `corrBonus` term to the sum of its nonnegative parts is always a
    sound upper bound. -/
theorem corrBonus_nonneg_upper_bound (xs : List Int) :
    corrBonus xs ≤ (xs.map (fun x => max 0 x)).sum := by
  unfold corrBonus
  by_cases hneg : xs.foldl min 0 < 0
  · simp only [hneg, ↓reduceIte]
    have hnonneg : 0 ≤ (xs.map (fun z => max 0 z)).sum :=
      list_max_zero_sum_nonneg xs
    omega
  · simp only [hneg, ↓reduceIte]
    exact list_sum_le_max_zero_sum xs

/-! ## 8. Upgrade-chain dominance and grouped top-K pruning -/

/-- Monotone upgrade-level keys preserve dominance across any `lvl₁ ≤ lvl₂`. -/
theorem upgrade_chain_dominates {N : Nat}
    (key : Nat → LexKey N)
    (hMono : ∀ u : Nat, LexLe (key u) (key (u + 1)))
    {lvl₁ lvl₂ : Nat} (hle : lvl₁ ≤ lvl₂) :
    LexLe (key lvl₁) (key lvl₂) := by
  induction hle with
  | refl => exact lexLe_refl (key lvl₁)
  | @step m _ ih => exact lexLe_trans ih (hMono m)

/-- Weapon-grouped skip: if a weapon's maximum upgrade level `uMax` is strictly beaten by
    `thresh`, then every upgrade level `u ≤ uMax` is strictly beaten by `thresh`. -/
theorem weapon_grouped_upgrade_skip {N : Nat}
    (key : Nat → LexKey N)
    (hMono : ∀ u : Nat, LexLe (key u) (key (u + 1)))
    (uMax : Nat) (thresh : LexKey N)
    (hSkip : LexLt (key uMax) thresh) :
    ∀ u : Nat, u ≤ uMax → LexLt (key u) thresh := by
  intro u hu
  have hdom : LexLe (key u) (key uMax) := upgrade_chain_dominates key hMono hu
  cases hdom with
  | inl heq => rw [heq]; exact hSkip
  | inr hlt => exact lexLt_trans hlt hSkip

/-- Loadout-grouped (`run ≥ K`) skip: if a run of at least `K` entries in the frontier all
    strictly beat `groupMax`, then every candidate `c` bounded by `groupMax` is strictly beaten
    by at least `K` entries and cannot enter the top-`K`. -/
theorem loadout_grouped_run_ge_k_skip {N : Nat}
    (groupMax : LexKey N) (candidates run : List (LexKey N)) (K : Nat)
    (hLen : K ≤ run.length)
    (hRun : ∀ t ∈ run, LexLt groupMax t)
    (hBound : ∀ c ∈ candidates, LexLe c groupMax) :
    ∀ c ∈ candidates, K ≤ run.countP (fun t => decide (LexLt c t)) := by
  intro c hc
  have hbeat : ∀ t ∈ run, LexLt c t := by
    intro t ht
    have h1 := hBound c hc
    have h2 := hRun t ht
    cases h1 with
    | inl heq => rw [heq]; exact h2
    | inr hlt => exact lexLt_trans hlt h2
  have hcount : run.countP (fun t => decide (LexLt c t)) = run.length :=
    List.countP_eq_length.mpr (fun t ht => decide_eq_true (hbeat t ht))
  rw [hcount]
  exact hLen

/-! ## 9. Level-range bound transfer -/

/-- For `rLow ≤ rHigh`, the feasible stat box `[0, min (caps i) rLow]` is a subset of
    `[0, min (caps i) rHigh]`, so any upper bound valid on `rHigh` transfers soundly to `rLow`. -/
theorem level_range_bound_transfer
    (caps : StatIdx → Nat) (f : StatVec → Int) (ub : Int)
    (rLow rHigh : Nat) (hRange : rLow ≤ rHigh)
    (hValid : ∀ vs : StatVec, (∀ i : StatIdx, vs i ≤ min (caps i) rHigh) → f vs ≤ ub) :
    ∀ vs : StatVec, (∀ i : StatIdx, vs i ≤ min (caps i) rLow) → f vs ≤ ub := by
  intro vs hvs
  exact hValid vs (fun i => by have := hvs i; omega)

/-! ## 10. Andrew's monotone-chain upper concave hull & segment greedy capping -/

/-- Integer lattice point `(x, y)` used by Andrew's upper concave hull builder. -/
@[ext]
structure HullPt where
  x : Nat
  y : Int
deriving DecidableEq

/-- Exact cross-product upper-hull pop test matching `exact_bounds.rs::push_upper_hull_segments`:
    returns `true` iff `b` lies on or below the chord from `a` to `c`, i.e.,
    `(b.x - a.x) * (c.y - a.y) ≥ (c.x - a.x) * (b.y - a.y)`. -/
def isNonStrictLeftTurn (a b c : HullPt) : Bool :=
  decide ((((b.x : Int) - a.x) * (c.y - a.y)) ≥ (((c.x : Int) - a.x) * (b.y - a.y)))

/-- Point `p` lies on or below the chord joining `a` and `b` (exact cross-product form). -/
private def belowChord (a b p : HullPt) : Prop :=
  ((b.x : Int) - a.x) * p.y ≤
    ((b.x : Int) - a.x) * a.y + ((p.x : Int) - a.x) * (b.y - a.y)

/-- Pop vertices from the top of the reverse-ordered hull stack while the last two
    vertices and `c` satisfy `isNonStrictLeftTurn`. -/
def popHull (c : HullPt) : List HullPt → List HullPt
  | b :: a :: rest =>
    if isNonStrictLeftTurn a b c then
      popHull c (a :: rest)
    else
      b :: a :: rest
  | stack => stack

/-- Push a single point `c` onto the reverse-ordered upper concave hull stack. -/
def pushHullPoint (stack : List HullPt) (c : HullPt) : List HullPt :=
  c :: popHull c stack

/-- Reverse-ordered Andrew upper concave hull over `v = 0, ..., n` for `y : Nat → Int`. -/
def andrewHullRev (y : Nat → Int) : Nat → List HullPt
  | 0 => [⟨0, y 0⟩]
  | n + 1 => pushHullPoint (andrewHullRev y n) ⟨n + 1, y (n + 1)⟩

/-- Upper concave hull vertices in left-to-right order (increasing `x` from `0` to `cap`). -/
def andrewHull (y : Nat → Int) (cap : Nat) : List HullPt :=
  (andrewHullRev y cap).reverse

private theorem belowChord_trans_left {a b c p : HullPt}
    (hab : a.x < b.x) (hbc : b.x < c.x)
    (hpop : ((c.x : Int) - a.x) * (b.y - a.y) ≤ ((b.x : Int) - a.x) * (c.y - a.y))
    (hp : belowChord a b p) (hap : a.x ≤ p.x) :
    belowChord a c p := by
  unfold belowChord at hp ⊢
  let dab : Int := (b.x : Int) - a.x
  let dac : Int := (c.x : Int) - a.x
  let dap : Int := (p.x : Int) - a.x
  have hdab : 0 < dab := by dsimp [dab]; omega
  have hdac : 0 < dac := by dsimp [dac]; omega
  have hdap : 0 ≤ dap := by dsimp [dap]; omega
  have hp' : dab * (p.y - a.y) ≤ dap * (b.y - a.y) := by
    dsimp [dab, dap]; rw [Int.mul_sub]; omega
  have h1 : dac * (dab * (p.y - a.y)) ≤ dac * (dap * (b.y - a.y)) :=
    Int.mul_le_mul_of_nonneg_left hp' (Int.le_of_lt hdac)
  have h2 : dap * (dac * (b.y - a.y)) ≤ dap * (dab * (c.y - a.y)) :=
    Int.mul_le_mul_of_nonneg_left hpop hdap
  have hL : dac * (dab * (p.y - a.y)) = dab * (dac * (p.y - a.y)) := by
    rw [← Int.mul_assoc, Int.mul_comm dac dab, Int.mul_assoc]
  have hM : dac * (dap * (b.y - a.y)) = dap * (dac * (b.y - a.y)) := by
    rw [← Int.mul_assoc, Int.mul_comm dac dap, Int.mul_assoc]
  have hR : dap * (dab * (c.y - a.y)) = dab * (dap * (c.y - a.y)) := by
    rw [← Int.mul_assoc, Int.mul_comm dap dab, Int.mul_assoc]
  have hcomb : dab * (dac * (p.y - a.y)) ≤ dab * (dap * (c.y - a.y)) := by
    rw [← hL]
    exact Int.le_trans h1 (by rw [hM, ← hR]; exact h2)
  have hres : dac * (p.y - a.y) ≤ dap * (c.y - a.y) :=
    Int.le_of_mul_le_mul_left hcomb hdab
  dsimp [dac, dap] at hres
  rw [Int.mul_sub] at hres
  omega

private theorem belowChord_trans_right {a b c p : HullPt}
    (hab : a.x < b.x) (hbc : b.x < c.x)
    (hpop : ((c.x : Int) - a.x) * (b.y - a.y) ≤ ((b.x : Int) - a.x) * (c.y - a.y))
    (hp : belowChord b c p) (hpc : p.x ≤ c.x) :
    belowChord a c p := by
  unfold belowChord at hp ⊢
  let dab : Int := (b.x : Int) - a.x
  let dbc : Int := (c.x : Int) - b.x
  let dac : Int := (c.x : Int) - a.x
  let dpc : Int := (c.x : Int) - p.x
  let dap : Int := (p.x : Int) - a.x
  have hdbc : 0 < dbc := by dsimp [dbc]; omega
  have hdac : 0 < dac := by dsimp [dac]; omega
  have hdpc : 0 ≤ dpc := by dsimp [dpc]; omega
  have hbp_eq : (p.x : Int) - b.x = dbc - dpc := by dsimp [dbc, dpc]; omega
  have hcb_eq : c.y - b.y = -(b.y - c.y) := by omega
  have hp' : dbc * (p.y - c.y) ≤ dpc * (b.y - c.y) := by
    have hrew : dbc * b.y + ((p.x : Int) - b.x) * (c.y - b.y) - dbc * c.y = dpc * (b.y - c.y) := by
      have h1 : dbc * b.y - dbc * c.y = dbc * (b.y - c.y) := (Int.mul_sub dbc b.y c.y).symm
      have h2 : ((p.x : Int) - b.x) * (c.y - b.y) = -((dbc - dpc) * (b.y - c.y)) := by
        rw [hbp_eq, hcb_eq, Int.mul_neg]
      have h3 : dbc * (b.y - c.y) + -((dbc - dpc) * (b.y - c.y)) =
          (dbc - (dbc - dpc)) * (b.y - c.y) := by
        rw [← Int.sub_eq_add_neg]
        exact (Int.sub_mul dbc (dbc - dpc) (b.y - c.y)).symm
      have h4 : dbc - (dbc - dpc) = dpc := by omega
      rw [show dbc * b.y + ((p.x : Int) - b.x) * (c.y - b.y) - dbc * c.y =
            (dbc * b.y - dbc * c.y) + ((p.x : Int) - b.x) * (c.y - b.y) by omega,
          h1, h2, h3, h4]
    rw [Int.mul_sub]
    dsimp [dbc] at hrew ⊢
    omega
  have hpop' : dac * (b.y - c.y) ≤ dbc * (a.y - c.y) := by
    have hL : dac * (b.y - c.y) = dac * (b.y - a.y) + dac * (a.y - c.y) := by
      rw [← Int.mul_add]
      congr 1; omega
    have hR : dab * (c.y - a.y) = -(dab * (a.y - c.y)) := by
      have : c.y - a.y = -(a.y - c.y) := by omega
      rw [this, Int.mul_neg]
    have hdiff : dac * (a.y - c.y) - dab * (a.y - c.y) = dbc * (a.y - c.y) := by
      rw [← Int.sub_mul]
      congr 1; dsimp [dac, dab, dbc]; omega
    dsimp [dac, dab, dbc] at hL hR hdiff ⊢
    omega
  have h1 : dac * (dbc * (p.y - c.y)) ≤ dac * (dpc * (b.y - c.y)) :=
    Int.mul_le_mul_of_nonneg_left hp' (Int.le_of_lt hdac)
  have h2 : dpc * (dac * (b.y - c.y)) ≤ dpc * (dbc * (a.y - c.y)) :=
    Int.mul_le_mul_of_nonneg_left hpop' hdpc
  have hL : dac * (dbc * (p.y - c.y)) = dbc * (dac * (p.y - c.y)) := by
    rw [← Int.mul_assoc, Int.mul_comm dac dbc, Int.mul_assoc]
  have hM : dac * (dpc * (b.y - c.y)) = dpc * (dac * (b.y - c.y)) := by
    rw [← Int.mul_assoc, Int.mul_comm dac dpc, Int.mul_assoc]
  have hR : dpc * (dbc * (a.y - c.y)) = dbc * (dpc * (a.y - c.y)) := by
    rw [← Int.mul_assoc, Int.mul_comm dpc dbc, Int.mul_assoc]
  have hcomb : dbc * (dac * (p.y - c.y)) ≤ dbc * (dpc * (a.y - c.y)) := by
    rw [← hL]
    exact Int.le_trans h1 (by rw [hM, ← hR]; exact h2)
  have hres : dac * (p.y - c.y) ≤ dpc * (a.y - c.y) :=
    Int.le_of_mul_le_mul_left hcomb hdbc
  have hdap_eq : dap = dac - dpc := by dsimp [dap, dac, dpc]; omega
  have hrew : dac * c.y + dpc * (a.y - c.y) = dac * a.y + dap * (c.y - a.y) := by
    have h1' : c.y - a.y = -(a.y - c.y) := by omega
    have h2' : dac * a.y - dac * c.y = dac * (a.y - c.y) := (Int.mul_sub dac a.y c.y).symm
    have h3' : dap * (c.y - a.y) = -((dac - dpc) * (a.y - c.y)) := by
      rw [hdap_eq, h1', Int.mul_neg]
    have h4' : dac * (a.y - c.y) - (dac - dpc) * (a.y - c.y) = dpc * (a.y - c.y) := by
      rw [← Int.sub_mul]; congr 1; omega
    rw [h3']; omega
  rw [Int.mul_sub] at hres
  dsimp [dac, dap] at hrew hres ⊢
  omega

private inductive RevHullXDec : List HullPt → Prop where
  | nil : RevHullXDec []
  | single (a : HullPt) : RevHullXDec [a]
  | cons {b a : HullPt} {rest : List HullPt} :
      a.x < b.x → RevHullXDec (a :: rest) → RevHullXDec (b :: a :: rest)

private inductive RevHullConcave : List HullPt → Prop where
  | nil : RevHullConcave []
  | single (a : HullPt) : RevHullConcave [a]
  | pair (b a : HullPt) : RevHullConcave [b, a]
  | cons {c b a : HullPt} {rest : List HullPt} :
      ((b.x : Int) - a.x) * (c.y - a.y) < ((c.x : Int) - a.x) * (b.y - a.y) →
      RevHullConcave (b :: a :: rest) →
      RevHullConcave (c :: b :: a :: rest)

private inductive RevHullDom (y : Nat → Int) : List HullPt → Prop where
  | nil : RevHullDom y []
  | single (a : HullPt) : RevHullDom y [a]
  | cons {b a : HullPt} {rest : List HullPt} :
      (∀ v : Nat, a.x ≤ v → v ≤ b.x → belowChord a b ⟨v, y v⟩) →
      RevHullDom y (a :: rest) →
      RevHullDom y (b :: a :: rest)

private structure RevHullInv (y : Nat → Int) (n : Nat) (rev : List HullPt) : Prop where
  head_eq : rev.head? = some ⟨n, y n⟩
  last_eq : rev.getLast? = some ⟨0, y 0⟩
  x_dec : RevHullXDec rev
  concave : RevHullConcave rev
  dom : RevHullDom y rev

private theorem pushHullPoint_preserves_inv (y : Nat → Int) (n : Nat)
    (rev : List HullPt) (hinv : RevHullInv y n rev) :
    RevHullInv y (n + 1) (pushHullPoint rev ⟨n + 1, y (n + 1)⟩) := by
  let c : HullPt := ⟨n + 1, y (n + 1)⟩
  have hpop_step : ∀ (stack : List HullPt),
      stack ≠ [] →
      (∀ b, stack.head? = some b → b.x < c.x ∧
        (∀ v : Nat, b.x ≤ v → v ≤ c.x → belowChord b c ⟨v, y v⟩)) →
      stack.getLast? = some ⟨0, y 0⟩ →
      RevHullXDec stack →
      RevHullConcave stack →
      RevHullDom y stack →
      RevHullInv y (n + 1) (c :: popHull c stack) := by
    intro stack hne hhd hlast hx hc hdom
    induction stack with
    | nil => exact absurd rfl hne
    | cons b tail ih =>
      obtain ⟨hbc, hdom_bc⟩ := hhd b rfl
      cases tail with
      | nil =>
        refine ⟨rfl, ?_, .cons hbc (.single b), .pair c b, .cons hdom_bc (.single b)⟩
        simpa [popHull] using hlast
      | cons a rest =>
        simp only [popHull]
        by_cases hturn : isNonStrictLeftTurn a b c = true
        · simp only [hturn, ↓reduceIte]
          cases hx with
          | cons hab hx_tail =>
            cases hc with
            | pair _ _ =>
              have hpop : ((c.x : Int) - a.x) * (b.y - a.y) ≤ ((b.x : Int) - a.x) * (c.y - a.y) := by
                simpa [isNonStrictLeftTurn, ge_iff_le] using hturn
              cases hdom with
              | cons hdom_ab hdom_tail =>
                apply ih (by simp)
                · intro a' ha'
                  simp only [List.head?_cons, Option.some.injEq] at ha'
                  subst ha'
                  refine ⟨Nat.lt_trans hab hbc, fun v hav hvc => ?_⟩
                  by_cases hvb : v ≤ b.x
                  · exact belowChord_trans_left hab hbc hpop (hdom_ab v hav hvb) hav
                  · exact belowChord_trans_right hab hbc hpop (hdom_bc v (by omega) hvc) hvc
                · simpa using hlast
                · exact hx_tail
                · exact .single a
                · exact hdom_tail
            | cons _ hc_tail =>
              have hpop : ((c.x : Int) - a.x) * (b.y - a.y) ≤ ((b.x : Int) - a.x) * (c.y - a.y) := by
                simpa [isNonStrictLeftTurn, ge_iff_le] using hturn
              cases hdom with
              | cons hdom_ab hdom_tail =>
                apply ih (by simp)
                · intro a' ha'
                  simp only [List.head?_cons, Option.some.injEq] at ha'
                  subst ha'
                  refine ⟨Nat.lt_trans hab hbc, fun v hav hvc => ?_⟩
                  by_cases hvb : v ≤ b.x
                  · exact belowChord_trans_left hab hbc hpop (hdom_ab v hav hvb) hav
                  · exact belowChord_trans_right hab hbc hpop (hdom_bc v (by omega) hvc) hvc
                · simpa using hlast
                · exact hx_tail
                · exact hc_tail
                · exact hdom_tail
        · simp only [hturn, Bool.false_eq_true, ↓reduceIte]
          have hstrict : ((b.x : Int) - a.x) * (c.y - a.y) < ((c.x : Int) - a.x) * (b.y - a.y) := by
            have hnot : ¬ ((((b.x : Int) - a.x) * (c.y - a.y)) ≥ (((c.x : Int) - a.x) * (b.y - a.y))) := by
              intro hge
              exact hturn (decide_eq_true hge)
            omega
          refine ⟨rfl, ?_, .cons hbc hx, .cons hstrict hc, .cons hdom_bc hdom⟩
          simpa using hlast
  have hne : rev ≠ [] := by
    intro h
    have := hinv.head_eq
    simp [h] at this
  apply hpop_step rev hne
  · intro b hb
    rw [hinv.head_eq] at hb
    injection hb with hbeq
    subst hbeq
    refine ⟨by dsimp [c]; omega, fun v hv1 hv2 => ?_⟩
    dsimp [c] at hv1 hv2
    have hv_cases : v = n ∨ v = n + 1 := by omega
    rcases hv_cases with rfl | rfl
    · unfold belowChord; simp [c]
    · unfold belowChord; simp [c]; omega
  · exact hinv.last_eq
  · exact hinv.x_dec
  · exact hinv.concave
  · exact hinv.dom

private theorem andrewHullRev_inv (y : Nat → Int) (cap : Nat) :
    RevHullInv y cap (andrewHullRev y cap) := by
  induction cap with
  | zero =>
    exact ⟨rfl, rfl, .single _, .single _, .single _⟩
  | succ n ih =>
    exact pushHullPoint_preserves_inv y n (andrewHullRev y n) ih

private theorem revHullXDec_getElem {rev : List HullPt} (hx : RevHullXDec rev)
    {i : Nat} (hi : i + 1 < rev.length) :
    rev[i + 1].x < rev[i].x := by
  induction hx generalizing i with
  | nil => simp at hi
  | single _ => simp at hi
  | @cons b a rest hlt _ ih =>
    cases i with
    | zero => simpa using hlt
    | succ i' =>
      have hi' : i' + 1 < (a :: rest).length := by simp at hi ⊢; omega
      simpa using ih hi'

private theorem revHullConcave_getElem {rev : List HullPt} (hc : RevHullConcave rev)
    {i : Nat} (hi : i + 2 < rev.length) :
    ((rev[i + 1].x : Int) - rev[i + 2].x) * (rev[i].y - rev[i + 2].y) <
      ((rev[i].x : Int) - rev[i + 2].x) * (rev[i + 1].y - rev[i + 2].y) := by
  induction hc generalizing i with
  | nil => simp at hi
  | single _ => simp at hi
  | pair _ _ =>
    simp only [List.length_cons, List.length_nil] at hi
    omega
  | @cons c b a rest hstrict _ ih =>
    cases i with
    | zero => simpa using hstrict
    | succ i' =>
      have hi' : i' + 2 < (b :: a :: rest).length := by simp at hi ⊢; omega
      simpa using ih hi'

/-- Vertex x-coordinates of `andrewHull y cap` are strictly increasing from `0` to `cap`. -/
theorem andrewHull_x_increasing (y : Nat → Int) (cap : Nat) :
    (andrewHull y cap).head? = some ⟨0, y 0⟩ ∧
    (andrewHull y cap).getLast? = some ⟨cap, y cap⟩ ∧
    ∀ i : Nat, ∀ h : i + 1 < (andrewHull y cap).length,
      (andrewHull y cap)[i].x < (andrewHull y cap)[i + 1].x := by
  have hinv := andrewHullRev_inv y cap
  refine ⟨?_, ?_, ?_⟩
  · simp [andrewHull, hinv.last_eq]
  · simp [andrewHull, hinv.head_eq]
  · intro i hi
    have hlen : (andrewHull y cap).length = (andrewHullRev y cap).length := by
      simp [andrewHull]
    let j := (andrewHullRev y cap).length - 2 - i
    have hj : j + 1 < (andrewHullRev y cap).length := by omega
    have hdec := revHullXDec_getElem hinv.x_dec hj
    have hidx0 : (andrewHull y cap)[i] = (andrewHullRev y cap)[j + 1] := by
      simp only [andrewHull, List.getElem_reverse]
      congr 1; dsimp [j]; omega
    have hidx1 : (andrewHull y cap)[i + 1] = (andrewHullRev y cap)[j] := by
      simp only [andrewHull, List.getElem_reverse]
      congr 1; dsimp [j]; omega
    rw [hidx0, hidx1]
    exact hdec

/-- Consecutive chord slopes of `andrewHull y cap` are strictly decreasing
    (exact cross-product form, zero division). -/
theorem andrewHull_antitone (y : Nat → Int) (cap : Nat) :
    ∀ i : Nat, ∀ h : i + 2 < (andrewHull y cap).length,
      let a := (andrewHull y cap)[i]
      let b := (andrewHull y cap)[i + 1]
      let c := (andrewHull y cap)[i + 2]
      ((b.x : Int) - a.x) * (c.y - b.y) < ((c.x : Int) - b.x) * (b.y - a.y) := by
  have hinv := andrewHullRev_inv y cap
  intro i hi
  have hlen : (andrewHull y cap).length = (andrewHullRev y cap).length := by
    simp [andrewHull]
  let j := (andrewHullRev y cap).length - 3 - i
  have hj : j + 2 < (andrewHullRev y cap).length := by omega
  have hconc := revHullConcave_getElem hinv.concave hj
  have hidx0 : (andrewHull y cap)[i] = (andrewHullRev y cap)[j + 2] := by
    simp only [andrewHull, List.getElem_reverse]
    congr 1; dsimp [j]; omega
  have hidx1 : (andrewHull y cap)[i + 1] = (andrewHullRev y cap)[j + 1] := by
    simp only [andrewHull, List.getElem_reverse]
    congr 1; dsimp [j]; omega
  have hidx2 : (andrewHull y cap)[i + 2] = (andrewHullRev y cap)[j] := by
    simp only [andrewHull, List.getElem_reverse]
    congr 1; dsimp [j]; omega
  dsimp only
  rw [hidx0, hidx1, hidx2]
  have hL : (((andrewHullRev y cap)[j + 1].x : Int) - (andrewHullRev y cap)[j + 2].x) *
      ((andrewHullRev y cap)[j].y - (andrewHullRev y cap)[j + 2].y) =
      (((andrewHullRev y cap)[j + 1].x : Int) - (andrewHullRev y cap)[j + 2].x) *
      ((andrewHullRev y cap)[j].y - (andrewHullRev y cap)[j + 1].y) +
      (((andrewHullRev y cap)[j + 1].x : Int) - (andrewHullRev y cap)[j + 2].x) *
      ((andrewHullRev y cap)[j + 1].y - (andrewHullRev y cap)[j + 2].y) := by
    rw [← Int.mul_add]; congr 1; omega
  have hR : (((andrewHullRev y cap)[j].x : Int) - (andrewHullRev y cap)[j + 2].x) *
      ((andrewHullRev y cap)[j + 1].y - (andrewHullRev y cap)[j + 2].y) =
      (((andrewHullRev y cap)[j].x : Int) - (andrewHullRev y cap)[j + 1].x) *
      ((andrewHullRev y cap)[j + 1].y - (andrewHullRev y cap)[j + 2].y) +
      (((andrewHullRev y cap)[j + 1].x : Int) - (andrewHullRev y cap)[j + 2].x) *
      ((andrewHullRev y cap)[j + 1].y - (andrewHullRev y cap)[j + 2].y) := by
    rw [← Int.add_mul]; congr 1; omega
  omega

/-- Every point `(v, y v)` with `v ≤ cap` (for `0 < cap`) lies on or below the
    piecewise-linear chord joining the enclosing vertices of `andrewHull y cap`
    (exact cross-product dominance, zero division). -/
theorem andrewHull_upper_bound (y : Nat → Int) (cap : Nat) (hcap : 0 < cap)
    (v : Nat) (hv : v ≤ cap) :
    ∃ i : Nat, ∃ h : i + 1 < (andrewHull y cap).length,
      let a := (andrewHull y cap)[i]
      let b := (andrewHull y cap)[i + 1]
      a.x ≤ v ∧ v ≤ b.x ∧
      ((b.x : Int) - a.x) * y v ≤
        ((b.x : Int) - a.x) * a.y + ((v : Int) - a.x) * (b.y - a.y) := by
  have hinv := andrewHullRev_inv y cap
  have hlen_ge2 : 2 ≤ (andrewHullRev y cap).length := by
    cases hrev : andrewHullRev y cap with
    | nil =>
      have := hinv.head_eq
      simp [hrev] at this
    | cons p rest =>
      cases rest with
      | nil =>
        have hh := hinv.head_eq
        have hl := hinv.last_eq
        simp [hrev] at hh hl
        have hpx : p.x = cap := by simpa using congrArg HullPt.x hh
        have hpx0 : p.x = 0 := by simpa using congrArg HullPt.x hl
        omega
      | cons _ _ => simp
  have haux : ∀ (r : List HullPt), 2 ≤ r.length →
      RevHullDom y r →
      (∀ lo hi, r.head? = some hi → r.getLast? = some lo → lo.x ≤ v → v ≤ hi.x →
        ∃ j : Nat, ∃ hj : j + 1 < r.length,
          r[j + 1].x ≤ v ∧ v ≤ r[j].x ∧ belowChord r[j + 1] r[j] ⟨v, y v⟩) := by
    intro r hlen hd
    induction hd with
    | nil => simp at hlen
    | single _ => simp at hlen
    | cons hseg htail ih =>
      rename_i b a rest
      intro lo hi hhead hlast hlo hhi
      simp only [List.head?_cons, Option.some.injEq] at hhead
      subst hhead
      by_cases hva : a.x ≤ v
      · exact ⟨0, by simp, hva, hhi, hseg v hva hhi⟩
      · cases rest with
        | nil =>
          have hla : a = lo := by simpa using hlast
          subst hla
          omega
        | cons a2 rest2 =>
          have hv_le_a : v ≤ a.x := by omega
          have hlast' : (a :: a2 :: rest2).getLast? = some lo := by simpa using hlast
          obtain ⟨j, hj, h1, h2, h3⟩ := ih (by simp) lo a rfl hlast' hlo hv_le_a
          refine ⟨j + 1, by simp at hj ⊢; omega, ?_, ?_, ?_⟩
          · simpa using h1
          · simpa using h2
          · simpa using h3
  obtain ⟨j, hj, h1, h2, h3⟩ := haux (andrewHullRev y cap) hlen_ge2 hinv.dom
    ⟨0, y 0⟩ ⟨cap, y cap⟩ hinv.head_eq hinv.last_eq (Nat.zero_le v) hv
  have hlen : (andrewHull y cap).length = (andrewHullRev y cap).length := by simp [andrewHull]
  let i := (andrewHullRev y cap).length - 2 - j
  have hi : i + 1 < (andrewHull y cap).length := by omega
  have hidx0 : (andrewHull y cap)[i] = (andrewHullRev y cap)[j + 1] := by
    simp only [andrewHull, List.getElem_reverse]
    congr 1; dsimp [i]; omega
  have hidx1 : (andrewHull y cap)[i + 1] = (andrewHullRev y cap)[j] := by
    simp only [andrewHull, List.getElem_reverse]
    congr 1; dsimp [i]; omega
  refine ⟨i, hi, ?_⟩
  dsimp only
  rw [hidx0, hidx1]
  exact ⟨h1, h2, h3⟩

/-- Exact integer ceiling division `⌈num / den⌉` for `den > 0`.
    Matches `Integer::div_ceil` in `exact_bounds.rs`. -/
def intDivCeil (num den : Int) : Int :=
  -((-num) / den)

private theorem intDivCeil_mono {n₁ n₂ d : Int} (hd : 0 < d) (h : n₁ ≤ n₂) :
    intDivCeil n₁ d ≤ intDivCeil n₂ d := by
  unfold intDivCeil
  have hneg : -n₂ ≤ -n₁ := by omega
  have hdiv : (-n₂) / d ≤ (-n₁) / d := Int.ediv_le_ediv hd hneg
  omega

/-- Segment-level greedy capping soundness for non-positive slopes:
    on a segment `(dx, dy)` with `dx > 0` and `dy ≤ 0`, when `spent < pMin ≤ pMax`,
    consuming `takeMin = min dx (pMin - spent)` weakly dominates consuming
    `takeMax = min dx (pMax - spent)` (and strictly dominates when `dy < 0` and
    `takeMin < takeMax`), and attains the exact maximum over all `t ∈ [takeMin, takeMax]`
    in both exact scaled-numerator and `intDivCeil` form. -/
theorem greedy_seg_cap_neg_dy_optimal
    (dx pMin pMax spent : Nat) (dy : Int)
    (hdx : 0 < dx) (hdy : dy ≤ 0) (hsp : spent < pMin) (hpm : pMin ≤ pMax) :
    let takeMin := min dx (pMin - spent)
    let takeMax := min dx (pMax - spent)
    takeMin ≤ takeMax ∧
    (takeMax : Int) * dy ≤ (takeMin : Int) * dy ∧
    (dy < 0 → takeMin < takeMax → (takeMax : Int) * dy < (takeMin : Int) * dy) ∧
    intDivCeil ((takeMax : Int) * dy) (dx : Int) ≤
      intDivCeil ((takeMin : Int) * dy) (dx : Int) ∧
    ∀ t : Nat, takeMin ≤ t → t ≤ takeMax →
      (t : Int) * dy ≤ (takeMin : Int) * dy ∧
      intDivCeil ((t : Int) * dy) (dx : Int) ≤
        intDivCeil ((takeMin : Int) * dy) (dx : Int) := by
  have _ := hsp
  dsimp only
  have hle : min dx (pMin - spent) ≤ min dx (pMax - spent) := by omega
  have hmul : ∀ a b : Nat, a ≤ b → (b : Int) * dy ≤ (a : Int) * dy := by
    intro a b hab
    have hdiff : ((b : Int) - a) * dy ≤ 0 :=
      Int.mul_nonpos_of_nonneg_of_nonpos (by omega) hdy
    rw [Int.sub_mul] at hdiff
    omega
  have hdxInt : (0 : Int) < (dx : Int) := Int.ofNat_lt.mpr hdx
  have hmax_le := hmul _ _ hle
  refine ⟨hle, hmax_le, ?_, intDivCeil_mono hdxInt hmax_le, ?_⟩
  · intro hlt htake
    have hdiff : ((min dx (pMax - spent) : Nat) : Int) - ((min dx (pMin - spent) : Nat) : Int) > 0 := by
      omega
    have hneg : (((min dx (pMax - spent) : Nat) : Int) - ((min dx (pMin - spent) : Nat) : Int)) * dy < 0 :=
      Int.mul_neg_of_pos_of_neg hdiff hlt
    rw [Int.sub_mul] at hneg
    omega
  · intro t ht1 _
    have ht_le := hmul _ _ ht1
    exact ⟨ht_le, intDivCeil_mono hdxInt ht_le⟩

/-! ## 11. Wave 1 dominance: `K = 1` flat-buff dominance and non-monotone bleed ARC tables -/

/-- Strict lexicographic order on a primary `(score, ar_total)` pair. -/
def PairLt (p q : Int × Int) : Prop :=
  p.1 < q.1 ∨ (p.1 = q.1 ∧ p.2 < q.2)

/-- Weak lexicographic order on a primary `(score, ar_total)` pair. -/
def PairLe (p q : Int × Int) : Prop :=
  p = q ∨ PairLt p q

private theorem pairLt_trans {p q r : Int × Int}
    (hpq : PairLt p q) (hqr : PairLt q r) : PairLt p r := by
  rcases hpq with h1 | ⟨he1, h2⟩ <;> rcases hqr with h3 | ⟨he2, h4⟩
  · exact Or.inl (Int.lt_trans h1 h3)
  · exact Or.inl (by omega)
  · exact Or.inl (by omega)
  · exact Or.inr ⟨he1.trans he2, Int.lt_trans h2 h4⟩

private theorem pairLt_of_pairLt_of_pairLe {p q r : Int × Int}
    (hpq : PairLt p q) (hqr : PairLe q r) : PairLt p r := by
  rcases hqr with rfl | hlt
  · exact hpq
  · exact pairLt_trans hpq hlt

private theorem pairLt_irrefl (p : Int × Int) : ¬ PairLt p p := by
  rintro (h | ⟨_, h⟩) <;> exact Int.lt_irrefl _ h

private theorem pairLt_scale_add_left (worldMult : Int) (base bA bB : Int × Int)
    (hPos : 0 < worldMult) (hBuff : PairLt bA bB) :
    PairLt
      (worldMult * base.1 + worldMult * bA.1, worldMult * base.2 + worldMult * bA.2)
      (worldMult * base.1 + worldMult * bB.1, worldMult * base.2 + worldMult * bB.2) := by
  rcases hBuff with h1 | ⟨he1, h2⟩
  · left
    exact Int.add_lt_add_left (Int.mul_lt_mul_of_pos_left h1 hPos) _
  · right
    refine ⟨?_, ?_⟩
    · simp [he1]
    · exact Int.add_lt_add_left (Int.mul_lt_mul_of_pos_left h2 hPos) _

/-- Exact `K = 1` Loadout / `WeaponOnly` flat-buff dominance:
    for positive world multiplier `worldMult > 0`, any base weapon pair `base : α → Int × Int`
    (representing `(score_base, ar_total_base)` for `MaxAr`/`MaxPhysicalAr`, or
    `(bleed, ar_total_base)` with zero first buff component for `BleedThenAr`, where scaling
    `bleed` by `worldMult > 0` is an order-preserving embedding), and two flat
    additive buffs `bA, bB` with `PairLt bA bB`:
    1. At every allocation `v`, the scaled primary pair of Ash A is strictly less than Ash B's.
    2. For every feasible `vA`, there exists a feasible witness `vB` (`vA` itself) beating it.
    3. For every feasible `vA` and any `optB` with `PairLe (pairB vA) optB` (e.g., Ash B's optimum
       over `D`), `pairA vA` is strictly less than `optB`, so Ash A can neither win `K = 1` nor
       tie Ash B on the primary pair to reach secondary tie-breakers. -/
theorem k1_loadout_flat_buff_dominates {α : Type}
    (worldMult : Int) (base : α → Int × Int) (bA bB : Int × Int) (D : α → Prop)
    (hPos : 0 < worldMult)
    (hBuff : PairLt bA bB) :
    let pairA (v : α) : Int × Int :=
      (worldMult * (base v).1 + worldMult * bA.1, worldMult * (base v).2 + worldMult * bA.2)
    let pairB (v : α) : Int × Int :=
      (worldMult * (base v).1 + worldMult * bB.1, worldMult * (base v).2 + worldMult * bB.2)
    (∀ v : α, PairLt (pairA v) (pairB v)) ∧
    (∀ vA : α, D vA → ∃ vB : α, D vB ∧ PairLt (pairA vA) (pairB vB)) ∧
    (∀ vA : α, D vA → ∀ optB : Int × Int, PairLe (pairB vA) optB → PairLt (pairA vA) optB) := by
  dsimp only
  have hPoint : ∀ v : α,
      PairLt
        (worldMult * (base v).1 + worldMult * bA.1, worldMult * (base v).2 + worldMult * bA.2)
        (worldMult * (base v).1 + worldMult * bB.1, worldMult * (base v).2 + worldMult * bB.2) :=
    fun v => pairLt_scale_add_left worldMult (base v) bA bB hPos hBuff
  refine ⟨hPoint, ?_, ?_⟩
  · intro vA hvA
    exact ⟨vA, hvA, hPoint vA⟩
  · intro vA _ optB hOpt
    exact pairLt_of_pairLt_of_pairLe (hPoint vA) hOpt

/-- Companion `min_bleed` same-floor dominance safety: when Ash A and Ash B share the exact
    same feasibility predicate `P` (e.g., identical `min_bleed` ARC-floor domain
    `D' v := D v ∧ P v` as guaranteed by `split_by_bleed_floor` within one `PreparedWeapon`),
    every feasible allocation `v` for Ash A is also feasible for Ash B and strictly dominated
    at `v`. Hence no feasible `vA` for Ash A can achieve the `K = 1` optimum on `D'`. -/
theorem k1_min_bleed_same_floor_safe {α : Type}
    (worldMult : Int) (base : α → Int × Int) (bA bB : Int × Int)
    (D P : α → Prop)
    (hPos : 0 < worldMult)
    (hBuff : PairLt bA bB) :
    let D' (v : α) : Prop := D v ∧ P v
    let pairA (v : α) : Int × Int :=
      (worldMult * (base v).1 + worldMult * bA.1, worldMult * (base v).2 + worldMult * bA.2)
    let pairB (v : α) : Int × Int :=
      (worldMult * (base v).1 + worldMult * bB.1, worldMult * (base v).2 + worldMult * bB.2)
    (∀ v : α, D' v → D' v ∧ PairLt (pairA v) (pairB v)) ∧
    ¬ ∃ vA : α, D' vA ∧ (∀ vB : α, D' vB → PairLe (pairB vB) (pairA vA)) := by
  dsimp only
  have hPoint : ∀ v : α,
      PairLt
        (worldMult * (base v).1 + worldMult * bA.1, worldMult * (base v).2 + worldMult * bA.2)
        (worldMult * (base v).1 + worldMult * bB.1, worldMult * (base v).2 + worldMult * bB.2) :=
    fun v => pairLt_scale_add_left worldMult (base v) bA bB hPos hBuff
  refine ⟨fun v hv => ⟨hv, hPoint v⟩, ?_⟩
  rintro ⟨vA, hvA, hMax⟩
  exact pairLt_irrefl _ (pairLt_of_pairLt_of_pairLe (hPoint vA) (hMax vA hvA))

private def intervalMaxAux (f : Nat → Int) (lo : Nat) : Nat → Int
  | 0 => f lo
  | k + 1 => max (intervalMaxAux f lo k) (f (lo + k + 1))

/-- Maximum of an arbitrary (not necessarily monotone) curve `f : Nat → Int` over `[lo, hi]`.
    When `hi < lo`, evaluates to `f lo`. -/
def intervalMax (f : Nat → Int) (lo hi : Nat) : Int :=
  intervalMaxAux f lo (hi - lo)

private theorem intervalMaxAux_ge (f : Nat → Int) (lo k : Nat) :
    ∀ a : Nat, lo ≤ a → a ≤ lo + k → f a ≤ intervalMaxAux f lo k := by
  induction k with
  | zero =>
    intro a h1 h2
    have ha : a = lo := by omega
    subst ha
    exact Int.le_refl _
  | succ k' ih =>
    intro a h1 h2
    simp only [intervalMaxAux]
    by_cases hle : a ≤ lo + k'
    · have := ih a h1 hle
      omega
    · have ha : a = lo + k' + 1 := by omega
      subst ha
      omega

private theorem intervalMaxAux_attained (f : Nat → Int) (lo k : Nat) :
    ∃ aStar : Nat, lo ≤ aStar ∧ aStar ≤ lo + k ∧ intervalMaxAux f lo k = f aStar := by
  induction k with
  | zero =>
    exact ⟨lo, Nat.le_refl _, Nat.le_refl _, rfl⟩
  | succ k' ih =>
    obtain ⟨aStar, h1, h2, heq⟩ := ih
    simp only [intervalMaxAux]
    by_cases hle : f (lo + k' + 1) ≤ intervalMaxAux f lo k'
    · refine ⟨aStar, h1, by omega, ?_⟩
      omega
    · refine ⟨lo + k' + 1, by omega, by omega, ?_⟩
      omega

/-- Exact interval maximum soundness on arbitrary (not necessarily monotone) curves `f : Nat → Int`:
    for `lo ≤ hi`, `intervalMax f lo hi` upper-bounds `f a` for every `a ∈ [lo, hi]` and is
    attained at some `aStar ∈ [lo, hi]`. -/
theorem bleed_arc_interval_max_dominates
    (f : Nat → Int) (lo hi : Nat) (hLoHi : lo ≤ hi) :
    (∀ a : Nat, lo ≤ a → a ≤ hi → f a ≤ intervalMax f lo hi) ∧
    (∃ aStar : Nat, lo ≤ aStar ∧ aStar ≤ hi ∧ intervalMax f lo hi = f aStar) := by
  unfold intervalMax
  have hAdd : lo + (hi - lo) = hi := by omega
  constructor
  · intro a h1 h2
    exact intervalMaxAux_ge f lo (hi - lo) a h1 (by omega)
  · obtain ⟨aStar, h1, h2, heq⟩ := intervalMaxAux_attained f lo (hi - lo)
    exact ⟨aStar, h1, by omega, heq⟩

/-- Pointwise bleed-effect dominance over `[lo, hi]` for arbitrary (possibly non-monotone)
    bleed curves: if `fA a ≤ fB a` on `[lo, hi]`, `0 < worldMult`, and either `fA a < fB a`
    everywhere on `[lo, hi]` or `buffA < buffB`, then `(fA a, worldMult * (arBase + buffA))`
    is strictly lexicographically less than `(fB a, worldMult * (arBase + buffB))` for every
    `a ∈ [lo, hi]` and every `arBase : Int`. -/
theorem bleed_effect_pointwise_dominates
    (fA fB : Nat → Int) (lo hi : Nat) (worldMult buffA buffB : Int)
    (hPos : 0 < worldMult)
    (hLe : ∀ a : Nat, lo ≤ a → a ≤ hi → fA a ≤ fB a)
    (hStrict : (∀ a : Nat, lo ≤ a → a ≤ hi → fA a < fB a) ∨ buffA < buffB) :
    ∀ (a : Nat) (arBase : Int), lo ≤ a → a ≤ hi →
      PairLt (fA a, worldMult * (arBase + buffA)) (fB a, worldMult * (arBase + buffB)) := by
  intro a arBase h1 h2
  rcases hStrict with hF | hB
  · exact Or.inl (hF a h1 h2)
  · have hle_a := hLe a h1 h2
    rcases Int.lt_or_eq_of_le hle_a with hlt | heq
    · exact Or.inl hlt
    · right
      refine ⟨heq, ?_⟩
      exact Int.mul_lt_mul_of_pos_left (Int.add_lt_add_left hB arBase) hPos

private def firstQualifyingArcAux (f : Nat → Int) (cutoff : Int) (cur : Nat) : Nat → Option Nat
  | 0 => none
  | count + 1 =>
    if cutoff ≤ f cur then
      some cur
    else
      firstQualifyingArcAux f cutoff (cur + 1) count

/-- Smallest ARC level `a ∈ [lo, hi]` with `cutoff ≤ f a` on an arbitrary (not necessarily
    monotone) curve `f : Nat → Int`, or `none` if no level in `[lo, hi]` meets `cutoff`. -/
def firstQualifyingArc (f : Nat → Int) (lo hi : Nat) (cutoff : Int) : Option Nat :=
  if lo ≤ hi then
    firstQualifyingArcAux f cutoff lo (hi - lo + 1)
  else
    none

private theorem firstQualifyingArcAux_some (f : Nat → Int) (cutoff : Int) :
    ∀ (count cur arcReq : Nat),
      firstQualifyingArcAux f cutoff cur count = some arcReq →
      cur ≤ arcReq ∧ arcReq < cur + count ∧ cutoff ≤ f arcReq ∧
        ∀ a : Nat, cur ≤ a → a < arcReq → f a < cutoff
  | 0, _, _, h => by simp [firstQualifyingArcAux] at h
  | count + 1, cur, arcReq, h => by
    simp only [firstQualifyingArcAux] at h
    by_cases hc : cutoff ≤ f cur
    · simp only [hc, ↓reduceIte, Option.some.injEq] at h
      subst h
      exact ⟨Nat.le_refl _, by omega, hc, fun a h1 h2 => by omega⟩
    · simp only [hc, ↓reduceIte] at h
      obtain ⟨h1, h2, h3, h4⟩ := firstQualifyingArcAux_some f cutoff count (cur + 1) arcReq h
      refine ⟨by omega, by omega, h3, fun a ha1 ha2 => ?_⟩
      by_cases heq : a = cur
      · subst heq; omega
      · exact h4 a (by omega) ha2

private theorem firstQualifyingArcAux_none (f : Nat → Int) (cutoff : Int) :
    ∀ (count cur : Nat),
      firstQualifyingArcAux f cutoff cur count = none →
      ∀ a : Nat, cur ≤ a → a < cur + count → f a < cutoff
  | 0, _, _, a, h1, h2 => by omega
  | count + 1, cur, h, a, ha1, ha2 => by
    simp only [firstQualifyingArcAux] at h
    by_cases hc : cutoff ≤ f cur
    · simp [hc] at h
    · simp only [hc, ↓reduceIte] at h
      by_cases heq : a = cur
      · subst heq; omega
      · exact firstQualifyingArcAux_none f cutoff count (cur + 1) h a (by omega) (by omega)

/-- Soundness of `firstQualifyingArc` on arbitrary (possibly non-monotone) bleed curves:
    - If it returns `some arcReq`, then `arcReq ∈ [lo, hi]`, `cutoff ≤ f arcReq`, and every
      strictly lower `a ∈ [lo, arcReq)` has `f a < cutoff` (so raising `mins[STAT_ARC]` to
      `max(mins[STAT_ARC], arcReq)` is exact).
    - If it returns `none`, then every `a ∈ [lo, hi]` has `f a < cutoff` (so pruning the
      branch is exact). -/
theorem bleed_arc_first_qualifying_sound
    (f : Nat → Int) (lo hi : Nat) (cutoff : Int) (hLoHi : lo ≤ hi) :
    (∀ arcReq : Nat, firstQualifyingArc f lo hi cutoff = some arcReq →
      lo ≤ arcReq ∧ arcReq ≤ hi ∧ cutoff ≤ f arcReq ∧
        ∀ a : Nat, lo ≤ a → a < arcReq → f a < cutoff) ∧
    (firstQualifyingArc f lo hi cutoff = none →
      ∀ a : Nat, lo ≤ a → a ≤ hi → f a < cutoff) := by
  unfold firstQualifyingArc
  simp only [hLoHi, ↓reduceIte]
  constructor
  · intro arcReq h
    obtain ⟨h1, h2, h3, h4⟩ := firstQualifyingArcAux_some f cutoff (hi - lo + 1) lo arcReq h
    exact ⟨h1, by omega, h3, h4⟩
  · intro h a h1 h2
    exact firstQualifyingArcAux_none f cutoff (hi - lo + 1) lo h a h1 (by omega)

/-! ## 12. Wave 3 UCH hull domain reuse and curve-bucket factoring -/

/-- Soundness of reusing a `max_level` Upper Concave Hull on any lower-level feasible allocation.
    If `capsLo i ≤ capsHi i` for every stat, `env` is a concave upper envelope of the shifted curve
    `y i v - y i 0` on `[0, capsHi i]` (possibly non-monotonic / dipping), and `vs` is any feasible
    lower-level allocation with `vs i ≤ capsLo i` and `pMinLo ≤ ∑ vs i ≤ pMaxLo`, then evaluating
    the `max_level` hull at `[pMinLo, pMaxLo]` soundly upper-bounds `∑ (y i (vs i) - y i 0)`. -/
theorem uch_max_domain_reuse_sound
    (capsLo capsHi : StatIdx → Nat) (y : StatIdx → Nat → Int)
    (env : ConcaveUpperEnvelope capsHi (fun i v => y i v - y i 0))
    (vs : StatVec) (pMinLo pMaxLo : Nat)
    (hDom : ∀ i : StatIdx, capsLo i ≤ capsHi i)
    (hCapLo : ∀ i : StatIdx, vs i ≤ capsLo i)
    (hLo : pMinLo ≤ ((List.finRange 5).map vs).sum)
    (hHi : ((List.finRange 5).map vs).sum ≤ pMaxLo) :
    ((List.finRange 5).map (fun i => y i (vs i) - y i 0)).sum ≤
      ((List.finRange 5).map env.h0).sum + topKIntervalSum (allMarginals capsHi env.marg) pMinLo pMaxLo :=
  concave_hull_greedy_interval_upper_bound env vs pMinLo pMaxLo
    (fun i => Nat.le_trans (hCapLo i) (hDom i)) hLo hHi

/-- Factoring additive fixed-point coefficients sharing a curve value `gamma` before multiplying
    is identically equal over `Int`. -/
theorem factored_curve_sum_eq (cs : List Int) (gamma : Int) :
    (cs.map (fun c => c * gamma)).sum = cs.sum * gamma := by
  induction cs with
  | nil => simp
  | cons c cs ih =>
    simp only [List.map_cons, List.sum_cons, ih, Int.add_mul]

end EldenRingOpt
