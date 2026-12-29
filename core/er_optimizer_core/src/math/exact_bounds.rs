//! Exact fixed-point upper bounds and budget-aware Upper Concave Hull (UCH) bounds.
//!
//! Every bound in this module rounds strictly toward `+infinity` using checked integer
//! arithmetic (zero floating-point multiplication, zero downward rounding). Strict
//! comparisons against an `ExactRational` cutoff (`bound < cutoff`) never prune ties.

use std::cmp::Ordering;

use num_bigint::{BigInt, BigUint};
use num_integer::Integer;
use num_traits::{One, Signed, Zero};

#[cfg(test)]
use crate::math::ScalarAowRoute;
use crate::math::ScalarRouteRef;
use crate::math::correction::{Correction, SkillTerm};
use crate::math::exact::rational;
use crate::math::exact_value::ExactRational;
use crate::model::{
    AowAttackRow, COMBAT_STAT_COUNT, DAMAGE_TYPE_COUNT, DamageType, GameData, MAX_STAT_VALUE,
    Weapon, exact_ceil_scaled_i128, f32_ceil_scaled_u64,
};

/// Scale for pre-multiplied coefficients inside UCH (`2^24`).
pub(crate) const UCH_COEFF_SHIFT: u32 = 24;
/// Scale for curve ceiling entries stored in `CalcCurveMeta::ceil_q32` (`2^32`).
pub(crate) const CURVE_SHIFT: u32 = 32;
/// Combined fixed-point scale for UCH values (`UCH_COEFF_SHIFT + CURVE_SHIFT = 56`).
pub(crate) const UCH_SHIFT: u32 = UCH_COEFF_SHIFT + CURVE_SHIFT;

/// Scale for base components in the fast AoW route box bound (`2^24`).
const BOX_BASE_SHIFT: u32 = 24;
/// Scale for factor coefficients in the fast AoW route box bound (`2^24`).
const BOX_COEFF_SHIFT: u32 = 24;
/// Scale for scaling factors in the fast AoW route box bound (`2^56`).
const BOX_FACTOR_SHIFT: u32 = BOX_COEFF_SHIFT + CURVE_SHIFT;
/// Output scale for the fast AoW route box bound (`2^48`).
pub(crate) const BOX_OUTPUT_SHIFT: u32 = 48;
/// Scale used when multiplying a scaled bound by a non-dyadic `world_multiplier` (`2^24`).
const MULT_SHIFT: u32 = 24;

/// A nonnegative fixed-point upper bound representing `value / 2^shift`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScaledBound {
    pub(crate) value: u128,
    pub(crate) shift: u32,
}

impl ScaledBound {
    pub(crate) const ZERO: Self = Self { value: 0, shift: 0 };

    #[inline]
    pub(crate) fn new(value: u128, shift: u32) -> Self {
        Self { value, shift }
    }

    #[inline]
    pub(crate) fn lt_exact(self, cutoff: &ExactRational) -> bool {
        scaled_u128_lt_exact(self.value, self.shift, cutoff)
    }

    pub(crate) fn to_exact(self) -> ExactRational {
        scaled_bound_to_exact(self.value, self.shift)
    }

    pub(crate) fn with_mult_lt_cutoff(
        self,
        world_mult: &ExactRational,
        cutoff: &ExactRational,
    ) -> bool {
        scaled_u128_mul_exact_lt_exact(self.value, self.shift, world_mult, cutoff)
    }
}

/// Optional first-hit and full-sequence scaled bounds from `fast_scalar_route_box_bound`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScaledRouteBound {
    pub(crate) first_hit: Option<ScaledBound>,
    pub(crate) full_sequence: Option<ScaledBound>,
}

/// Reusable integer cache for `fast_scalar_route_box_bound` across hits, Ashes, and upgrades
/// of one weapon over fixed stat bounds.
#[derive(Default)]
pub(crate) struct FastRouteBoundCache {
    /// Outer `Option`: computed; inner `Option`: representable in `u64` with valid curve data.
    curve_max_q32: [[Option<Option<u64>>; COMBAT_STAT_COUNT]; DAMAGE_TYPE_COUNT],
    upgrades: Vec<(u8, [Option<FastSkillWeaponTerms>; DAMAGE_TYPE_COUNT])>,
}

#[derive(Clone, Debug)]
struct FastSkillWeaponTerms {
    /// `ceil(2^24 * weapon.base[d] * reinforce.damage_mult[d] / 100)`.
    w_div100_q24: Option<u128>,
    /// `ceil(2^24 * reinforce.base_attack_mult)`.
    base_attack_mult_q24: Option<u64>,
    /// `ceil(2^56 * (1 + sum_i coeff_i * max_curve_i))` for the weapon's own correction record.
    factor_q56: Option<i128>,
    /// Cached `ceil(2^56 * (1 + bonus))` per override table id.
    override_factors_q56: Vec<(usize, Option<i128>)>,
    /// Whether `correction.ar_coefficients` & curve lookups succeeded for every stat.
    record_valid: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HullSeg {
    dx: u8,
    dy: i128,
}

#[inline]
pub(crate) fn ceil_shr_u128(value: u128, shift: u32) -> u128 {
    if shift == 0 {
        return value;
    }
    if shift >= 128 {
        return u128::from(value != 0);
    }
    let mask = (1_u128 << shift) - 1;
    (value >> shift) + u128::from((value & mask) != 0)
}

/// Bit-exact `ceil(value * 2^shift)` as `u128` for finite nonnegative `f32`.
fn f32_ceil_scaled_u128(value: f32, shift: u32) -> Option<u128> {
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let bits = value.to_bits();
    let exp_bits = (bits >> 23) & 0xff;
    let frac = bits & 0x007f_ffff;
    let (mantissa, exp): (u128, i32) = if exp_bits == 0 {
        if frac == 0 {
            return Some(0);
        }
        (u128::from(frac), -149)
    } else {
        (u128::from(frac | (1 << 23)), exp_bits as i32 - 150)
    };
    let total_exp = i64::from(exp) + i64::from(shift);
    if total_exp >= 0 {
        if total_exp >= 128 {
            return None;
        }
        let sh = total_exp as u32;
        if mantissa <= u128::MAX >> sh {
            Some(mantissa << sh)
        } else {
            None
        }
    } else {
        let rshift = (-total_exp) as u64;
        if rshift >= 24 {
            Some(1)
        } else {
            Some(ceil_shr_u128(mantissa, rshift as u32))
        }
    }
}

/// Exact 128x128 -> 256-bit unsigned product returning `(hi, lo)`.
#[inline]
fn mul_u128_to_u256(a: u128, b: u128) -> (u128, u128) {
    let a_lo = a as u64 as u128;
    let a_hi = a >> 64;
    let b_lo = b as u64 as u128;
    let b_hi = b >> 64;

    let p0 = a_lo * b_lo;
    let p1 = a_lo * b_hi;
    let p2 = a_hi * b_lo;
    let p3 = a_hi * b_hi;

    let mid = (p0 >> 64) + (p1 as u64 as u128) + (p2 as u64 as u128);
    let lo = (p0 as u64 as u128) | (mid << 64);
    let hi = p3 + (p1 >> 64) + (p2 >> 64) + (mid >> 64);
    (hi, lo)
}

/// Zero-allocation exact strict comparison: `bound / 2^shift < cutoff` for `Small` cutoffs.
/// Never prunes ties: returns `false` when `bound / 2^shift >= cutoff`.
pub(crate) fn scaled_u128_lt_exact(bound: u128, shift: u32, cutoff: &ExactRational) -> bool {
    if let Some(ratio) = cutoff.small() {
        let cn = *ratio.numer();
        let cd = *ratio.denom();
        if cn <= 0 {
            return false;
        }
        let cn_u = cn as u128;
        let cd_u = cd as u128;

        // Fast dyadic path (common in exact-v3 when denominators are powers of two).
        if cd_u.is_power_of_two() {
            let tz = cd_u.trailing_zeros();
            if tz >= shift {
                let ls = tz - shift;
                return if ls < 128 && bound <= (u128::MAX >> ls) {
                    (bound << ls) < cn_u
                } else {
                    false
                };
            }
            let rs = shift - tz;
            return if rs < 128 && cn_u <= (u128::MAX >> rs) {
                bound < (cn_u << rs)
            } else {
                true
            };
        }

        // General exact u256 comparison: `bound * cd_u < cn_u * 2^shift`.
        let lhs = mul_u128_to_u256(bound, cd_u);
        let rhs = if shift < 128 {
            let rhs_lo = cn_u << shift;
            let rhs_hi = if shift == 0 { 0 } else { cn_u >> (128 - shift) };
            (rhs_hi, rhs_lo)
        } else if shift >= 256 {
            return true;
        } else {
            let s = shift - 128;
            if s > 0 && (cn_u >> (128 - s)) != 0 {
                return true;
            }
            (cn_u << s, 0)
        };
        return lhs < rhs;
    }

    let big = cutoff.to_big();
    if !big.is_positive() {
        return false;
    }
    let lhs = BigUint::from(bound) * big.denom().magnitude();
    let rhs = big.numer().magnitude() << (shift as usize);
    lhs < rhs
}

/// Converts `bound / 2^shift` into an exact `ExactRational`.
pub(crate) fn scaled_bound_to_exact(bound: u128, shift: u32) -> ExactRational {
    if bound == 0 {
        return ExactRational::zero();
    }
    let tz = bound.trailing_zeros();
    let reduced = bound >> tz;
    let exp = i64::from(tz) - i64::from(shift);
    if reduced <= i128::MAX as u128 && exp >= i64::from(i16::MIN) && exp <= i64::from(i16::MAX) {
        return ExactRational::from_scaled_i128(reduced as i128, exp as i16);
    }
    if exp >= 0 {
        ExactRational::from_integer(BigInt::from(reduced) << (exp as usize))
    } else {
        let num = BigInt::from(reduced);
        let den = BigInt::one() << ((-exp) as usize);
        ExactRational::from(num_rational::BigRational::new(num, den))
    }
}

/// Checks `(bound / 2^shift) * world_mult < cutoff` with zero downward rounding.
fn scaled_u128_mul_exact_lt_exact(
    bound: u128,
    shift: u32,
    world_mult: &ExactRational,
    cutoff: &ExactRational,
) -> bool {
    if world_mult.is_zero() {
        return *cutoff > ExactRational::zero();
    }
    if world_mult.is_one() {
        return scaled_u128_lt_exact(bound, shift, cutoff);
    }
    if let Some(m) = world_mult.small() {
        let mn = *m.numer();
        let md = *m.denom();
        if mn < 0 {
            return false;
        }
        let mn_u = mn as u128;
        let md_u = md as u128;
        if md_u.is_power_of_two()
            && let Some(prod) = bound.checked_mul(mn_u)
            && let Some(new_shift) = shift.checked_add(md_u.trailing_zeros())
        {
            return scaled_u128_lt_exact(prod, new_shift, cutoff);
        }
        if let Some(m_ceil) = exact_ceil_scaled_i128(world_mult, MULT_SHIFT)
            && m_ceil >= 0
            && let Some(prod) = bound.checked_mul(m_ceil as u128)
            && let Some(new_shift) = shift.checked_add(MULT_SHIFT)
            && scaled_u128_lt_exact(prod, new_shift, cutoff)
        {
            return true;
        }
    }
    scaled_bound_to_exact(bound, shift) * world_mult < *cutoff
}

/// Checks `(base_bound + buff) * world_mult < cutoff` with zero downward rounding.
/// Never prunes exact ties.
pub(crate) fn scaled_ar_with_buff_lt_cutoff(
    base_bound: ScaledBound,
    buff: &ExactRational,
    world_mult: &ExactRational,
    cutoff: &ExactRational,
) -> bool {
    if let Some(buff_ceil) = exact_ceil_scaled_i128(buff, base_bound.shift)
        && buff_ceil >= 0
        && let Some(total) = base_bound.value.checked_add(buff_ceil as u128)
    {
        return scaled_u128_mul_exact_lt_exact(total, base_bound.shift, world_mult, cutoff);
    }
    (base_bound.to_exact() + buff) * world_mult < *cutoff
}

/// Exact slope comparison: returns `Some(cmp(a.dy / a.dx, b.dy / b.dx))` with `dx >= 1`.
#[inline]
fn cmp_hull_slope(a: HullSeg, b: HullSeg) -> Option<Ordering> {
    let lhs = a.dy.checked_mul(i128::from(b.dx))?;
    let rhs = b.dy.checked_mul(i128::from(a.dx))?;
    Some(lhs.cmp(&rhs))
}

/// Builds Andrew's Upper Concave Hull on `(v, values[v] - values[0])` for `v in 0..=max_v`
/// and appends its segments `(dx, dy)` to `out[out_len..]`.
fn push_upper_hull_segments(
    values: &[i128],
    max_v: usize,
    out: &mut [HullSeg; COMBAT_STAT_COUNT * 99],
    out_len: &mut usize,
) -> Option<()> {
    if max_v == 0 {
        return Some(());
    }
    let y0 = values[0];
    let mut hull = [(0_u8, 0_i128); 100];
    let mut hlen = 0_usize;
    for (v, &value_v) in values.iter().enumerate().take(max_v + 1) {
        let cy = value_v.checked_sub(y0)?;
        while hlen >= 2 {
            let (ax, ay) = hull[hlen - 2];
            let (bx, by) = hull[hlen - 1];
            let dx_ab = i128::from(bx - ax);
            let dx_ac = i128::from((v as u8) - ax);
            let lhs = dx_ab.checked_mul(cy.checked_sub(ay)?)?;
            let rhs = dx_ac.checked_mul(by.checked_sub(ay)?)?;
            if lhs >= rhs {
                hlen -= 1;
            } else {
                break;
            }
        }
        hull[hlen] = (v as u8, cy);
        hlen += 1;
    }
    for i in 1..hlen {
        let (px, py) = hull[i - 1];
        let (qx, qy) = hull[i];
        out[*out_len] = HullSeg {
            dx: qx - px,
            dy: qy.checked_sub(py)?,
        };
        *out_len += 1;
    }
    Some(())
}

/// Sorts segments descending by exact slope `dy / dx` and greedily spends `[p_min, p_max]`.
/// Returns total gain over `B_0` in the same fixed-point scale, or `None` on overflow or
/// infeasible budget (`sum dx < p_min`).
fn greedy_hull_gain(segs: &mut [HullSeg], p_min: usize, p_max: usize) -> Option<i128> {
    if p_min > p_max {
        return None;
    }
    if p_max == 0 {
        return (p_min == 0).then_some(0);
    }
    // Check overflow once before sorting so comparator can stay infallible and fast.
    let max_dx = segs.iter().map(|s| i128::from(s.dx)).max().unwrap_or(0);
    if !segs.iter().all(|s| s.dy.checked_mul(max_dx).is_some()) {
        return None;
    }
    if segs.len() <= 16 {
        for i in 1..segs.len() {
            let mut j = i;
            while j > 0
                && segs[j].dy * i128::from(segs[j - 1].dx) > segs[j - 1].dy * i128::from(segs[j].dx)
            {
                segs.swap(j - 1, j);
                j -= 1;
            }
        }
    } else {
        segs.sort_by(|&a, &b| {
            let lhs = b.dy * i128::from(a.dx);
            let rhs = a.dy * i128::from(b.dx);
            lhs.cmp(&rhs)
        });
    }

    let mut spent = 0_usize;
    let mut gain = 0_i128;
    for seg in segs.iter() {
        if spent >= p_max {
            break;
        }
        if spent >= p_min && seg.dy <= 0 {
            break;
        }
        let dx = usize::from(seg.dx);
        let remaining = if seg.dy <= 0 {
            p_min - spent
        } else {
            p_max - spent
        };
        if dx <= remaining {
            gain = gain.checked_add(seg.dy)?;
            spent += dx;
        } else {
            let take = remaining;
            let num = seg.dy.checked_mul(take as i128)?;
            let frac = Integer::div_ceil(&num, &(dx as i128));
            gain = gain.checked_add(frac)?;
            spent += take;
            break;
        }
    }
    if spent < p_min {
        return None;
    }
    Some(gain)
}

#[inline]
fn scaled_i128_to_bound(total: i128, shift: u32) -> ScaledBound {
    if total <= 0 {
        ScaledBound::ZERO
    } else {
        ScaledBound::new(total as u128, shift)
    }
}

#[inline]
fn exact_is_negative(value: &ExactRational) -> bool {
    *value < ExactRational::zero()
}

/// Computes `ceil(2^shift * weapon_base_d * dmg_mult_d / 100)`.
fn weapon_base_div100_ceil(
    weapon: &Weapon,
    damage_idx: usize,
    damage_mult: f32,
    shift: u32,
) -> Option<u128> {
    if weapon.base[damage_idx] < 0.0
        || !weapon.base[damage_idx].is_finite()
        || damage_mult < 0.0
        || !damage_mult.is_finite()
    {
        return None;
    }
    let base = rational(weapon.base[damage_idx], "weapon base").ok()?;
    let mult = rational(damage_mult, "reinforce damage multiplier").ok()?;
    if base.is_zero() || mult.is_zero() {
        return Some(0);
    }
    let val = base * mult / ExactRational::from_integer(100.into());
    exact_ceil_scaled_i128(&val, shift).and_then(|v| u128::try_from(v).ok())
}

/// Computes `ceil(2^BOX_BASE_SHIFT * skill_actual_base)` for a non-fixed-damage row.
fn fast_hit_actual_base_q24(
    terms: &FastSkillWeaponTerms,
    weapon: &Weapon,
    row: &AowAttackRow,
    damage_idx: usize,
) -> Option<u128> {
    let mv_f = row.motion_values[damage_idx];
    let w_component = if mv_f == 0.0 {
        0_u128
    } else {
        let w_div100 = terms.w_div100_q24?;
        if w_div100 == 0 {
            0_u128
        } else {
            let mv_q24 = f32_ceil_scaled_u64(mv_f, BOX_BASE_SHIFT)?;
            ceil_shr_u128(w_div100.checked_mul(u128::from(mv_q24))?, BOX_BASE_SHIFT)
        }
    };
    let fixed_component = if row.uses_fixed_attack_base() {
        let ab_f = row.attack_base[damage_idx];
        if ab_f == 0.0 {
            0_u128
        } else {
            let ab_q24 = f32_ceil_scaled_u64(ab_f, BOX_BASE_SHIFT)?;
            let bam_q24 = terms.base_attack_mult_q24?;
            if bam_q24 == 0 {
                0_u128
            } else {
                ceil_shr_u128(
                    u128::from(ab_q24).checked_mul(u128::from(bam_q24))?,
                    BOX_BASE_SHIFT,
                )
            }
        }
    } else {
        0_u128
    };
    let mut base_q24 = w_component.checked_add(fixed_component)?;
    if base_q24 > 0 && row.is_throw_attack && weapon.critical_damage_percent != 100 {
        base_q24 = base_q24
            .checked_mul(u128::from(weapon.critical_damage_percent))?
            .div_ceil(100);
    }
    Some(base_q24)
}

/// Computes `ceil(2^BOX_OUTPUT_SHIFT * buff_attack_power * weapon_buff_mv / 100)`.
fn fast_buff_damage_q(buff_ap: f32, buff_mv: f32, out_shift: u32) -> Option<u128> {
    if !buff_ap.is_finite() || buff_ap < 0.0 || !buff_mv.is_finite() || buff_mv < 0.0 {
        return None;
    }
    if buff_ap == 0.0 || buff_mv == 0.0 {
        return Some(0);
    }
    let half = out_shift / 2;
    let rem = out_shift - half;
    let ap_q = f32_ceil_scaled_u64(buff_ap, half)?;
    let mv_q = f32_ceil_scaled_u64(buff_mv, rem)?;
    Some(
        u128::from(ap_q)
            .checked_mul(u128::from(mv_q))?
            .div_ceil(100),
    )
}

fn cached_curve_max_q32(
    curve_max_q32: &mut [[Option<Option<u64>>; COMBAT_STAT_COUNT]; DAMAGE_TYPE_COUNT],
    data: &GameData,
    curve_id: usize,
    damage_idx: usize,
    stat_idx: usize,
    lo: u16,
    hi: u16,
) -> Option<u64> {
    if let Some(entry) = curve_max_q32[damage_idx][stat_idx] {
        return entry;
    }
    let value = data.calc_curve_max_ceil_q32(curve_id, lo, hi);
    curve_max_q32[damage_idx][stat_idx] = Some(value);
    value
}

fn compute_ar_factor_q56(
    correction: &Correction<'_>,
    damage_idx: usize,
    curve_max_q32: &[u64; COMBAT_STAT_COUNT],
) -> Option<i128> {
    let mut bonus = 0_i128;
    for (stat_idx, &gamma_q32) in curve_max_q32.iter().enumerate() {
        let Some(coeff) = correction.ar_coefficient(stat_idx, damage_idx).ok()? else {
            continue;
        };
        if exact_is_negative(&coeff) {
            return None;
        }
        let coeff_q24 = exact_ceil_scaled_i128(&coeff, BOX_COEFF_SHIFT)?;
        if coeff_q24 < 0 {
            return None;
        }
        let term = coeff_q24.checked_mul(i128::from(gamma_q32))?;
        bonus = bonus.checked_add(term)?;
    }
    (1_i128 << BOX_FACTOR_SHIFT).checked_add(bonus)
}

/// Extracts exact `(offset, coeff)` from `SkillTerm` without exposing its private fields:
/// `offset = influence - 1`, `coeff = scaling * scaling_mult * influence`.
#[inline]
fn skill_term_parts(term: &SkillTerm) -> (ExactRational, ExactRational) {
    let offset = term.value(&ExactRational::zero());
    let coeff = term.value(&ExactRational::one()) - &offset;
    (offset, coeff)
}

fn compute_override_factor_q56(
    correction: &Correction<'_>,
    override_id: usize,
    row: &AowAttackRow,
    data: &GameData,
    damage_idx: usize,
    curve_max_q32: &[u64; COMBAT_STAT_COUNT],
) -> Option<i128> {
    let over = correction.overriding(override_id, row, data).ok()?;
    let minus_one = ExactRational::zero() - ExactRational::one();
    let mut total = 0_i128;
    let mut min_neg: Option<i128> = None;
    for (stat_idx, &gamma_q32) in curve_max_q32.iter().enumerate() {
        let Some(term) = over.skill_term(stat_idx, damage_idx).ok()? else {
            continue;
        };
        let (offset_exact, coeff) = skill_term_parts(&term);
        if offset_exact < minus_one || exact_is_negative(&coeff) {
            return None;
        }
        let coeff_q24 = exact_ceil_scaled_i128(&coeff, BOX_COEFF_SHIFT)?;
        if coeff_q24 < 0 {
            return None;
        }
        let offset_q56 = exact_ceil_scaled_i128(&offset_exact, BOX_FACTOR_SHIFT)?;
        let t_ceil = offset_q56.checked_add(coeff_q24.checked_mul(i128::from(gamma_q32))?)?;
        if t_ceil < 0 {
            min_neg = Some(match min_neg {
                Some(prev) => prev.min(t_ceil),
                None => t_ceil,
            });
        }
        total = total.checked_add(t_ceil)?;
    }
    let bonus = min_neg.unwrap_or(total);
    (1_i128 << BOX_FACTOR_SHIFT).checked_add(bonus)
}

/// Fast zero-allocation integer box upper bound for AoW routes.
///
/// Guaranteed sound (`>= exact_scalar_route_upper_bound`) when it returns `Some`.
/// Returns `None` on overflow, negative/non-finite coefficients, or missing table entries,
/// allowing callers to fall back to `exact_scalar_route_upper_bound`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn fast_scalar_route_box_bound<'r, 'd: 'r>(
    weapon: &Weapon,
    upgrade: u8,
    route: impl Into<ScalarRouteRef<'r, 'd>>,
    data: &GameData,
    raw_mins: [u16; COMBAT_STAT_COUNT],
    raw_maxs: [u16; COMBAT_STAT_COUNT],
    eff_str_min: u16,
    eff_str_max: u16,
    two_handing_bonus: bool,
    world_multiplier: f32,
    need_first: bool,
    need_full: bool,
    cache: &mut FastRouteBoundCache,
) -> Option<ScaledRouteBound> {
    let route = route.into();
    if !world_multiplier.is_finite() || world_multiplier < 0.0 {
        return None;
    }
    if !need_first && !need_full {
        return Some(ScaledRouteBound {
            first_hit: None,
            full_sequence: None,
        });
    }
    let mut mins = raw_mins;
    let mut maxs = raw_maxs;
    if two_handing_bonus {
        mins[0] = raw_mins[0].min(eff_str_min);
        maxs[0] = raw_maxs[0].max(eff_str_max);
    }
    for i in 0..COMBAT_STAT_COUNT {
        if mins[i] > maxs[i] {
            return None;
        }
    }

    let mut first_hit_q48 = 0_u128;
    let mut full_seq_q48 = 0_u128;
    let wm_is_zero = world_multiplier == 0.0;
    let wm_is_one = world_multiplier == 1.0;

    let FastRouteBoundCache {
        curve_max_q32,
        upgrades,
    } = cache;

    let upgrade_idx = match upgrades.iter().position(|(cached, _)| *cached == upgrade) {
        Some(idx) => idx,
        None => {
            upgrades.push((upgrade, std::array::from_fn(|_| None)));
            upgrades.len() - 1
        }
    };

    for hit in route.iter_hits() {
        let mut hit_q48 = 0_u128;
        for damage_type in DamageType::ALL {
            let damage_idx = damage_type.as_index();
            let slot = &mut upgrades[upgrade_idx].1[damage_idx];
            if slot.is_none() {
                let correction = Correction::resolve(weapon, upgrade, data).ok()?;
                let reinforce = correction.reinforce;
                let w_div100_q24 = weapon_base_div100_ceil(
                    weapon,
                    damage_idx,
                    reinforce.damage_mult[damage_idx],
                    BOX_BASE_SHIFT,
                );
                let base_attack_mult_q24 =
                    f32_ceil_scaled_u64(reinforce.base_attack_mult, BOX_BASE_SHIFT);
                let record_valid = (0..COMBAT_STAT_COUNT)
                    .all(|s| correction.ar_coefficient(s, damage_idx).is_ok());
                *slot = Some(FastSkillWeaponTerms {
                    w_div100_q24,
                    base_attack_mult_q24,
                    factor_q56: None,
                    override_factors_q56: Vec::new(),
                    record_valid,
                });
            }
            let terms = slot.as_mut().expect("just initialized");
            if !terms.record_valid {
                return None;
            }

            let dmg_q48 = if hit.row.has_fixed_damage(&data.profile_id) {
                f32_ceil_scaled_u128(hit.row.attack_base[damage_idx], BOX_OUTPUT_SHIFT)?
            } else {
                let base_q24 = fast_hit_actual_base_q24(terms, weapon, hit.row, damage_idx)?;
                if base_q24 == 0 {
                    0_u128
                } else {
                    let curve_id = weapon.damage_curve_ids[damage_idx];
                    let mut curve_max = [0_u64; COMBAT_STAT_COUNT];
                    for (stat_idx, dst) in curve_max.iter_mut().enumerate() {
                        *dst = cached_curve_max_q32(
                            curve_max_q32,
                            data,
                            curve_id,
                            damage_idx,
                            stat_idx,
                            mins[stat_idx],
                            maxs[stat_idx],
                        )?;
                    }
                    let factor_q56 = if let Some(override_id) =
                        hit.row.overwrite_attack_element_correct_id
                    {
                        if let Some((_, cached)) = terms
                            .override_factors_q56
                            .iter()
                            .find(|(id, _)| *id == override_id)
                        {
                            (*cached)?
                        } else {
                            let correction = Correction::resolve(weapon, upgrade, data).ok()?;
                            let computed = compute_override_factor_q56(
                                &correction,
                                override_id,
                                hit.row,
                                data,
                                damage_idx,
                                &curve_max,
                            );
                            terms.override_factors_q56.push((override_id, computed));
                            computed?
                        }
                    } else if let Some(cached) = terms.factor_q56 {
                        cached
                    } else {
                        let correction = Correction::resolve(weapon, upgrade, data).ok()?;
                        let computed = compute_ar_factor_q56(&correction, damage_idx, &curve_max);
                        terms.factor_q56 = computed;
                        computed?
                    };
                    if factor_q56 <= 0 {
                        0_u128
                    } else {
                        let prod_q80 = base_q24.checked_mul(factor_q56 as u128)?;
                        ceil_shr_u128(
                            prod_q80,
                            BOX_BASE_SHIFT + BOX_FACTOR_SHIFT - BOX_OUTPUT_SHIFT,
                        )
                    }
                }
            };
            hit_q48 = hit_q48.checked_add(dmg_q48)?;

            if hit.buff_active {
                let buff_q48 = fast_buff_damage_q(
                    hit.buff_attack_power[damage_idx],
                    hit.row.weapon_buff_mv,
                    BOX_OUTPUT_SHIFT,
                )?;
                hit_q48 = hit_q48.checked_add(buff_q48)?;
            }
        }
        if need_first && hit_q48 > first_hit_q48 {
            first_hit_q48 = hit_q48;
        }
        if need_full {
            full_seq_q48 = full_seq_q48.checked_add(hit_q48)?;
        }
    }

    let scale_world = |val_q48: u128| -> Option<ScaledBound> {
        if wm_is_zero || val_q48 == 0 {
            return Some(ScaledBound::ZERO);
        }
        if wm_is_one {
            return Some(ScaledBound::new(val_q48, BOX_OUTPUT_SHIFT));
        }
        let wm_q24 = f32_ceil_scaled_u64(world_multiplier, MULT_SHIFT)?;
        let prod = val_q48.checked_mul(u128::from(wm_q24))?;
        Some(ScaledBound::new(
            ceil_shr_u128(prod, MULT_SHIFT),
            BOX_OUTPUT_SHIFT,
        ))
    };

    Some(ScaledRouteBound {
        first_hit: if need_first {
            Some(scale_world(first_hit_q48)?)
        } else {
            None
        },
        full_sequence: if need_full {
            Some(scale_world(full_seq_q48)?)
        } else {
            None
        },
    })
}

/// Budget-aware Upper Concave Hull (UCH) pre-buff, pre-multiplier exact upper bound for weapon
/// AR (total or physical-only).
///
/// `caps[i]` is the maximum spendable increment above `mins[i]` (so stat `i` ranges over
/// `mins[i]..=mins[i] + caps[i]`). Total spent points satisfy `p_min <= sum_i v_i <= p_max`.
/// Returns `None` on overflow, invalid curves/coefficients, or infeasible budget.
#[allow(clippy::too_many_arguments)]
pub(crate) fn uch_ar_base_bound(
    weapon: &Weapon,
    upgrade: u8,
    data: &GameData,
    mins: [u8; COMBAT_STAT_COUNT],
    caps: [u8; COMBAT_STAT_COUNT],
    active: [bool; COMBAT_STAT_COUNT],
    p_min: usize,
    p_max: usize,
    two_handing_bonus: bool,
    physical_only: bool,
) -> Option<ScaledBound> {
    if p_min > p_max {
        return None;
    }
    for i in 0..COMBAT_STAT_COUNT {
        let hi = mins[i].checked_add(caps[i])?;
        if hi > MAX_STAT_VALUE {
            return None;
        }
    }

    let correction = Correction::resolve(weapon, upgrade, data).ok()?;
    let reinforce = correction.reinforce;
    let effective_2h = two_handing_bonus && !weapon.disable_two_hand_bonus;

    let mut b0 = 0_i128;
    // Per-damage-type pre-multiplied coefficients: `ceil(2^24 * beta_d * theta_{i,d})`.
    let mut coeff_q24 = [[0_i128; COMBAT_STAT_COUNT]; DAMAGE_TYPE_COUNT];
    let mut curve_ids = [0_usize; DAMAGE_TYPE_COUNT];
    let mut active_dmg = [false; DAMAGE_TYPE_COUNT];

    let max_dmg_types = if physical_only { 1 } else { DAMAGE_TYPE_COUNT };
    for damage_idx in 0..max_dmg_types {
        let w_base = rational(weapon.base[damage_idx], "weapon base").ok()?;
        let dmg_mult = rational(
            reinforce.damage_mult[damage_idx],
            "reinforce damage multiplier",
        )
        .ok()?;
        if exact_is_negative(&w_base) || exact_is_negative(&dmg_mult) {
            return None;
        }
        let beta = w_base * dmg_mult;
        if exact_is_negative(&beta) {
            return None;
        }
        if beta.is_zero() {
            continue;
        }
        active_dmg[damage_idx] = true;
        curve_ids[damage_idx] = weapon.damage_curve_ids[damage_idx];
        let beta_q56 = exact_ceil_scaled_i128(&beta, UCH_SHIFT)?;
        b0 = b0.checked_add(beta_q56)?;
        for (stat_idx, slot) in coeff_q24[damage_idx].iter_mut().enumerate() {
            let Some(theta) = correction.ar_coefficient(stat_idx, damage_idx).ok()? else {
                continue;
            };
            if exact_is_negative(&theta) {
                return None;
            }
            let prod = &beta * &theta;
            let c_q24 = exact_ceil_scaled_i128(&prod, UCH_COEFF_SHIFT)?;
            if c_q24 < 0 {
                return None;
            }
            *slot = c_q24;
        }
    }

    let mut segs = [HullSeg { dx: 0, dy: 0 }; COMBAT_STAT_COUNT * 99];
    let mut seg_len = 0_usize;

    for stat_idx in 0..COMBAT_STAT_COUNT {
        let c_eff = if active[stat_idx] && p_max > 0 {
            usize::from(caps[stat_idx]).min(p_max)
        } else {
            0
        };
        let mut y = [0_i128; 100];
        for (v, y_slot) in y.iter_mut().enumerate().take(c_eff + 1) {
            let raw = mins[stat_idx] + v as u8;
            let eff_stat = if stat_idx == 0 && effective_2h {
                (u16::from(raw) * 3) / 2
            } else {
                u16::from(raw)
            };
            let mut sum = 0_i128;
            for damage_idx in 0..max_dmg_types {
                if !active_dmg[damage_idx] {
                    continue;
                }
                let c = coeff_q24[damage_idx][stat_idx];
                if c == 0 {
                    continue;
                }
                let gamma_q32 = data.calc_curve_ceil_q32(curve_ids[damage_idx], eff_stat)?;
                sum = sum.checked_add(c.checked_mul(i128::from(gamma_q32))?)?;
            }
            *y_slot = sum;
        }
        b0 = b0.checked_add(y[0])?;
        if c_eff > 0 {
            push_upper_hull_segments(&y, c_eff, &mut segs, &mut seg_len)?;
        }
    }

    let gain = greedy_hull_gain(&mut segs[..seg_len], p_min, p_max)?;
    let total = b0.checked_add(gain)?;
    Some(scaled_i128_to_bound(total, UCH_SHIFT))
}

/// Budget-aware Upper Concave Hull (UCH) exact upper bound for weapon AR including buff and
/// world multiplier.
#[allow(clippy::too_many_arguments)]
pub(crate) fn uch_ar_upper_bound(
    weapon: &Weapon,
    upgrade: u8,
    data: &GameData,
    mins: [u8; COMBAT_STAT_COUNT],
    caps: [u8; COMBAT_STAT_COUNT],
    active: [bool; COMBAT_STAT_COUNT],
    p_min: usize,
    p_max: usize,
    two_handing_bonus: bool,
    physical_only: bool,
    buff_upper: &ExactRational,
    world_multiplier: &ExactRational,
) -> Option<ExactRational> {
    let base = uch_ar_base_bound(
        weapon,
        upgrade,
        data,
        mins,
        caps,
        active,
        p_min,
        p_max,
        two_handing_bonus,
        physical_only,
    )?;
    Some((base.to_exact() + buff_upper) * world_multiplier)
}

/// Computes `ceil(2^UCH_SHIFT * skill_actual_base)` as an exact `ExactRational` for UCH route
/// coefficient derivation.
fn exact_hit_actual_base(
    weapon: &Weapon,
    row: &AowAttackRow,
    correction: &Correction<'_>,
    damage_idx: usize,
) -> Option<ExactRational> {
    let reinforce = correction.reinforce;
    let w_base = rational(weapon.base[damage_idx], "weapon base").ok()?;
    let dmg_mult = rational(
        reinforce.damage_mult[damage_idx],
        "reinforce damage multiplier",
    )
    .ok()?;
    let mv = rational(row.motion_values[damage_idx], "motion value").ok()?;
    if exact_is_negative(&w_base) || exact_is_negative(&dmg_mult) || exact_is_negative(&mv) {
        return None;
    }
    let w_comp = if w_base.is_zero() || dmg_mult.is_zero() || mv.is_zero() {
        ExactRational::zero()
    } else {
        w_base * dmg_mult * mv / ExactRational::from_integer(100.into())
    };
    let f_comp = if row.uses_fixed_attack_base() {
        let ab = rational(row.attack_base[damage_idx], "fixed attack base").ok()?;
        let bam = rational(
            reinforce.base_attack_mult,
            "reinforce base attack multiplier",
        )
        .ok()?;
        if exact_is_negative(&ab) || exact_is_negative(&bam) {
            return None;
        }
        if ab.is_zero() || bam.is_zero() {
            ExactRational::zero()
        } else {
            ab * bam
        }
    } else {
        ExactRational::zero()
    };
    let mut base = w_comp + f_comp;
    if !base.is_zero() && row.is_throw_attack && weapon.critical_damage_percent != 100 {
        base *= ExactRational::from_integer(weapon.critical_damage_percent.into())
            / ExactRational::from_integer(100.into());
    }
    Some(base)
}

/// Accumulates a single route hit's exact integer UCH upper-bound contribution into `(b0, y)`.
/// Returns `(can_be_positive, provably_positive)` for `AowFirstHit` selection analysis.
#[allow(clippy::too_many_arguments)]
fn accumulate_route_hit(
    weapon: &Weapon,
    row: &AowAttackRow,
    buff_active: bool,
    buff_ap: &[f32; DAMAGE_TYPE_COUNT],
    correction: &Correction<'_>,
    data: &GameData,
    mins: [u8; COMBAT_STAT_COUNT],
    c_eff: [usize; COMBAT_STAT_COUNT],
    effective_2h: bool,
    b0: &mut i128,
    y: &mut [[i128; 100]; COMBAT_STAT_COUNT],
) -> Option<(bool, bool)> {
    let mut can_be_positive = false;
    let mut provably_positive = false;
    let hit_2h = effective_2h && !row.is_disable_both_hands_bonus;

    for (damage_idx, &buff_ap_d) in buff_ap.iter().enumerate().take(DAMAGE_TYPE_COUNT) {
        if row.has_fixed_damage(&data.profile_id) {
            let fixed =
                rational(row.attack_base[damage_idx], "fixed unscaled skill damage").ok()?;
            if exact_is_negative(&fixed) {
                return None;
            }
            if !fixed.is_zero() {
                can_be_positive = true;
                provably_positive = true;
                let fixed_q56 = exact_ceil_scaled_i128(&fixed, UCH_SHIFT)?;
                *b0 = b0.checked_add(fixed_q56)?;
            }
        } else {
            let base = exact_hit_actual_base(weapon, row, correction, damage_idx)?;
            if exact_is_negative(&base) {
                return None;
            }
            if !base.is_zero() {
                can_be_positive = true;
                let curve_id = weapon.damage_curve_ids[damage_idx];
                let base_q56 = exact_ceil_scaled_i128(&base, UCH_SHIFT)?;
                if let Some(override_id) = row.overwrite_attack_element_correct_id {
                    let over = correction.overriding(override_id, row, data).ok()?;
                    if over.is_additive(damage_idx) {
                        provably_positive = true;
                        *b0 = b0.checked_add(base_q56)?;
                        for stat_idx in 0..COMBAT_STAT_COUNT {
                            let Some(theta) = over.ar_coefficient(stat_idx, damage_idx).ok()?
                            else {
                                continue;
                            };
                            if exact_is_negative(&theta) {
                                return None;
                            }
                            let c_q24 = exact_ceil_scaled_i128(&(&base * &theta), UCH_COEFF_SHIFT)?;
                            if c_q24 < 0 {
                                return None;
                            }
                            if c_q24 == 0 {
                                continue;
                            }
                            for (v, y_slot) in
                                y[stat_idx].iter_mut().enumerate().take(c_eff[stat_idx] + 1)
                            {
                                let raw = mins[stat_idx] + v as u8;
                                let eff = if stat_idx == 0 && hit_2h {
                                    (u16::from(raw) * 3) / 2
                                } else {
                                    u16::from(raw)
                                };
                                let gamma_q32 = data.calc_curve_ceil_q32(curve_id, eff)?;
                                let contrib = c_q24.checked_mul(i128::from(gamma_q32))?;
                                *y_slot = y_slot.checked_add(contrib)?;
                            }
                        }
                    } else {
                        // Coupled (non-additive) component:
                        // If any routed stat j has max_{v} t_j(v) < 0, bonus <= min_{j: max<0} max t_j.
                        // Otherwise bonus <= sum_i max(0, t_i(v)) which is 1D separable per stat!
                        let minus_one = ExactRational::zero() - ExactRational::one();
                        let mut all_positive_influence = true;
                        let mut min_neg_max: Option<i128> = None;
                        let mut per_stat_t = [[0_i128; 100]; COMBAT_STAT_COUNT];
                        let mut routed = [false; COMBAT_STAT_COUNT];
                        for stat_idx in 0..COMBAT_STAT_COUNT {
                            let Some(term) = over.skill_term(stat_idx, damage_idx).ok()? else {
                                continue;
                            };
                            routed[stat_idx] = true;
                            let (offset_unit, coeff_unit) = skill_term_parts(&term);
                            if offset_unit < minus_one || exact_is_negative(&coeff_unit) {
                                return None;
                            }
                            if offset_unit <= minus_one {
                                all_positive_influence = false;
                            }
                            let offset = &base * &offset_unit;
                            let offset_q56 = exact_ceil_scaled_i128(&offset, UCH_SHIFT)?;
                            let coeff = &base * &coeff_unit;
                            let coeff_q24 = exact_ceil_scaled_i128(&coeff, UCH_COEFF_SHIFT)?;
                            if coeff_q24 < 0 {
                                return None;
                            }
                            let mut stat_max = i128::MIN;
                            for (v, t_slot) in per_stat_t[stat_idx]
                                .iter_mut()
                                .enumerate()
                                .take(c_eff[stat_idx] + 1)
                            {
                                let raw = mins[stat_idx] + v as u8;
                                let eff = if stat_idx == 0 && hit_2h {
                                    (u16::from(raw) * 3) / 2
                                } else {
                                    u16::from(raw)
                                };
                                let gamma_q32 = data.calc_curve_ceil_q32(curve_id, eff)?;
                                let t_v = offset_q56
                                    .checked_add(coeff_q24.checked_mul(i128::from(gamma_q32))?)?;
                                *t_slot = t_v;
                                if t_v > stat_max {
                                    stat_max = t_v;
                                }
                            }
                            if stat_max < 0 {
                                min_neg_max = Some(match min_neg_max {
                                    Some(prev) => prev.min(stat_max),
                                    None => stat_max,
                                });
                            }
                        }
                        if all_positive_influence {
                            provably_positive = true;
                        }
                        if let Some(cap_neg) = min_neg_max {
                            let const_term = base_q56.checked_add(cap_neg)?.max(0);
                            *b0 = b0.checked_add(const_term)?;
                        } else {
                            *b0 = b0.checked_add(base_q56)?;
                            for stat_idx in 0..COMBAT_STAT_COUNT {
                                if !routed[stat_idx] {
                                    continue;
                                }
                                for v in 0..=c_eff[stat_idx] {
                                    let pos = per_stat_t[stat_idx][v].max(0);
                                    if pos > 0 {
                                        y[stat_idx][v] = y[stat_idx][v].checked_add(pos)?;
                                    }
                                }
                            }
                        }
                    }
                } else {
                    provably_positive = true;
                    *b0 = b0.checked_add(base_q56)?;
                    for stat_idx in 0..COMBAT_STAT_COUNT {
                        let Some(theta) = correction.ar_coefficient(stat_idx, damage_idx).ok()?
                        else {
                            continue;
                        };
                        if exact_is_negative(&theta) {
                            return None;
                        }
                        let c_q24 = exact_ceil_scaled_i128(&(&base * &theta), UCH_COEFF_SHIFT)?;
                        if c_q24 < 0 {
                            return None;
                        }
                        if c_q24 == 0 {
                            continue;
                        }
                        for (v, y_slot) in
                            y[stat_idx].iter_mut().enumerate().take(c_eff[stat_idx] + 1)
                        {
                            let raw = mins[stat_idx] + v as u8;
                            let eff = if stat_idx == 0 && hit_2h {
                                (u16::from(raw) * 3) / 2
                            } else {
                                u16::from(raw)
                            };
                            let gamma_q32 = data.calc_curve_ceil_q32(curve_id, eff)?;
                            let contrib = c_q24.checked_mul(i128::from(gamma_q32))?;
                            *y_slot = y_slot.checked_add(contrib)?;
                        }
                    }
                }
            }
        }

        if buff_active {
            let buff_q56 = fast_buff_damage_q(buff_ap_d, row.weapon_buff_mv, UCH_SHIFT)?;
            if buff_q56 > 0 {
                can_be_positive = true;
                provably_positive = true;
                *b0 = b0.checked_add(i128::try_from(buff_q56).ok()?)?;
            }
        }
    }

    Some((can_be_positive, provably_positive))
}

fn solve_uch_from_tables(
    mut b0: i128,
    y: &[[i128; 100]; COMBAT_STAT_COUNT],
    c_eff: [usize; COMBAT_STAT_COUNT],
    p_min: usize,
    p_max: usize,
) -> Option<i128> {
    let mut segs = [HullSeg { dx: 0, dy: 0 }; COMBAT_STAT_COUNT * 99];
    let mut seg_len = 0_usize;
    for stat_idx in 0..COMBAT_STAT_COUNT {
        b0 = b0.checked_add(y[stat_idx][0])?;
        if c_eff[stat_idx] > 0 {
            push_upper_hull_segments(&y[stat_idx], c_eff[stat_idx], &mut segs, &mut seg_len)?;
        }
    }
    let gain = greedy_hull_gain(&mut segs[..seg_len], p_min, p_max)?;
    b0.checked_add(gain)
}

/// Budget-aware Upper Concave Hull (UCH) exact upper bound for an AoW route.
///
/// Supports both additive and coupled (non-additive) hits, mixed `is_disable_both_hands_bonus`
/// hits (accumulated into the same raw-STR array `y[0]`), active weapon buffs in route order,
/// `AowFirstHit` (`first_hit = true`) and `AowFullSequence` (`first_hit = false`), and
/// `p_min = 0` for level-range upper-bound recording.
///
/// Returns `None` on overflow, invalid coefficients/curves, or infeasible budget.
#[allow(clippy::too_many_arguments)]
pub(crate) fn uch_route_upper_bound<'r, 'd: 'r>(
    route: impl Into<ScalarRouteRef<'r, 'd>>,
    weapon: &Weapon,
    upgrade: u8,
    data: &GameData,
    mins: [u8; COMBAT_STAT_COUNT],
    caps: [u8; COMBAT_STAT_COUNT],
    active: [bool; COMBAT_STAT_COUNT],
    p_min: usize,
    p_max: usize,
    two_handing_bonus: bool,
    first_hit: bool,
    world_multiplier: f32,
) -> Option<ScaledBound> {
    let route = route.into();
    if !world_multiplier.is_finite() || world_multiplier < 0.0 || p_min > p_max {
        return None;
    }
    for i in 0..COMBAT_STAT_COUNT {
        let hi = mins[i].checked_add(caps[i])?;
        if hi > MAX_STAT_VALUE {
            return None;
        }
    }
    if route.is_empty() || world_multiplier == 0.0 {
        return Some(ScaledBound::ZERO);
    }

    let correction = Correction::resolve(weapon, upgrade, data).ok()?;
    let effective_2h = two_handing_bonus && !weapon.disable_two_hand_bonus;
    let c_eff: [usize; COMBAT_STAT_COUNT] = std::array::from_fn(|i| {
        if active[i] && p_max > 0 {
            usize::from(caps[i]).min(p_max)
        } else {
            0
        }
    });

    let unscaled_q56 = if first_hit {
        let mut best_q56 = 0_i128;
        let mut any_seen = false;
        for hit in route.iter_hits() {
            let mut b0 = 0_i128;
            let mut y = [[0_i128; 100]; COMBAT_STAT_COUNT];
            let (can_be_pos, provably_pos) = accumulate_route_hit(
                weapon,
                hit.row,
                hit.buff_active,
                &hit.buff_attack_power,
                &correction,
                data,
                mins,
                c_eff,
                effective_2h,
                &mut b0,
                &mut y,
            )?;
            if !can_be_pos {
                continue;
            }
            let val = solve_uch_from_tables(b0, &y, c_eff, p_min, p_max)?;
            if !any_seen {
                best_q56 = val;
                any_seen = true;
                if provably_pos {
                    // First potentially-positive hit is strictly positive for all allocations.
                    break;
                }
            } else if val > best_q56 {
                best_q56 = val;
            }
        }
        best_q56
    } else {
        let mut b0 = 0_i128;
        let mut y = [[0_i128; 100]; COMBAT_STAT_COUNT];
        for hit in route.iter_hits() {
            accumulate_route_hit(
                weapon,
                hit.row,
                hit.buff_active,
                &hit.buff_attack_power,
                &correction,
                data,
                mins,
                c_eff,
                effective_2h,
                &mut b0,
                &mut y,
            )?;
        }
        solve_uch_from_tables(b0, &y, c_eff, p_min, p_max)?
    };

    if unscaled_q56 <= 0 {
        return Some(ScaledBound::ZERO);
    }
    let val = unscaled_q56 as u128;
    if world_multiplier == 1.0 {
        return Some(ScaledBound::new(val, UCH_SHIFT));
    }
    let wm_q24 = f32_ceil_scaled_u64(world_multiplier, MULT_SHIFT)?;
    let prod = val.checked_mul(u128::from(wm_q24))?;
    Some(ScaledBound::new(ceil_shr_u128(prod, MULT_SHIFT), UCH_SHIFT))
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    fn cmp_hull_slope_antisymmetric_and_panic_free() {
        let ax: u8 = kani::any();
        let bx: u8 = kani::any();
        let ady_raw: i32 = kani::any();
        let bdy_raw: i32 = kani::any();
        kani::assume((1..=99).contains(&ax));
        kani::assume((1..=99).contains(&bx));

        let a = HullSeg {
            dx: ax,
            dy: i128::from(ady_raw),
        };
        let b = HullSeg {
            dx: bx,
            dy: i128::from(bdy_raw),
        };
        let ab = cmp_hull_slope(a, b);
        let ba = cmp_hull_slope(b, a);
        assert!(ab.is_some() && ba.is_some());
        assert_eq!(ab.unwrap(), ba.unwrap().reverse());

        let ov = HullSeg {
            dx: 1,
            dy: i128::MAX,
        };
        let two = HullSeg { dx: 2, dy: 0 };
        assert_eq!(cmp_hull_slope(ov, two), None);
    }

    #[kani::proof]
    fn div_ceil_fractional_take_is_sound_upper_bound() {
        let dx_u8: u8 = kani::any();
        let take_u8: u8 = kani::any();
        let dy_i8: i8 = kani::any();
        kani::assume((1..=16).contains(&dx_u8));
        kani::assume(take_u8 >= 1 && take_u8 <= dx_u8);

        let dx = i128::from(dx_u8);
        let take = i128::from(take_u8);
        let dy = i128::from(dy_i8);
        let num = take.checked_mul(dy).expect("bounded");
        let q = Integer::div_ceil(&num, &dx);
        assert!(dx.checked_mul(q).expect("bounded") >= num);
        assert!(dx.checked_mul(q - 1).expect("bounded") < num);

        for dy_big in [1_i128 << 80, -(1_i128 << 80)] {
            let num_big = 98_i128.checked_mul(dy_big).expect("fits");
            let q_big = Integer::div_ceil(&num_big, &99_i128);
            assert!(99_i128 * q_big >= num_big);
            assert!(99_i128 * (q_big - 1) < num_big);
        }
    }

    #[kani::proof]
    fn ceil_mul_is_upper_bound() {
        let a: u8 = kani::any();
        let b: u8 = kani::any();
        let ceil_a: u8 = kani::any();
        let ceil_b: u8 = kani::any();
        kani::assume(ceil_a >= a && ceil_b >= b);
        let prod_ceil = u128::from(ceil_a)
            .checked_mul(u128::from(ceil_b))
            .expect("u8 product fits in u128");
        let prod = u128::from(a)
            .checked_mul(u128::from(b))
            .expect("u8 product fits in u128");
        assert!(prod_ceil >= prod);
    }

    #[kani::proof]
    fn ceil_shr_u128_never_rounds_down() {
        let value: u128 = kani::any();
        let shift: u32 = kani::any();
        kani::assume(shift <= 127);
        let q = ceil_shr_u128(value, shift);
        if shift == 0 {
            assert_eq!(q, value);
        } else {
            let reconstructed = q.saturating_mul(1_u128 << shift);
            assert!(reconstructed >= value);
        }
    }

    #[kani::proof]
    #[kani::unwind(4)]
    fn proof_greedy_hull_gain_negative_cap() {
        let dx0: u8 = kani::any();
        let dx1: u8 = kani::any();
        let dy0: i8 = kani::any();
        let dy1: i8 = kani::any();
        let p_min: u8 = kani::any();
        let p_max: u8 = kani::any();
        let t0: u8 = kani::any();
        let t1: u8 = kani::any();

        kani::assume((1..=4).contains(&dx0));
        kani::assume((1..=4).contains(&dx1));
        kani::assume((-15..=15).contains(&dy0));
        kani::assume((-15..=15).contains(&dy1));
        kani::assume(p_min <= p_max && p_max <= 8);
        kani::assume(t0 <= dx0);
        kani::assume(t1 <= dx1);
        kani::assume(p_min <= t0 + t1 && t0 + t1 <= p_max);

        let mut segs = [
            HullSeg {
                dx: dx0,
                dy: i128::from(dy0),
            },
            HullSeg {
                dx: dx1,
                dy: i128::from(dy1),
            },
        ];
        let gain =
            greedy_hull_gain(&mut segs, usize::from(p_min), usize::from(p_max)).expect("feasible");
        let denom = i128::from(u16::from(dx0) * u16::from(dx1));
        let lhs = gain * denom;
        let rhs = i128::from(
            i32::from(t0) * i32::from(dy0) * i32::from(dx1)
                + i32::from(t1) * i32::from(dy1) * i32::from(dx0),
        );
        assert!(lhs >= rhs);
    }
}

#[cfg(test)]
mod tests {
    use num_bigint::BigInt;
    use num_rational::BigRational;

    use super::*;
    use crate::data::{CONVERGENCE_PROFILE_ID, VANILLA_PROFILE_ID, load_embedded_game_profile};
    use crate::math::exact::{
        RouteBoundCache, exact_ar, exact_ar_upper_bound, exact_scalar_route,
        exact_scalar_route_upper_bound, sum_components,
    };
    use crate::math::{effective_str, prepare_scalar_aow_routes};
    use crate::model::{CalcCurveMeta, Stats};

    fn stats_from(combat: [u8; COMBAT_STAT_COUNT]) -> Stats {
        Stats {
            vig: 10,
            mnd: 10,
            end: 10,
            str: combat[0],
            dex: combat[1],
            int: combat[2],
            fai: combat[3],
            arc: combat[4],
        }
    }

    #[test]
    fn f32_and_exact_ceil_helpers_never_round_down() {
        for value in [
            0.0_f32,
            -0.0_f32,
            f32::from_bits(1),
            f32::MIN_POSITIVE,
            0.1_f32,
            0.25_f32,
            0.999_999_94_f32,
            1.0_f32,
            1.5_f32,
            123.456_f32,
            270.0_f32,
        ] {
            let exact = rational(value, "test").unwrap();
            let q32 = f32_ceil_scaled_u64(value, 32).unwrap();
            let upper = scaled_bound_to_exact(u128::from(q32), 32);
            assert!(upper >= exact, "value={value}");
            if q32 > 0 {
                let below = scaled_bound_to_exact(u128::from(q32 - 1), 32);
                assert!(below < exact, "value={value} q32={q32} not minimal");
            }
        }
        assert_eq!(f32_ceil_scaled_u64(-0.5, 32), None);
        assert_eq!(f32_ceil_scaled_u64(f32::NAN, 32), None);
        assert_eq!(f32_ceil_scaled_u64(f32::INFINITY, 32), None);

        // Negative rationals round toward +infinity.
        for (n, d, shift, expected) in [
            (-5, 3, 0, -1),
            (-6, 3, 0, -2),
            (-1, 100, 0, 0),
            (5, 3, 0, 2),
            (-1, 4, 1, 0),
            (1, 4, 1, 1),
            (-3, 4, 2, -3),
            (-1, 10, 24, -1_677_721),
        ] {
            let r = ExactRational::new(BigInt::from(n), BigInt::from(d));
            assert_eq!(
                exact_ceil_scaled_i128(&r, shift),
                Some(expected),
                "{n}/{d} shift={shift}"
            );
        }
    }

    #[test]
    fn scaled_u128_lt_exact_handles_ties_and_non_dyadic_denominators() {
        // Exact tie must return false (never prune ties).
        let exact_half = ExactRational::new(BigInt::from(1), BigInt::from(2));
        assert!(!scaled_u128_lt_exact(1_u128 << 47, 48, &exact_half));
        assert!(scaled_u128_lt_exact((1_u128 << 47) - 1, 48, &exact_half));
        assert!(!scaled_u128_lt_exact((1_u128 << 47) + 1, 48, &exact_half));

        // Non-dyadic cutoff (factor 25, common in motion_value / 100).
        let cutoff = ExactRational::new(BigInt::from(205), BigInt::from(100));
        let bound_val = exact_ceil_scaled_i128(&cutoff, 48).unwrap() as u128;
        assert!(!scaled_u128_lt_exact(bound_val, 48, &cutoff));
        assert!(scaled_u128_lt_exact(bound_val - 1, 48, &cutoff));

        // Big cutoff outside i128.
        let huge = ExactRational::from(BigRational::from_integer(BigInt::one() << 200));
        assert!(scaled_u128_lt_exact(u128::MAX, 0, &huge));
        assert!(!scaled_u128_lt_exact(1, 0, &ExactRational::zero()));

        // scaled_ar_with_buff_lt_cutoff preserves exact ties.
        let base = ScaledBound::new(100_u128 << 56, 56);
        let buff = ExactRational::from_integer(BigInt::from(25));
        let mult = ExactRational::one();
        let tie = ExactRational::from_integer(BigInt::from(125));
        assert!(!scaled_ar_with_buff_lt_cutoff(base, &buff, &mult, &tie));
        let above = ExactRational::from_integer(BigInt::from(126));
        assert!(scaled_ar_with_buff_lt_cutoff(base, &buff, &mult, &above));
    }

    #[test]
    fn calc_curve_ceil_q32_and_max_match_exact_curve() {
        let curve = vec![
            Some(0.0),
            Some(0.25),
            Some(0.9),
            Some(0.4),
            Some(1.1),
            None,
            Some(-0.2),
        ];
        let meta = CalcCurveMeta::from_curve(&curve);
        assert_eq!(meta.max_ceil_q32_in_range(0, 2), meta.ceil_q32_at(2));
        assert_eq!(meta.max_ceil_q32_in_range(0, 4), meta.ceil_q32_at(4));
        assert_eq!(meta.max_ceil_q32_in_range(2, 3), meta.ceil_q32_at(2));
        assert_eq!(meta.max_ceil_q32_in_range(4, 5), None);
        assert_eq!(meta.max_ceil_q32_in_range(5, 6), None);
        assert_eq!(meta.max_ceil_q32_in_range(3, 2), None);
    }

    #[test]
    fn fast_route_box_bound_dominates_exact_across_vanilla_and_convergence() {
        for profile in [VANILLA_PROFILE_ID, CONVERGENCE_PROFILE_ID] {
            let data = load_embedded_game_profile(profile).expect("profile");
            let mut checked = 0_usize;
            for weapon in data
                .weapons
                .iter()
                .filter(|w| data.weapon_ar_supported(w))
                .take(40)
            {
                let top = data.rules.max_upgrade(weapon.is_somber);
                let mut rows_checked = 0_usize;
                for aow in &data.aows {
                    if !data.aow_compatible_with_weapon(aow, weapon) {
                        continue;
                    }
                    let rows: Vec<_> = data
                        .aow_attack_rows(aow.aow_id)
                        .iter()
                        .filter(|r| !r.is_lacking_fp)
                        .collect();
                    let Some(routes) = prepare_scalar_aow_routes(&rows, &data).unwrap() else {
                        continue;
                    };
                    let mut exact_cache = RouteBoundCache::default();
                    let mut fast_cache = FastRouteBoundCache::default();
                    let raw_mins = [10_u16; COMBAT_STAT_COUNT];
                    let raw_maxs = [40_u16; COMBAT_STAT_COUNT];
                    for route in &routes {
                        for two_handing in [false, true] {
                            let eff_min = effective_str(
                                raw_mins[0] as u8,
                                two_handing,
                                weapon.disable_two_hand_bonus,
                            );
                            let eff_max = effective_str(
                                raw_maxs[0] as u8,
                                two_handing,
                                weapon.disable_two_hand_bonus,
                            );
                            let exact_mins = [raw_mins[0].min(eff_min), 10, 10, 10, 10];
                            let exact_maxs = [raw_maxs[0].max(eff_max), 40, 40, 40, 40];
                            for world_mult in [1.0_f32, 2.05_f32] {
                                let (exact_first, exact_full) = exact_scalar_route_upper_bound(
                                    route,
                                    weapon,
                                    top,
                                    world_mult,
                                    &data,
                                    exact_mins,
                                    exact_maxs,
                                    &mut exact_cache,
                                )
                                .unwrap();
                                let fast = fast_scalar_route_box_bound(
                                    weapon,
                                    top,
                                    route,
                                    &data,
                                    raw_mins,
                                    raw_maxs,
                                    eff_min,
                                    eff_max,
                                    two_handing,
                                    world_mult,
                                    true,
                                    true,
                                    &mut fast_cache,
                                )
                                .expect("fast bound");
                                assert!(
                                    fast.first_hit.unwrap().to_exact() >= exact_first,
                                    "{profile} {} ash={} route={} first_hit",
                                    weapon.name,
                                    aow.aow_id,
                                    route.route_id
                                );
                                assert!(
                                    fast.full_sequence.unwrap().to_exact() >= exact_full,
                                    "{profile} {} ash={} route={} full_sequence",
                                    weapon.name,
                                    aow.aow_id,
                                    route.route_id
                                );
                                assert!(!fast.first_hit.unwrap().lt_exact(&exact_first));
                                assert!(!fast.full_sequence.unwrap().lt_exact(&exact_full));
                                checked += 1;
                            }
                        }
                    }
                    rows_checked += 1;
                    if rows_checked >= 5 {
                        break;
                    }
                }
            }
            assert!(checked > 100, "{profile}: checked={checked}");
        }
    }

    #[test]
    fn fast_route_box_bound_covers_coupled_lifesteal_and_fixed_carian() {
        let data = load_embedded_game_profile(VANILLA_PROFILE_ID).expect("vanilla");
        // Coupled route: Lifesteal Fist on Caestus (Occult).
        let caestus = data
            .weapons
            .iter()
            .find(|w| w.name == "Caestus" && w.affinity == "Occult")
            .unwrap();
        let rows: Vec<_> = data
            .aow_attack_rows(205)
            .iter()
            .filter(|r| !r.is_lacking_fp)
            .collect();
        let routes = prepare_scalar_aow_routes(&rows, &data).unwrap().unwrap();
        assert!(routes.iter().any(|r| !r.is_additive(&data)));
        let mut exact_cache = RouteBoundCache::default();
        let mut fast_cache = FastRouteBoundCache::default();
        for route in &routes {
            let (ef, efull) = exact_scalar_route_upper_bound(
                route,
                caestus,
                25,
                2.05,
                &data,
                [10; 5],
                [60, 40, 40, 40, 40],
                &mut exact_cache,
            )
            .unwrap();
            let fast = fast_scalar_route_box_bound(
                caestus,
                25,
                route,
                &data,
                [10; 5],
                [40; 5],
                15,
                60,
                true,
                2.05,
                true,
                true,
                &mut fast_cache,
            )
            .unwrap();
            assert!(fast.first_hit.unwrap().to_exact() >= ef);
            assert!(fast.full_sequence.unwrap().to_exact() >= efull);
        }

        // Fixed damage: Carian Retaliation.
        let shield = data
            .weapons
            .iter()
            .find(|w| w.name == "Perfumer's Shield" && w.affinity == "Cold")
            .unwrap();
        let carian_rows: Vec<_> = data
            .aow_attack_rows
            .values()
            .flatten()
            .filter(|r| matches!(r.atk_id, 300_000_682 | 300_000_683))
            .collect();
        let carian_route = ScalarAowRoute {
            route_id: "carian".into(),
            route_priority: 0,
            hits: carian_rows
                .iter()
                .map(|row| crate::math::ScalarAowHit {
                    row,
                    action_order: 0,
                    hit_order: 0,
                    buff_active: false,
                    buff_attack_power: [0.0; DAMAGE_TYPE_COUNT],
                })
                .collect(),
        };
        let (ef, efull) = exact_scalar_route_upper_bound(
            &carian_route,
            shield,
            25,
            1.5,
            &data,
            [10; 5],
            [40; 5],
            &mut RouteBoundCache::default(),
        )
        .unwrap();
        let fast = fast_scalar_route_box_bound(
            shield,
            25,
            &carian_route,
            &data,
            [10; 5],
            [40; 5],
            10,
            40,
            false,
            1.5,
            true,
            true,
            &mut FastRouteBoundCache::default(),
        )
        .unwrap();
        assert!(fast.first_hit.unwrap().to_exact() >= ef);
        assert!(
            fast.full_sequence.unwrap().to_exact() >= efull,
            "carian full_sequence"
        );
    }

    #[test]
    fn fast_and_uch_bounds_cover_throw_buffs_mixed_2h_and_convergence_routes() {
        // Throw attack (critical_damage_percent = 110) + coupled route on Katar.
        let vanilla = load_embedded_game_profile(VANILLA_PROFILE_ID).expect("vanilla");
        let katar = vanilla
            .weapons
            .iter()
            .find(|w| w.name == "Katar" && w.affinity == "Standard")
            .unwrap();
        assert_eq!(katar.critical_damage_percent, 110);
        let lifesteal_rows: Vec<_> = vanilla
            .aow_attack_rows(205)
            .iter()
            .filter(|r| !r.is_lacking_fp)
            .collect();
        let ls_routes = prepare_scalar_aow_routes(&lifesteal_rows, &vanilla)
            .unwrap()
            .unwrap();
        assert!(
            ls_routes
                .iter()
                .flat_map(|r| &r.hits)
                .any(|h| h.row.is_throw_attack)
        );
        let mut exact_cache = RouteBoundCache::default();
        let mut fast_cache = FastRouteBoundCache::default();
        for route in &ls_routes {
            let (ef, efull) = exact_scalar_route_upper_bound(
                route,
                katar,
                25,
                2.05,
                &vanilla,
                [10; 5],
                [60, 40, 40, 40, 40],
                &mut exact_cache,
            )
            .unwrap();
            let fast = fast_scalar_route_box_bound(
                katar,
                25,
                route,
                &vanilla,
                [10; 5],
                [40; 5],
                15,
                60,
                true,
                2.05,
                true,
                true,
                &mut fast_cache,
            )
            .unwrap();
            assert!(fast.first_hit.unwrap().to_exact() >= ef);
            assert!(fast.full_sequence.unwrap().to_exact() >= efull);

            let (ef_only, zero_full) = crate::math::exact::exact_scalar_route_upper_bound_need(
                route,
                katar,
                25,
                2.05,
                &vanilla,
                [10; 5],
                [60, 40, 40, 40, 40],
                true,
                false,
                &mut exact_cache,
            )
            .unwrap();
            assert_eq!(ef_only, ef);
            assert!(zero_full.is_zero());

            let (zero_first, efull_only) = crate::math::exact::exact_scalar_route_upper_bound_need(
                route,
                katar,
                25,
                2.05,
                &vanilla,
                [10; 5],
                [60, 40, 40, 40, 40],
                false,
                true,
                &mut exact_cache,
            )
            .unwrap();
            assert!(zero_first.is_zero());
            assert_eq!(efull_only, efull);
        }

        // Mixed is_disable_both_hands_bonus hits + active buff on Claymore (Heavy).
        let claymore = vanilla
            .weapons
            .iter()
            .find(|w| w.name == "Claymore" && w.affinity == "Heavy")
            .unwrap();
        let mut row_eff = vanilla
            .aow_attack_rows
            .values()
            .flatten()
            .find(|r| {
                r.raw_name == "Wild Strikes - Loop [1]"
                    && r.overwrite_attack_element_correct_id.is_none()
            })
            .unwrap()
            .clone();
        row_eff.is_disable_both_hands_bonus = false;
        row_eff.weapon_buff_mv = 100.0;
        let mut row_raw = row_eff.clone();
        row_raw.is_disable_both_hands_bonus = true;
        let mixed_route = ScalarAowRoute {
            route_id: "mixed-2h-buff".into(),
            route_priority: 0,
            hits: vec![
                crate::math::ScalarAowHit {
                    row: &row_eff,
                    action_order: 0,
                    hit_order: 0,
                    buff_active: false,
                    buff_attack_power: [0.0; DAMAGE_TYPE_COUNT],
                },
                crate::math::ScalarAowHit {
                    row: &row_raw,
                    action_order: 1,
                    hit_order: 0,
                    buff_active: true,
                    buff_attack_power: [30.0, 15.0, 0.0, 0.0, 0.0],
                },
            ],
        };
        let mins = [16_u8; COMBAT_STAT_COUNT];
        let caps = [10_u8, 4, 0, 0, 0];
        let active = [true, true, false, false, false];
        for first_hit in [false, true] {
            let uch = uch_route_upper_bound(
                &mixed_route,
                claymore,
                25,
                &vanilla,
                mins,
                caps,
                active,
                0,
                10,
                true,
                first_hit,
                2.05,
            )
            .expect("mixed uch bound")
            .to_exact();
            for v0 in 0..=caps[0] {
                for v1 in 0..=caps[1] {
                    if usize::from(v0) + usize::from(v1) > 10 {
                        continue;
                    }
                    let s = stats_from([16 + v0, 16 + v1, 16, 16, 16]);
                    let eff = effective_str(s.str, true, claymore.disable_two_hand_bonus);
                    let (first, full) =
                        exact_scalar_route(&mixed_route, claymore, 25, &s, eff, 2.05, &vanilla)
                            .unwrap();
                    let actual = if first_hit { first } else { full };
                    assert!(
                        uch >= actual,
                        "mixed 2h+buff first_hit={first_hit} v0={v0} v1={v1}"
                    );
                }
            }
        }

        // Convergence routes (multi-stat scaling weapons).
        let conv = load_embedded_game_profile(CONVERGENCE_PROFILE_ID).expect("convergence");
        let mut conv_checked = 0_usize;
        for weapon in conv
            .weapons
            .iter()
            .filter(|w| conv.weapon_ar_supported(w))
            .take(15)
        {
            let top = conv.rules.max_upgrade(weapon.is_somber);
            for aow in &conv.aows {
                if !conv.aow_compatible_with_weapon(aow, weapon) {
                    continue;
                }
                let rows: Vec<_> = conv
                    .aow_attack_rows(aow.aow_id)
                    .iter()
                    .filter(|r| !r.is_lacking_fp)
                    .collect();
                let Some(routes) = prepare_scalar_aow_routes(&rows, &conv).unwrap() else {
                    continue;
                };
                let mins = [12_u8; COMBAT_STAT_COUNT];
                let caps = [4_u8; COMBAT_STAT_COUNT];
                let active = [true; COMBAT_STAT_COUNT];
                for route in routes.iter().take(2) {
                    for two_handing in [false, true] {
                        for first_hit in [false, true] {
                            let bound = uch_route_upper_bound(
                                route,
                                weapon,
                                top,
                                &conv,
                                mins,
                                caps,
                                active,
                                0,
                                6,
                                two_handing,
                                first_hit,
                                1.5,
                            )
                            .expect("conv uch route bound")
                            .to_exact();
                            for (v0, v1, v2, v3, v4) in [
                                (4, 2, 0, 0, 0),
                                (0, 4, 2, 0, 0),
                                (0, 0, 2, 2, 2),
                                (2, 1, 1, 1, 1),
                                (0, 0, 0, 0, 4),
                            ] {
                                let s = stats_from([12 + v0, 12 + v1, 12 + v2, 12 + v3, 12 + v4]);
                                let eff = effective_str(
                                    s.str,
                                    two_handing,
                                    weapon.disable_two_hand_bonus,
                                );
                                let (first, full) =
                                    exact_scalar_route(route, weapon, top, &s, eff, 1.5, &conv)
                                        .unwrap();
                                let actual = if first_hit { first } else { full };
                                assert!(
                                    bound >= actual,
                                    "conv {} route={} 2h={two_handing} first={first_hit}",
                                    weapon.name,
                                    route.route_id
                                );
                                conv_checked += 1;
                            }
                        }
                    }
                }
                break;
            }
        }
        assert!(conv_checked > 50, "conv_checked={conv_checked}");
    }

    #[test]
    fn uch_ar_bound_covers_synthetic_nonmonotonic_dipping_and_forced_spend() {
        let mut data = load_embedded_game_profile(VANILLA_PROFILE_ID).expect("vanilla");
        let weapon = data
            .weapons
            .iter()
            .find(|w| w.name == "Uchigatana" && w.affinity == "Standard")
            .unwrap()
            .clone();
        // Inject a nonmonotonic dipping curve with negative delta after v=0.
        let curve = data.calc_curve_mut(weapon.damage_curve_ids[0]).unwrap();
        curve[10] = Some(1.0);
        curve[11] = Some(0.2);
        curve[12] = Some(0.5);
        curve[13] = Some(0.1);
        curve[14] = Some(0.9);
        curve[15] = Some(1.0);
        curve[16] = Some(0.8);

        let mins = [10_u8; COMBAT_STAT_COUNT];
        let caps = [4_u8, 4, 0, 0, 0];
        let active = [true, true, false, false, false];
        for (p_min, p_max) in [(0, 0), (0, 3), (1, 1), (2, 4), (4, 6)] {
            for physical_only in [false, true] {
                let bound = uch_ar_base_bound(
                    &weapon,
                    25,
                    &data,
                    mins,
                    caps,
                    active,
                    p_min,
                    p_max,
                    false,
                    physical_only,
                )
                .expect("uch bound")
                .to_exact();
                let mut best = ExactRational::zero();
                for v0 in 0..=caps[0] {
                    for v1 in 0..=caps[1] {
                        let spent = usize::from(v0) + usize::from(v1);
                        if spent < p_min || spent > p_max {
                            continue;
                        }
                        let s = stats_from([10 + v0, 10 + v1, 10, 10, 10]);
                        let ar = exact_ar(&weapon, 25, &s, u16::from(s.str), &data).unwrap();
                        let val = if physical_only {
                            ar[0].clone()
                        } else {
                            sum_components(&ar)
                        };
                        if val > best {
                            best = val;
                        }
                    }
                }
                assert!(
                    bound >= best,
                    "p_min={p_min} p_max={p_max} physical_only={physical_only}: bound={bound:?} < best={best:?}"
                );
            }
        }
    }

    #[test]
    fn uch_ar_bound_is_sound_and_tighter_than_box_on_real_weapons() {
        for profile in [VANILLA_PROFILE_ID, CONVERGENCE_PROFILE_ID] {
            let data = load_embedded_game_profile(profile).expect("profile");
            let mut tighter_count = 0_usize;
            for weapon in data
                .weapons
                .iter()
                .filter(|w| data.weapon_ar_supported(w))
                .take(30)
            {
                let top = data.rules.max_upgrade(weapon.is_somber);
                let mins = [12_u8; COMBAT_STAT_COUNT];
                let caps = [8_u8, 8, 8, 8, 8];
                let active = [true; COMBAT_STAT_COUNT];
                for two_handing in [false, true] {
                    let eff_min =
                        effective_str(mins[0], two_handing, weapon.disable_two_hand_bonus);
                    let eff_max = effective_str(
                        mins[0] + caps[0],
                        two_handing,
                        weapon.disable_two_hand_bonus,
                    );
                    let mut cm = std::array::from_fn(|_| std::array::from_fn(|_| None));
                    let box_arr = exact_ar_upper_bound(
                        weapon,
                        top,
                        &data,
                        [eff_min, 12, 12, 12, 12],
                        [eff_max, 20, 20, 20, 20],
                        &mut cm,
                    )
                    .unwrap();
                    let box_total = sum_components(&box_arr);
                    let uch_total = uch_ar_base_bound(
                        weapon,
                        top,
                        &data,
                        mins,
                        caps,
                        active,
                        6,
                        8,
                        two_handing,
                        false,
                    )
                    .expect("uch bound")
                    .to_exact();
                    if uch_total < box_total {
                        tighter_count += 1;
                    }
                    // Exhaustive spot check across corners & balanced splits spending 6..=8.
                    for (v0, v1, v2, v3, v4) in [
                        (8, 0, 0, 0, 0),
                        (0, 8, 0, 0, 0),
                        (0, 0, 8, 0, 0),
                        (0, 0, 0, 8, 0),
                        (0, 0, 0, 0, 8),
                        (2, 2, 2, 1, 1),
                        (3, 3, 0, 0, 0),
                        (0, 0, 3, 3, 0),
                    ] {
                        let s = stats_from([12 + v0, 12 + v1, 12 + v2, 12 + v3, 12 + v4]);
                        let eff = effective_str(s.str, two_handing, weapon.disable_two_hand_bonus);
                        let ar = sum_components(&exact_ar(weapon, top, &s, eff, &data).unwrap());
                        assert!(
                            uch_total >= ar,
                            "{profile} {} two_hand={two_handing}: uch={uch_total:?} < ar={ar:?}",
                            weapon.name
                        );
                    }
                }
            }
            assert!(tighter_count > 10, "{profile}: tighter={tighter_count}");
        }
    }

    #[test]
    fn uch_route_bound_covers_additive_coupled_and_level_ranges() {
        let data = load_embedded_game_profile(VANILLA_PROFILE_ID).expect("vanilla");
        let grid = [0_u8, 2, 4];
        for (weapon_name, affinity, ash) in [
            ("Caestus", "Occult", 205),
            ("Claymore", "Standard", 110),
            ("Uchigatana", "Keen", 112),
        ] {
            let weapon = data
                .weapons
                .iter()
                .find(|w| w.name == weapon_name && w.affinity == affinity)
                .unwrap();
            let rows: Vec<_> = data
                .aow_attack_rows(ash)
                .iter()
                .filter(|r| !r.is_lacking_fp)
                .collect();
            let routes = prepare_scalar_aow_routes(&rows, &data).unwrap().unwrap();
            let mins = [12_u8; COMBAT_STAT_COUNT];
            let caps = [4_u8; COMBAT_STAT_COUNT];
            let active = [true; COMBAT_STAT_COUNT];
            for route in &routes {
                for two_handing in [false, true] {
                    for first_hit in [false, true] {
                        let bound = uch_route_upper_bound(
                            route,
                            weapon,
                            25,
                            &data,
                            mins,
                            caps,
                            active,
                            0,
                            8,
                            two_handing,
                            first_hit,
                            2.05,
                        )
                        .expect("uch route bound")
                        .to_exact();
                        for idx in 0..grid.len().pow(5) {
                            let v = |k: u32| grid[idx / grid.len().pow(k) % grid.len()];
                            let vs = [v(0), v(1), v(2), v(3), v(4)];
                            let spent: usize = vs.iter().map(|&x| usize::from(x)).sum();
                            if spent > 8 {
                                continue;
                            }
                            let s = stats_from(std::array::from_fn(|i| mins[i] + vs[i]));
                            let eff =
                                effective_str(s.str, two_handing, weapon.disable_two_hand_bonus);
                            let (first, full) =
                                exact_scalar_route(route, weapon, 25, &s, eff, 2.05, &data)
                                    .unwrap();
                            let actual = if first_hit { first } else { full };
                            assert!(
                                bound >= actual,
                                "{weapon_name} route={} 2h={two_handing} first={first_hit}: bound={bound:?} < actual={actual:?}",
                                route.route_id
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn greedy_hull_gain_caps_negative_segments_at_p_min() {
        // Exact single-stat dipping-curve counterexample from Lean-vs-Rust audit.
        let y = [100_i128, 90, 80, 70];
        let mut segs = [HullSeg { dx: 0, dy: 0 }; COMBAT_STAT_COUNT * 99];
        let mut seg_len = 0_usize;
        push_upper_hull_segments(&y, 3, &mut segs, &mut seg_len).expect("hull");
        let gain = greedy_hull_gain(&mut segs[..seg_len], 1, 3).expect("feasible");
        assert_eq!(gain, -10);
        assert_eq!(y[0] + gain, 90);
        let exact_opt = (1..=3).map(|v| y[v]).max().unwrap();
        assert!(y[0] + gain >= exact_opt);

        // Multi-segment negative, zero, and positive slopes crossing p_min < p_max.
        let cases: &[(&[HullSeg], usize, usize, i128)] = &[
            // Negative segment crosses p_min=1 with p_max=4; must stop at p_min=1 (ceil(-10/3) = -3).
            (
                &[HullSeg { dx: 3, dy: -10 }, HullSeg { dx: 2, dy: -30 }],
                1,
                4,
                -3,
            ),
            // Positive segment (spent=2) + negative segment crossing p_min=3 with p_max=6.
            (
                &[
                    HullSeg { dx: 2, dy: 10 },
                    HullSeg { dx: 4, dy: -10 },
                    HullSeg { dx: 2, dy: -40 },
                ],
                3,
                6,
                8, // 10 + ceil(-10 * 1 / 4) = 10 + (-2) = 8
            ),
            // Two negative segments needed to reach p_min=4 with p_max=7.
            (
                &[
                    HullSeg { dx: 2, dy: -10 },
                    HullSeg { dx: 3, dy: -20 },
                    HullSeg { dx: 3, dy: -50 },
                ],
                4,
                7,
                -23, // -10 + ceil(-20 * 2 / 3) = -10 + (-13) = -23
            ),
            // Zero-slope segment crossing p_min=2 with p_max=5 stops at p_min without overspending.
            (
                &[
                    HullSeg { dx: 1, dy: 5 },
                    HullSeg { dx: 3, dy: 0 },
                    HullSeg { dx: 2, dy: -20 },
                ],
                2,
                5,
                5,
            ),
        ];

        for &(input, p_min, p_max, expected) in cases {
            let mut buf = input.to_vec();
            let got = greedy_hull_gain(&mut buf, p_min, p_max).expect("feasible");
            assert_eq!(got, expected, "p_min={p_min} p_max={p_max}");

            // Exhaustive brute-force over all integer allocations (t_i) in [p_min, p_max].
            let denom: i128 = input.iter().map(|s| i128::from(s.dx)).product();
            let mut best_lhs = i128::MIN;
            let mut stack = vec![0_usize; input.len()];
            #[allow(clippy::too_many_arguments)]
            fn visit(
                idx: usize,
                spent: usize,
                input: &[HullSeg],
                p_min: usize,
                p_max: usize,
                denom: i128,
                cur: &mut [usize],
                best_lhs: &mut i128,
            ) {
                if idx == input.len() {
                    if spent >= p_min && spent <= p_max {
                        let lhs: i128 = input
                            .iter()
                            .zip(cur.iter())
                            .map(|(s, &t)| (t as i128) * s.dy * (denom / i128::from(s.dx)))
                            .sum();
                        if lhs > *best_lhs {
                            *best_lhs = lhs;
                        }
                    }
                    return;
                }
                for t in 0..=usize::from(input[idx].dx) {
                    if spent + t > p_max {
                        break;
                    }
                    cur[idx] = t;
                    visit(
                        idx + 1,
                        spent + t,
                        input,
                        p_min,
                        p_max,
                        denom,
                        cur,
                        best_lhs,
                    );
                }
            }
            visit(0, 0, input, p_min, p_max, denom, &mut stack, &mut best_lhs);
            assert!(
                got * denom >= best_lhs,
                "gain={got} denom={denom} < best_lhs={best_lhs}"
            );
        }

        // Infeasible range returns None.
        let mut small = [HullSeg { dx: 2, dy: -5 }];
        assert_eq!(greedy_hull_gain(&mut small, 3, 4), None);
        assert_eq!(greedy_hull_gain(&mut small, 2, 1), None);
    }

    #[test]
    fn greedy_hull_gain_returns_none_on_slope_mul_overflow() {
        let mut pos_overflow = [
            HullSeg {
                dx: 1,
                dy: i128::MAX / 2 + 1,
            },
            HullSeg { dx: 2, dy: 0 },
        ];
        assert_eq!(greedy_hull_gain(&mut pos_overflow, 0, 2), None);

        let mut neg_overflow = [
            HullSeg {
                dx: 1,
                dy: i128::MIN / 2 - 1,
            },
            HullSeg { dx: 2, dy: 0 },
        ];
        assert_eq!(greedy_hull_gain(&mut neg_overflow, 0, 2), None);
    }

    #[test]
    fn exact_bounds_fail_closed_on_negative_inputs() {
        let mut data = load_embedded_game_profile(VANILLA_PROFILE_ID).expect("vanilla");
        let base_weapon = data
            .weapons
            .iter()
            .find(|w| w.name == "Claymore" && w.affinity == "Standard")
            .unwrap()
            .clone();

        // weapon_base_div100_ceil rejects negative or non-finite base/damage_mult.
        let mut neg_base_weapon = base_weapon.clone();
        neg_base_weapon.base[0] = -10.0;
        assert_eq!(
            weapon_base_div100_ceil(&neg_base_weapon, 0, 1.0, BOX_BASE_SHIFT),
            None
        );
        assert_eq!(
            weapon_base_div100_ceil(&base_weapon, 0, -1.0, BOX_BASE_SHIFT),
            None
        );
        assert_eq!(
            weapon_base_div100_ceil(&base_weapon, 0, f32::NAN, BOX_BASE_SHIFT),
            None
        );
        assert_eq!(
            weapon_base_div100_ceil(&base_weapon, 0, f32::INFINITY, BOX_BASE_SHIFT),
            None
        );

        // uch_ar_base_bound rejects negative base and negative scaling.
        let mins = [16_u8; COMBAT_STAT_COUNT];
        let caps = [4_u8; COMBAT_STAT_COUNT];
        let active = [true; COMBAT_STAT_COUNT];
        assert_eq!(
            uch_ar_base_bound(
                &neg_base_weapon,
                25,
                &data,
                mins,
                caps,
                active,
                0,
                4,
                false,
                false
            ),
            None
        );
        let mut neg_scaling_weapon = base_weapon.clone();
        neg_scaling_weapon.scaling[0] = -0.5;
        assert_eq!(
            uch_ar_base_bound(
                &neg_scaling_weapon,
                25,
                &data,
                mins,
                caps,
                active,
                0,
                4,
                false,
                false
            ),
            None
        );

        // compute_ar_factor_q56 rejects negative scaling coefficients.
        let curve_max = [1_u64 << 32; COMBAT_STAT_COUNT];
        {
            let neg_corr = Correction::resolve(&neg_scaling_weapon, 25, &data).expect("correction");
            assert_eq!(compute_ar_factor_q56(&neg_corr, 0, &curve_max), None);
        }

        // compute_override_factor_q56 and accumulate_route_hit reject negative override terms.
        let mut row = data
            .aow_attack_rows
            .values()
            .flatten()
            .find(|r| {
                r.raw_name == "Wild Strikes - Loop [1]"
                    && r.overwrite_attack_element_correct_id.is_none()
            })
            .unwrap()
            .clone();
        let override_id = 999_999_usize;
        let mut scales = [[false; DAMAGE_TYPE_COUNT]; COMBAT_STAT_COUNT];
        scales[0][0] = true;
        let mut overwrite = [[None; DAMAGE_TYPE_COUNT]; COMBAT_STAT_COUNT];
        overwrite[0][0] = Some(-0.25);
        let mut influence = [[1.0_f32; DAMAGE_TYPE_COUNT]; COMBAT_STAT_COUNT];
        influence[0][0] = 1.0;
        data.attack_element_correct_ext.insert(
            override_id,
            crate::model::AttackElementCorrectExt {
                scales,
                overwrite,
                influence,
            },
        );
        row.overwrite_attack_element_correct_id = Some(override_id);
        let corr = Correction::resolve(&base_weapon, 25, &data).expect("correction");
        assert_eq!(
            compute_override_factor_q56(&corr, override_id, &row, &data, 0, &curve_max),
            None
        );

        // accumulate_route_hit rejects negative scaling, negative base, and negative override.
        let buff_ap = [0.0_f32; DAMAGE_TYPE_COUNT];
        let c_eff = [2_usize; COMBAT_STAT_COUNT];
        let mut b0 = 0_i128;
        let mut y = [[0_i128; 100]; COMBAT_STAT_COUNT];
        assert_eq!(
            accumulate_route_hit(
                &base_weapon,
                &row,
                false,
                &buff_ap,
                &corr,
                &data,
                mins,
                c_eff,
                false,
                &mut b0,
                &mut y,
            ),
            None
        );
        row.overwrite_attack_element_correct_id = None;
        let neg_corr = Correction::resolve(&neg_scaling_weapon, 25, &data).expect("correction");
        assert_eq!(
            accumulate_route_hit(
                &neg_scaling_weapon,
                &row,
                false,
                &buff_ap,
                &neg_corr,
                &data,
                mins,
                c_eff,
                false,
                &mut b0,
                &mut y,
            ),
            None
        );
        assert_eq!(
            accumulate_route_hit(
                &neg_base_weapon,
                &row,
                false,
                &buff_ap,
                &corr,
                &data,
                mins,
                c_eff,
                false,
                &mut b0,
                &mut y,
            ),
            None
        );
        let mut neg_mv_row = row.clone();
        neg_mv_row.motion_values[0] = -10.0;
        assert_eq!(
            accumulate_route_hit(
                &base_weapon,
                &neg_mv_row,
                false,
                &buff_ap,
                &corr,
                &data,
                mins,
                c_eff,
                false,
                &mut b0,
                &mut y,
            ),
            None
        );
    }
}
