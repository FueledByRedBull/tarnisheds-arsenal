/-
  Formal proof of exact normalization, active-component compaction, and
  fixed-width integer overflow bounds for Tarnished's Arsenal's exact
  lexicographic optimizer (`core/er_optimizer_core/src/optimizer/exact_dp.rs`).

  Pure Lean 4 (`Init` only via `EldenRingOpt.Basic`), zero `sorry`, zero custom axioms.
-/
import EldenRingOpt.Basic

namespace EldenRingOpt

/-! ## 1. Common-denominator scaling and exact GCD division -/

/-- Scaling each metric component by `lcmDen k > 0` and dividing exactly by a
    positive common divisor `gcd k > 0` preserves both equality and `VecLt`. -/
theorem scale_div_gcd_preserves_order {N : Nat}
    (lcmDen gcd : Fin N → Int)
    (hlcm : ∀ k : Fin N, 0 < lcmDen k)
    (hgcd : ∀ k : Fin N, 0 < gcd k)
    (a b : Fin N → Int)
    (hda : ∀ k : Fin N, gcd k ∣ lcmDen k * a k)
    (hdb : ∀ k : Fin N, gcd k ∣ lcmDen k * b k) :
    ((fun k => (lcmDen k * a k) / gcd k) = (fun k => (lcmDen k * b k) / gcd k) ↔ a = b) ∧
    (VecLt (fun k => (lcmDen k * a k) / gcd k) (fun k => (lcmDen k * b k) / gcd k) ↔ VecLt a b) := by
  let na : Fin N → Int := fun k => (lcmDen k * a k) / gcd k
  let nb : Fin N → Int := fun k => (lcmDen k * b k) / gcd k
  have hga : (fun k => gcd k * na k) = (fun k => lcmDen k * a k) := by
    funext k
    exact Int.mul_ediv_cancel' (hda k)
  have hgb : (fun k => gcd k * nb k) = (fun k => lcmDen k * b k) := by
    funext k
    exact Int.mul_ediv_cancel' (hdb k)
  constructor
  · calc
      na = nb ↔ (fun k => gcd k * na k) = (fun k => gcd k * nb k) :=
        (vecEq_scale_pos gcd hgcd na nb).symm
      _ ↔ (fun k => lcmDen k * a k) = (fun k => lcmDen k * b k) := by
        rw [hga, hgb]
      _ ↔ a = b :=
        vecEq_scale_pos lcmDen hlcm a b
  · calc
      VecLt na nb ↔ VecLt (fun k => gcd k * na k) (fun k => gcd k * nb k) :=
        (vecLt_scale_pos_iff gcd hgcd na nb).symm
      _ ↔ VecLt (fun k => lcmDen k * a k) (fun k => lcmDen k * b k) := by
        rw [hga, hgb]
      _ ↔ VecLt a b :=
        vecLt_scale_pos_iff lcmDen hlcm a b

/-- Corollary of `scale_div_gcd_preserves_order` for full `LexKey` strict preference. -/
theorem scale_div_gcd_preserves_lex {N : Nat}
    (lcmDen gcd : Fin N → Int)
    (hlcm : ∀ k : Fin N, 0 < lcmDen k)
    (hgcd : ∀ k : Fin N, 0 < gcd k)
    (a b : LexKey N)
    (hda : ∀ k : Fin N, gcd k ∣ lcmDen k * a.metrics k)
    (hdb : ∀ k : Fin N, gcd k ∣ lcmDen k * b.metrics k) :
    LexLt ⟨fun k => (lcmDen k * a.metrics k) / gcd k, a.stats⟩
          ⟨fun k => (lcmDen k * b.metrics k) / gcd k, b.stats⟩ ↔
    LexLt a b := by
  have ⟨heq, hlt⟩ := scale_div_gcd_preserves_order lcmDen gcd hlcm hgcd a.metrics b.metrics hda hdb
  simp only [LexLt, heq, hlt]

/-- Corollary of `scale_div_gcd_preserves_order` for full `LexKey` weak preference. -/
theorem scale_div_gcd_preserves_lexLe {N : Nat}
    (lcmDen gcd : Fin N → Int)
    (hlcm : ∀ k : Fin N, 0 < lcmDen k)
    (hgcd : ∀ k : Fin N, 0 < gcd k)
    (a b : LexKey N)
    (hda : ∀ k : Fin N, gcd k ∣ lcmDen k * a.metrics k)
    (hdb : ∀ k : Fin N, gcd k ∣ lcmDen k * b.metrics k) :
    LexLe ⟨fun k => (lcmDen k * a.metrics k) / gcd k, a.stats⟩
          ⟨fun k => (lcmDen k * b.metrics k) / gcd k, b.stats⟩ ↔
    LexLe a b := by
  have ⟨heq, _⟩ := scale_div_gcd_preserves_order lcmDen gcd hlcm hgcd a.metrics b.metrics hda hdb
  have hlt := scale_div_gcd_preserves_lex lcmDen gcd hlcm hgcd a b hda hdb
  constructor
  · rintro (h | h)
    · left
      have hm := congrArg LexKey.metrics h
      have hs := congrArg LexKey.stats h
      exact LexKey.ext (heq.mp hm) hs
    · exact Or.inr (hlt.mp h)
  · rintro (h | h)
    · left
      subst h
      rfl
    · exact Or.inr (hlt.mpr h)

/-! ## 2. Dyadic scaling and `min_tz` + odd GCD factoring -/

/-- Multiplying by `2^e : Int` agrees with multiplying by `Int.ofNat (2^e)`,
    and `2^e : Int` is strictly positive. -/
theorem dyadic_shift_eq_mul_pow2 (x : Int) (e : Nat) :
    x * ((2 : Int) ^ e) = x * Int.ofNat (2 ^ e) ∧ 0 < (2 : Int) ^ e := by
  have hpow : (2 : Int) ^ e = Int.ofNat (2 ^ e) := by
    induction e with
    | zero => rfl
    | succ n ih =>
      rw [Int.pow_succ, ih, Nat.pow_succ]
      change ((2 ^ n : Nat) : Int) * ((2 : Nat) : Int) = ((2 ^ n * 2 : Nat) : Int)
      exact (Int.natCast_mul (2 ^ n) 2).symm
  have hposNat : 0 < 2 ^ e := Nat.pow_pos (by decide : 0 < 2)
  constructor
  · rw [hpow]
  · rw [hpow]
    exact Int.ofNat_lt.mpr hposNat

/-- Exact two-step division `(x / 2^tz) / oddGcd = x / (2^tz * oddGcd)` when
    `2^tz * oddGcd ∣ x` and `oddGcd > 0`. -/
theorem dyadic_strip_and_odd_gcd_ediv (x oddGcd : Int) (tz : Nat)
    (hodd : 0 < oddGcd) (hdiv : ((2 : Int) ^ tz * oddGcd) ∣ x) :
    (x / (2 : Int) ^ tz) / oddGcd = x / ((2 : Int) ^ tz * oddGcd) := by
  obtain ⟨q, hq⟩ := hdiv
  have hpowPos : 0 < (2 : Int) ^ tz := (dyadic_shift_eq_mul_pow2 1 tz).2
  have hpowNe : (2 : Int) ^ tz ≠ 0 := Int.ne_of_gt hpowPos
  have hoddNe : oddGcd ≠ 0 := Int.ne_of_gt hodd
  have hprodPos : 0 < (2 : Int) ^ tz * oddGcd := Int.mul_pos hpowPos hodd
  have hprodNe : (2 : Int) ^ tz * oddGcd ≠ 0 := Int.ne_of_gt hprodPos
  have hstep1 : x / (2 : Int) ^ tz = oddGcd * q := by
    rw [hq, Int.mul_assoc]
    exact Int.mul_ediv_cancel_left (oddGcd * q) hpowNe
  have hstep2 : (x / (2 : Int) ^ tz) / oddGcd = q := by
    rw [hstep1]
    exact Int.mul_ediv_cancel_left q hoddNe
  have hrhs : x / ((2 : Int) ^ tz * oddGcd) = q := by
    rw [hq]
    exact Int.mul_ediv_cancel_left q hprodNe
  rw [hstep2, hrhs]

/-- Factoring each positive common divisor as `2^(tz k) * oddGcd k` (with
    `oddGcd k > 0`, as in the fast `min_tz` + Stein's binary GCD path) gives exact
    two-stage division and preserves equality and `VecLt`. -/
theorem dyadic_strip_and_odd_gcd_preserves_order {N : Nat}
    (lcmDen oddGcd : Fin N → Int) (tz : Fin N → Nat)
    (hlcm : ∀ k : Fin N, 0 < lcmDen k)
    (hodd : ∀ k : Fin N, 0 < oddGcd k)
    (a b : Fin N → Int)
    (hda : ∀ k : Fin N, ((2 : Int) ^ tz k * oddGcd k) ∣ lcmDen k * a k)
    (hdb : ∀ k : Fin N, ((2 : Int) ^ tz k * oddGcd k) ∣ lcmDen k * b k) :
    (∀ k : Fin N,
      ((lcmDen k * a k) / (2 : Int) ^ tz k) / oddGcd k =
      (lcmDen k * a k) / ((2 : Int) ^ tz k * oddGcd k)) ∧
    (∀ k : Fin N,
      ((lcmDen k * b k) / (2 : Int) ^ tz k) / oddGcd k =
      (lcmDen k * b k) / ((2 : Int) ^ tz k * oddGcd k)) ∧
    ((fun k => ((lcmDen k * a k) / (2 : Int) ^ tz k) / oddGcd k) =
     (fun k => ((lcmDen k * b k) / (2 : Int) ^ tz k) / oddGcd k) ↔ a = b) ∧
    (VecLt (fun k => ((lcmDen k * a k) / (2 : Int) ^ tz k) / oddGcd k)
           (fun k => ((lcmDen k * b k) / (2 : Int) ^ tz k) / oddGcd k) ↔ VecLt a b) := by
  have hda_eq : ∀ k : Fin N,
      ((lcmDen k * a k) / (2 : Int) ^ tz k) / oddGcd k =
      (lcmDen k * a k) / ((2 : Int) ^ tz k * oddGcd k) :=
    fun k => dyadic_strip_and_odd_gcd_ediv (lcmDen k * a k) (oddGcd k) (tz k) (hodd k) (hda k)
  have hdb_eq : ∀ k : Fin N,
      ((lcmDen k * b k) / (2 : Int) ^ tz k) / oddGcd k =
      (lcmDen k * b k) / ((2 : Int) ^ tz k * oddGcd k) :=
    fun k => dyadic_strip_and_odd_gcd_ediv (lcmDen k * b k) (oddGcd k) (tz k) (hodd k) (hdb k)
  have hgcdPos : ∀ k : Fin N, 0 < (2 : Int) ^ tz k * oddGcd k :=
    fun k => Int.mul_pos (dyadic_shift_eq_mul_pow2 1 (tz k)).2 (hodd k)
  have ⟨heq, hlt⟩ := scale_div_gcd_preserves_order
    lcmDen (fun k => (2 : Int) ^ tz k * oddGcd k) hlcm hgcdPos a b hda hdb
  have hfa : (fun k => ((lcmDen k * a k) / (2 : Int) ^ tz k) / oddGcd k) =
             (fun k => (lcmDen k * a k) / ((2 : Int) ^ tz k * oddGcd k)) := funext hda_eq
  have hfb : (fun k => ((lcmDen k * b k) / (2 : Int) ^ tz k) / oddGcd k) =
             (fun k => (lcmDen k * b k) / ((2 : Int) ^ tz k * oddGcd k)) := funext hdb_eq
  refine ⟨hda_eq, hdb_eq, ?_, ?_⟩
  · rw [hfa, hfb]; exact heq
  · rw [hfa, hfb]; exact hlt

/-! ## 3. Baseline omission -/

private theorem vecEq_add_left_iff {N : Nat} (base da db : Fin N → Int) :
    (fun k => base k + da k) = (fun k => base k + db k) ↔ da = db := by
  constructor
  · intro h
    funext k
    exact Int.add_left_cancel (congrFun h k)
  · intro h
    rw [h]

private theorem vecLt_add_left_iff {N : Nat} (base da db : Fin N → Int) :
    VecLt (fun k => base k + da k) (fun k => base k + db k) ↔ VecLt da db := by
  constructor
  · rintro ⟨i, hi_eq, hi_lt⟩
    refine ⟨i, fun j hj => Int.add_left_cancel (hi_eq j hj), ?_⟩
    exact Int.lt_of_add_lt_add_left hi_lt
  · exact vecLt_add_left base

/-- Dropping constant baselines `base` preserves strict `LexLt` preference. -/
theorem baseline_omission_preserves_lex {N : Nat} (base : Fin N → Int)
    (da db : Fin N → Int) (sa sb : StatVec) :
    LexLt ⟨da, sa⟩ ⟨db, sb⟩ ↔
    LexLt ⟨fun k => base k + da k, sa⟩ ⟨fun k => base k + db k, sb⟩ := by
  simp only [LexLt, vecEq_add_left_iff, vecLt_add_left_iff]

/-- Dropping constant baselines `base` preserves weak `LexLe` preference. -/
theorem baseline_omission_preserves_lexLe {N : Nat} (base : Fin N → Int)
    (da db : Fin N → Int) (sa sb : StatVec) :
    LexLe ⟨da, sa⟩ ⟨db, sb⟩ ↔
    LexLe ⟨fun k => base k + da k, sa⟩ ⟨fun k => base k + db k, sb⟩ := by
  have hlt := baseline_omission_preserves_lex base da db sa sb
  constructor
  · rintro (h | h)
    · left
      have hm := congrArg LexKey.metrics h
      have hs := congrArg LexKey.stats h
      exact LexKey.ext (by dsimp at hm ⊢; rw [hm]) hs
    · exact Or.inr (hlt.mp h)
  · rintro (h | h)
    · left
      have hm := congrArg LexKey.metrics h
      have hs := congrArg LexKey.stats h
      exact LexKey.ext ((vecEq_add_left_iff base da db).mp hm) hs
    · exact Or.inr (hlt.mpr h)

/-! ## 4. Active-component compaction -/

private theorem strictMono_lt_reflect {M N : Nat} (keep : Fin M → Fin N)
    (hmono : ∀ i j : Fin M, i < j → keep i < keep j)
    {i j : Fin M} (h : keep i < keep j) : i < j := by
  by_cases hij : i < j
  · exact hij
  · by_cases hji : j < i
    · have hk := hmono j i hji
      omega
    · have heq : i = j := Fin.ext (by omega)
      subst heq
      omega

/-- Dropping constant (always-tied) or duplicate (matching an earlier kept)
    metric components via a strictly increasing embedding `keep : Fin M → Fin N`
    preserves equality and `VecLt`. Matches `exact_dp.rs::find_kept_exact_components`. -/
theorem compact_active_components_preserves_order {M N : Nat}
    (keep : Fin M → Fin N)
    (hmono : ∀ i j : Fin M, i < j → keep i < keep j)
    (a b : Fin N → Int)
    (hdrop : ∀ c : Fin N, (∀ i : Fin M, keep i ≠ c) →
      (a c = b c ∨ ∃ i : Fin M, keep i < c ∧ a c = a (keep i) ∧ b c = b (keep i))) :
    (a = b ↔ (fun i => a (keep i)) = (fun i => b (keep i))) ∧
    (VecLt a b ↔ VecLt (fun i => a (keep i)) (fun i => b (keep i))) := by
  constructor
  · constructor
    · intro h
      funext i
      exact congrFun h (keep i)
    · intro h
      funext c
      by_cases hmem : ∃ i : Fin M, keep i = c
      · obtain ⟨i, hi⟩ := hmem
        rw [← hi]
        exact congrFun h i
      · have hnot : ∀ i : Fin M, keep i ≠ c := fun i hi => hmem ⟨i, hi⟩
        rcases hdrop c hnot with heq | ⟨i, _, ha, hb⟩
        · exact heq
        · rw [ha, hb]
          exact congrFun h i
  · constructor
    · rintro ⟨c, hc_eq, hc_lt⟩
      have hmem : ∃ i : Fin M, keep i = c := by
        by_cases h : ∃ i : Fin M, keep i = c
        · exact h
        · exfalso
          have hnot : ∀ i : Fin M, keep i ≠ c := fun i hi => h ⟨i, hi⟩
          rcases hdrop c hnot with heq | ⟨i, hlt, ha, hb⟩
          · omega
          · have hprev := hc_eq (keep i) hlt
            omega
      obtain ⟨i, hi⟩ := hmem
      refine ⟨i, fun j hj => ?_, ?_⟩
      · have hklt : keep j < c := hi ▸ hmono j i hj
        exact hc_eq (keep j) hklt
      · simpa [hi] using hc_lt
    · rintro ⟨i, hi_eq, hi_lt⟩
      refine ⟨keep i, fun d hd => ?_, hi_lt⟩
      by_cases hmem : ∃ j : Fin M, keep j = d
      · obtain ⟨j, hj⟩ := hmem
        have hjlt : j < i := strictMono_lt_reflect keep hmono (hj.symm ▸ hd)
        rw [← hj]
        exact hi_eq j hjlt
      · have hnot : ∀ j : Fin M, keep j ≠ d := fun j hj => hmem ⟨j, hj⟩
        rcases hdrop d hnot with heq | ⟨j, hjlt, ha, hb⟩
        · exact heq
        · have hji : j < i := strictMono_lt_reflect keep hmono (Fin.lt_trans hjlt hd)
          rw [ha, hb]
          exact hi_eq j hji

/-- Corollary of `compact_active_components_preserves_order` for full `LexKey` strict preference. -/
theorem compact_active_components_preserves_lex {M N : Nat}
    (keep : Fin M → Fin N)
    (hmono : ∀ i j : Fin M, i < j → keep i < keep j)
    (a b : LexKey N)
    (hdrop : ∀ c : Fin N, (∀ i : Fin M, keep i ≠ c) →
      (a.metrics c = b.metrics c ∨
        ∃ i : Fin M, keep i < c ∧ a.metrics c = a.metrics (keep i) ∧ b.metrics c = b.metrics (keep i))) :
    LexLt a b ↔
    LexLt ⟨fun i => a.metrics (keep i), a.stats⟩
          ⟨fun i => b.metrics (keep i), b.stats⟩ := by
  have ⟨heq, hlt⟩ := compact_active_components_preserves_order keep hmono a.metrics b.metrics hdrop
  simp only [LexLt, heq, hlt]

/-- Corollary of `compact_active_components_preserves_order` for full `LexKey` weak preference. -/
theorem compact_active_components_preserves_lexLe {M N : Nat}
    (keep : Fin M → Fin N)
    (hmono : ∀ i j : Fin M, i < j → keep i < keep j)
    (a b : LexKey N)
    (hdrop : ∀ c : Fin N, (∀ i : Fin M, keep i ≠ c) →
      (a.metrics c = b.metrics c ∨
        ∃ i : Fin M, keep i < c ∧ a.metrics c = a.metrics (keep i) ∧ b.metrics c = b.metrics (keep i))) :
    LexLe a b ↔
    LexLe ⟨fun i => a.metrics (keep i), a.stats⟩
          ⟨fun i => b.metrics (keep i), b.stats⟩ := by
  have ⟨heq, _⟩ := compact_active_components_preserves_order keep hmono a.metrics b.metrics hdrop
  have hlt := compact_active_components_preserves_lex keep hmono a b hdrop
  constructor
  · rintro (h | h)
    · left
      have hm := congrArg LexKey.metrics h
      have hs := congrArg LexKey.stats h
      exact LexKey.ext (heq.mp hm) hs
    · exact Or.inr (hlt.mp h)
  · rintro (h | h)
    · left
      have hm := congrArg LexKey.metrics h
      have hs := congrArg LexKey.stats h
      exact LexKey.ext (heq.mpr hm) hs
    · exact Or.inr (hlt.mpr h)

/-! ## 5. Exact DP partial-sum overflow bounds -/

/-- Maximum absolute delta contribution of stat `i` across `0 .. caps i`. -/
def statMaxAbsDelta (caps : StatIdx → Nat) (delta : StatIdx → Nat → Int) (i : StatIdx) : Nat :=
  ((List.range (caps i + 1)).map (fun v => (delta i v).natAbs)).foldl max 0

/-- Conservative non-negative bound on the magnitude of any partial DP metric sum. -/
def dpBound (base : Int) (caps : StatIdx → Nat) (active : StatIdx → Bool)
    (delta : StatIdx → Nat → Int) : Int :=
  Int.ofNat (base.natAbs +
    ((List.finRange 5).map (fun i =>
      if active i then statMaxAbsDelta caps delta i else 0)).sum)

private theorem natAbs_delta_le_statMaxAbsDelta
    (caps : StatIdx → Nat) (delta : StatIdx → Nat → Int)
    (i : StatIdx) (v : Nat) (hv : v ≤ caps i) :
    (delta i v).natAbs ≤ statMaxAbsDelta caps delta i := by
  unfold statMaxAbsDelta
  apply le_foldl_max
  right
  exact List.mem_map.mpr ⟨v, List.mem_range.mpr (by omega), rfl⟩

/-- Any partial sum over a subset `S` of `active` stats with `vs i ≤ caps i`
    stays inside `[-M, M]` whenever `dpBound base caps active delta ≤ M`. -/
theorem partial_sum_within_bound (base M : Int)
    (caps : StatIdx → Nat) (active : StatIdx → Bool) (delta : StatIdx → Nat → Int)
    (S : StatIdx → Bool) (vs : StatIdx → Nat)
    (hsub : ∀ i : StatIdx, S i = true → active i = true)
    (hvs : ∀ i : StatIdx, S i = true → vs i ≤ caps i)
    (hbound : dpBound base caps active delta ≤ M) :
    -M ≤ base + ((List.finRange 5).map (fun i => if S i then delta i (vs i) else 0)).sum ∧
    base + ((List.finRange 5).map (fun i => if S i then delta i (vs i) else 0)).sum ≤ M := by
  let f : StatIdx → Int := fun i => if S i then delta i (vs i) else 0
  have hsum_abs : ((List.finRange 5).map f).sum.natAbs ≤
      ((List.finRange 5).map (fun i => (f i).natAbs)).sum :=
    listSumInt_natAbs_le (List.finRange 5) f
  have hterm_le : ∀ i ∈ List.finRange 5,
      (f i).natAbs ≤ (if active i then statMaxAbsDelta caps delta i else 0) := by
    intro i _
    by_cases hSi : S i = true
    · have hAi : active i = true := hsub i hSi
      simp only [f, hSi, hAi, ↓reduceIte]
      exact natAbs_delta_le_statMaxAbsDelta caps delta i (vs i) (hvs i hSi)
    · have hSf : S i = false := by
        cases h : S i
        · rfl
        · exact absurd h hSi
      simp only [f, hSf]
      exact Nat.zero_le _
  have hsum_le : ((List.finRange 5).map (fun i => (f i).natAbs)).sum ≤
      ((List.finRange 5).map (fun i =>
        if active i then statMaxAbsDelta caps delta i else 0)).sum :=
    listSumNat_le_of_forall_le (List.finRange 5) _ _ hterm_le
  have htot : (base + ((List.finRange 5).map f).sum).natAbs ≤
      base.natAbs + ((List.finRange 5).map (fun i =>
        if active i then statMaxAbsDelta caps delta i else 0)).sum := by
    have htri := Int.natAbs_add_le base ((List.finRange 5).map f).sum
    omega
  have htotInt :
      ((base + ((List.finRange 5).map (fun i => if S i then delta i (vs i) else 0)).sum).natAbs : Int) ≤ M := by
    have h1 : ((base + ((List.finRange 5).map f).sum).natAbs : Int) ≤
        dpBound base caps active delta :=
      Int.ofNat_le.mpr htot
    exact Int.le_trans h1 hbound
  omega

private theorem perm_sum_nat_eq {xs ys : List Nat} (h : List.Perm xs ys) :
    xs.sum = ys.sum := by
  induction h with
  | nil => rfl
  | cons x _ ih => simp [ih]
  | swap x y zs => simp [Nat.add_left_comm]
  | trans _ _ ih1 ih2 => exact ih1.trans ih2

/-- List-based variant of `partial_sum_within_bound` for any duplicate-free list
    `S : List StatIdx` of active stats. -/
theorem partial_sum_list_within_bound (base M : Int)
    (caps : StatIdx → Nat) (active : StatIdx → Bool) (delta : StatIdx → Nat → Int)
    (S : List StatIdx) (vs : StatIdx → Nat)
    (hnd : S.Nodup)
    (hsub : ∀ i ∈ S, active i = true)
    (hvs : ∀ i ∈ S, vs i ≤ caps i)
    (hbound : dpBound base caps active delta ≤ M) :
    -M ≤ base + (S.map (fun i => delta i (vs i))).sum ∧
    base + (S.map (fun i => delta i (vs i))).sum ≤ M := by
  have hsum_abs : (S.map (fun i => delta i (vs i))).sum.natAbs ≤
      (S.map (fun i => (delta i (vs i)).natAbs)).sum :=
    listSumInt_natAbs_le S (fun i => delta i (vs i))
  have hperm_le : (S.map (fun i => (delta i (vs i)).natAbs)).sum ≤
      ((List.finRange 5).map (fun i =>
        if active i then statMaxAbsDelta caps delta i else 0)).sum := by
    let g : StatIdx → Nat := fun i => if active i then statMaxAbsDelta caps delta i else 0
    have hstep1 : (S.map (fun i => (delta i (vs i)).natAbs)).sum ≤ (S.map g).sum :=
      listSumNat_le_of_forall_le S _ g (fun i hi => by
        have hAi := hsub i hi
        simp only [g, hAi, ↓reduceIte]
        exact natAbs_delta_le_statMaxAbsDelta caps delta i (vs i) (hvs i hi))
    have hstep2 : ∀ (xs : List StatIdx) (ys : List StatIdx),
        xs.Nodup → (∀ x ∈ xs, x ∈ ys) → (xs.map g).sum ≤ (ys.map g).sum := by
      intro xs
      induction xs with
      | nil =>
        intro ys _ _
        simp
      | cons x xs ih =>
        intro ys hnd' hmem
        have ⟨hx_notin, hxs_nd⟩ := List.nodup_cons.mp hnd'
        have hx_mem : x ∈ ys := hmem x (by simp)
        have hys_perm : List.Perm ys (x :: ys.erase x) := List.perm_cons_erase hx_mem
        have hxs_mem : ∀ z ∈ xs, z ∈ ys.erase x := by
          intro z hz
          have hzx : z ≠ x := fun h => hx_notin (h ▸ hz)
          exact (List.mem_erase_of_ne hzx).mpr (hmem z (by simp [hz]))
        have hsub_le := ih (ys.erase x) hxs_nd hxs_mem
        have hys_sum : (ys.map g).sum = g x + ((ys.erase x).map g).sum := by
          have hp := perm_sum_nat_eq (hys_perm.map g)
          simpa [List.map_cons, List.sum_cons] using hp
        simp only [List.map_cons, List.sum_cons]
        omega
    exact Nat.le_trans hstep1 (hstep2 S (List.finRange 5) hnd (fun i _ => List.mem_finRange i))
  have htot : (base + (S.map (fun i => delta i (vs i))).sum).natAbs ≤
      base.natAbs + ((List.finRange 5).map (fun i =>
        if active i then statMaxAbsDelta caps delta i else 0)).sum := by
    have htri := Int.natAbs_add_le base (S.map (fun i => delta i (vs i))).sum
    omega
  have htotInt : ((base + (S.map (fun i => delta i (vs i))).sum).natAbs : Int) ≤ M := by
    have h1 : ((base + (S.map (fun i => delta i (vs i))).sum).natAbs : Int) ≤
        dpBound base caps active delta :=
      Int.ofNat_le.mpr htot
    exact Int.le_trans h1 hbound
  omega

/-- Specialization of `partial_sum_within_bound` for the signed `i64` fast path. -/
theorem i64_fast_path_no_overflow (base : Int)
    (caps : StatIdx → Nat) (active : StatIdx → Bool) (delta : StatIdx → Nat → Int)
    (S : StatIdx → Bool) (vs : StatIdx → Nat)
    (hsub : ∀ i : StatIdx, S i = true → active i = true)
    (hvs : ∀ i : StatIdx, S i = true → vs i ≤ caps i)
    (hbound : dpBound base caps active delta ≤ (2 : Int) ^ 63 - 1) :
    -((2 : Int) ^ 63) ≤
      base + ((List.finRange 5).map (fun i => if S i then delta i (vs i) else 0)).sum ∧
    base + ((List.finRange 5).map (fun i => if S i then delta i (vs i) else 0)).sum ≤
      (2 : Int) ^ 63 - 1 := by
  have ⟨hlo, hhi⟩ := partial_sum_within_bound base ((2 : Int) ^ 63 - 1)
    caps active delta S vs hsub hvs hbound
  exact ⟨by omega, hhi⟩

/-- Specialization of `partial_sum_within_bound` for the signed `i128` fast path. -/
theorem i128_fast_path_no_overflow (base : Int)
    (caps : StatIdx → Nat) (active : StatIdx → Bool) (delta : StatIdx → Nat → Int)
    (S : StatIdx → Bool) (vs : StatIdx → Nat)
    (hsub : ∀ i : StatIdx, S i = true → active i = true)
    (hvs : ∀ i : StatIdx, S i = true → vs i ≤ caps i)
    (hbound : dpBound base caps active delta ≤ (2 : Int) ^ 127 - 1) :
    -((2 : Int) ^ 127) ≤
      base + ((List.finRange 5).map (fun i => if S i then delta i (vs i) else 0)).sum ∧
    base + ((List.finRange 5).map (fun i => if S i then delta i (vs i) else 0)).sum ≤
      (2 : Int) ^ 127 - 1 := by
  have ⟨hlo, hhi⟩ := partial_sum_within_bound base ((2 : Int) ^ 127 - 1)
    caps active delta S vs hsub hvs hbound
  exact ⟨by omega, hhi⟩

private theorem listSumInt_natAbs_lt_mul_bound (terms : List Int) (B : Nat)
    (hlen : terms.length ≤ 32) (hpos : 0 < B)
    (hterms : ∀ t ∈ terms, t.natAbs < B) :
    terms.sum.natAbs < 32 * B := by
  have hsum : ∀ xs : List Int, (∀ t ∈ xs, t.natAbs < B) →
      xs.sum.natAbs ≤ xs.length * (B - 1) := by
    intro xs
    induction xs with
    | nil =>
      intro _
      simp
    | cons x xs ih =>
      intro hxs
      have hx : x.natAbs ≤ B - 1 := by
        have := hxs x (by simp)
        omega
      have hrest := ih (fun t ht => hxs t (by simp [ht]))
      have htri := Int.natAbs_add_le x xs.sum
      simp only [List.sum_cons, List.length_cons]
      rw [Nat.add_mul, Nat.one_mul]
      omega
  have h1 := hsum terms hterms
  have h2 : terms.length * (B - 1) ≤ 32 * (B - 1) := Nat.mul_le_mul_right (B - 1) hlen
  have h3 : 32 * (B - 1) < 32 * B := Nat.mul_lt_mul_of_pos_left (by omega) (by decide : 0 < 32)
  omega

/-- Narrow signed 256-bit accumulator bound: summing at most 32 integers each with
    `natAbs < 2^250` stays strictly inside `(-2^255, 2^255)`, hence inside
    `[-2^255, 2^255)`. -/
theorem i256_narrow_no_overflow (terms : List Int)
    (hlen : terms.length ≤ 32)
    (hterms : ∀ t ∈ terms, t.natAbs < 2 ^ 250) :
    -((2 : Int) ^ 255) ≤ terms.sum ∧ terms.sum < (2 : Int) ^ 255 := by
  have hBpos : 0 < 2 ^ 250 := Nat.pow_pos (by decide : 0 < 2)
  have hlt_mul : terms.sum.natAbs < 32 * 2 ^ 250 :=
    listSumInt_natAbs_lt_mul_bound terms (2 ^ 250) hlen hBpos hterms
  have hpow_nat : 32 * 2 ^ 250 = 2 ^ 255 := by
    change 2 ^ 5 * 2 ^ 250 = 2 ^ 255
    rw [← Nat.pow_add]
  have hlt_nat : terms.sum.natAbs < 2 ^ 255 := by
    rw [← hpow_nat]
    exact hlt_mul
  have hpow_int : (2 : Int) ^ 255 = ((2 ^ 255 : Nat) : Int) := by
    have h := (dyadic_shift_eq_mul_pow2 1 255).1
    rw [Int.one_mul, Int.one_mul] at h
    exact h
  rw [hpow_int]
  omega

end EldenRingOpt
