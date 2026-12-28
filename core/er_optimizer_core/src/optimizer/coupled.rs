//! Integer keys for the coupled-stat enumeration (optimizer-math Section 5).
//!
//! Every coupled candidate's key is a sum of precomputed exact values: route parts read per
//! stat value, the separable AR and bleed deltas of the coupled stats, and the best completion
//! of its spend. Scaling one key component by a positive common denominator preserves its
//! order, so comparing the scaled integers selects the same allocation as exact rationals,
//! without a gcd per addition.

use num_bigint::{BigInt, Sign};
use num_integer::Integer;
use num_rational::BigRational;
use num_traits::Zero;

use super::{RelevantStatSearch, SearchProgress};
use crate::error::SearchError;
use crate::math::exact::{ExactRouteParts, ExactStatTable};
use crate::math::exact_value::ExactRational;
use crate::model::COMBAT_STAT_COUNT;

pub(super) type Combat = [u8; COMBAT_STAT_COUNT];
/// Components of an objective key: score, then four tie-break values.
pub(super) const KEY: usize = 5;

/// Where a key component's head comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Head {
    /// Coupled route damage: the first damaging hit or the full sequence.
    Route { first_hit: bool },
    /// Separable in the coupled stats: a base plus one delta per coupled stat.
    Separable,
}

/// One key component as exact or integer values; a candidate sums its constant, one entry of
/// each table, each corrected group's selection and the tail of its spend.
#[derive(Clone)]
pub(super) struct Component<T> {
    constant: T,
    tables: Vec<Table<T>>,
    corrected: Vec<Vec<Table<T>>>,
    tails: Vec<Option<T>>,
}

#[derive(Clone)]
struct Table<T> {
    stat: usize,
    raw_str: bool,
    offset: u16,
    values: Vec<T>,
}

/// Builds the five exact components. `deltas[stat][add]` is the separable key change of
/// raising one coupled stat by `add`; `tails[spent]` is the best completion of that spend.
/// Route tables keep only the values `reachable(stat, raw_str)` allows, and a table with one
/// reachable value outside a corrected group joins the constant.
pub(super) fn exact_components(
    heads: [Head; KEY],
    route: (&ExactRouteParts, &ExactRouteParts),
    separable_base: &[ExactRational; KEY],
    deltas: &[(usize, Vec<[ExactRational; KEY]>)],
    mins: Combat,
    tails: &[Option<[ExactRational; KEY]>],
    reachable: impl Fn(usize, bool) -> (u16, u16),
) -> Result<[Component<ExactRational>; KEY], String> {
    let restrict = |table: &ExactStatTable| {
        let (low, high) = reachable(table.stat, table.raw_str);
        let values = table
            .values
            .get(usize::from(low)..=usize::from(high))
            .ok_or_else(|| format!("route table for stat {} has no value {high}", table.stat))?;
        Ok::<_, String>(Table {
            stat: table.stat,
            raw_str: table.raw_str,
            offset: low,
            values: values.to_vec(),
        })
    };
    let mut components = Vec::with_capacity(KEY);
    for (component, head) in heads.into_iter().enumerate() {
        let tails = tails
            .iter()
            .map(|tail| tail.as_ref().map(|tail| tail[component].clone()))
            .collect();
        components.push(match head {
            Head::Route { first_hit } => {
                let parts = if first_hit { route.0 } else { route.1 };
                let mut constant = parts.constant.clone();
                let mut tables = Vec::new();
                for table in &parts.tables {
                    let table = restrict(table)?;
                    match table.values.as_slice() {
                        [value] => constant += value,
                        _ => tables.push(table),
                    }
                }
                Component {
                    constant,
                    tables,
                    corrected: parts
                        .corrected
                        .iter()
                        .map(|group| group.iter().map(restrict).collect())
                        .collect::<Result<_, _>>()?,
                    tails,
                }
            }
            Head::Separable => Component {
                constant: separable_base[component].clone(),
                tables: deltas
                    .iter()
                    .map(|(stat, values)| Table {
                        stat: *stat,
                        raw_str: true,
                        offset: u16::from(mins[*stat]),
                        values: values
                            .iter()
                            .map(|delta| delta[component].clone())
                            .collect(),
                    })
                    .collect(),
                corrected: Vec::new(),
                tails,
            },
        });
    }
    Ok(components
        .try_into()
        .ok()
        .expect("one component per key entry"))
}

/// Scales every value of each component by that component's least common denominator.
pub(super) fn normalize(components: &[Component<ExactRational>; KEY]) -> [Component<BigInt>; KEY] {
    std::array::from_fn(|index| {
        if let Some(fast) = normalize_component_fast_big(&components[index]) {
            return fast;
        }
        let component = components[index].map(&ExactRational::to_big);
        // Few distinct denominators recur across thousands of values.
        let mut denominators: Vec<&BigInt> =
            component.values().map(|value| value.denom()).collect();
        denominators.sort_unstable();
        denominators.dedup();
        let denominator = denominators
            .iter()
            .fold(BigInt::from(1), |lcm, denominator| lcm.lcm(denominator));
        let factors: Vec<(&BigInt, BigInt)> = denominators
            .into_iter()
            .map(|value| (value, &denominator / value))
            .collect();
        component.map(&|value: &BigRational| {
            let (_, factor) = factors
                .iter()
                .find(|(denominator, _)| *denominator == value.denom())
                .expect("every denominator was collected");
            value.numer() * factor
        })
    })
}

/// Scales every component directly into `I256` without allocating `BigRational` or `BigInt`
/// when all values are `ExactRational::Small` with power-of-two denominators or a `u128` LCM,
/// each component has at most 32 terms, and every scaled entry stays below `2^250`.
pub(super) fn normalize_i256_fast(
    components: &[Component<ExactRational>; KEY],
) -> Option<[Component<I256>; KEY]> {
    let mut normalized = Vec::with_capacity(KEY);
    for component in components {
        if component_terms(component) > 32 {
            return None;
        }
        let plan = fast_scale_plan(component)?;
        let scaled = match plan {
            ScalePlan::Dyadic { max_tz } => component.try_map(&|value: &ExactRational| {
                let small = value.small()?;
                let (n, d) = reduce_dyadic(*small.numer(), *small.denom());
                if n == 0 {
                    return Some(I256::zero());
                }
                I256::from_i128_shl(n, max_tz - d.trailing_zeros())
            })?,
            ScalePlan::General { lcm } => component.try_map(&|value: &ExactRational| {
                let small = value.small()?;
                let (n, d) = reduce_small(*small.numer(), *small.denom());
                if n == 0 {
                    return Some(I256::zero());
                }
                I256::from_i128_mul_u128(n, lcm / d)
            })?,
        };
        normalized.push(scaled);
    }
    normalized.try_into().ok()
}

enum ScalePlan {
    Dyadic { max_tz: u32 },
    General { lcm: u128 },
}

fn reduce_dyadic(numer: i128, denom: i128) -> (i128, u128) {
    if numer == 0 {
        return (0, 1);
    }
    let d = denom as u128;
    let tz = numer
        .unsigned_abs()
        .trailing_zeros()
        .min(d.trailing_zeros());
    (numer >> tz, d >> tz)
}

fn reduce_small(numer: i128, denom: i128) -> (i128, u128) {
    if numer == 0 {
        return (0, 1);
    }
    let d = denom as u128;
    let tz = numer
        .unsigned_abs()
        .trailing_zeros()
        .min(d.trailing_zeros());
    let n = numer >> tz;
    let d = d >> tz;
    if d.is_power_of_two() {
        return (n, d);
    }
    let g = n.unsigned_abs().gcd(&d);
    if g > 1 {
        let sign = if n < 0 { -1_i128 } else { 1_i128 };
        return (sign * ((n.unsigned_abs() / g) as i128), d / g);
    }
    (n, d)
}

fn checked_lcm_u128(a: u128, b: u128) -> Option<u128> {
    if a == 0 || b == 0 {
        return Some(0);
    }
    let g = a.gcd(&b);
    (a / g).checked_mul(b)
}

fn fast_scale_plan(component: &Component<ExactRational>) -> Option<ScalePlan> {
    let mut all_dyadic = true;
    let mut max_tz = 0_u32;
    let mut denominators: Vec<u128> = Vec::new();
    for value in component.values() {
        let small = value.small()?;
        let (n, d) = reduce_small(*small.numer(), *small.denom());
        if n == 0 || d == 1 {
            continue;
        }
        if d.is_power_of_two() {
            let tz = d.trailing_zeros();
            if tz > max_tz {
                max_tz = tz;
            }
            if !all_dyadic && !denominators.contains(&d) {
                denominators.push(d);
            }
        } else {
            if all_dyadic {
                all_dyadic = false;
                if max_tz > 0 {
                    denominators.push(1_u128 << max_tz);
                }
            }
            if !denominators.contains(&d) {
                denominators.push(d);
            }
        }
    }
    if all_dyadic {
        return Some(ScalePlan::Dyadic { max_tz });
    }
    let mut lcm = 1_u128;
    for d in denominators {
        lcm = checked_lcm_u128(lcm, d)?;
    }
    Some(ScalePlan::General { lcm })
}

fn normalize_component_fast_big(component: &Component<ExactRational>) -> Option<Component<BigInt>> {
    match fast_scale_plan(component)? {
        ScalePlan::Dyadic { max_tz } => component.try_map(&|value: &ExactRational| {
            let small = value.small()?;
            let (n, d) = reduce_dyadic(*small.numer(), *small.denom());
            Some(shl_i128_to_big(n, max_tz - d.trailing_zeros()))
        }),
        ScalePlan::General { lcm } => component.try_map(&|value: &ExactRational| {
            let small = value.small()?;
            let (n, d) = reduce_small(*small.numer(), *small.denom());
            Some(i128_mul_u128_to_big(n, lcm / d))
        }),
    }
}

fn shl_i128_to_big(value: i128, shift: u32) -> BigInt {
    if value == 0 {
        return Zero::zero();
    }
    if shift == 0 {
        return BigInt::from(value);
    }
    if shift < 127 && value.unsigned_abs() <= (i128::MAX as u128) >> shift {
        return BigInt::from(value << shift);
    }
    BigInt::from(value) << (shift as usize)
}

fn i128_mul_u128_to_big(value: i128, factor: u128) -> BigInt {
    if value == 0 || factor == 0 {
        return Zero::zero();
    }
    let (hi, lo) = mul_u128_wide(value.unsigned_abs(), factor);
    if hi == 0 && lo <= i128::MAX as u128 {
        let magnitude = lo as i128;
        return BigInt::from(if value < 0 { -magnitude } else { magnitude });
    }
    let sign = if value < 0 { Sign::Minus } else { Sign::Plus };
    let limbs = [
        lo as u32,
        (lo >> 32) as u32,
        (lo >> 64) as u32,
        (lo >> 96) as u32,
        hi as u32,
        (hi >> 32) as u32,
        (hi >> 64) as u32,
        (hi >> 96) as u32,
    ];
    BigInt::from_slice(sign, &limbs)
}

fn mul_u128_wide(a: u128, b: u128) -> (u128, u128) {
    let a_lo = a & 0xFFFF_FFFF_FFFF_FFFF;
    let a_hi = a >> 64;
    let b_lo = b & 0xFFFF_FFFF_FFFF_FFFF;
    let b_hi = b >> 64;

    let ll = a_lo * b_lo;
    let lh = a_lo * b_hi;
    let hl = a_hi * b_lo;
    let hh = a_hi * b_hi;

    let mid = (ll >> 64) + (lh & 0xFFFF_FFFF_FFFF_FFFF) + (hl & 0xFFFF_FFFF_FFFF_FFFF);
    let lo = (ll & 0xFFFF_FFFF_FFFF_FFFF) | (mid << 64);
    let hi = hh + (lh >> 64) + (hl >> 64) + (mid >> 64);
    (hi, lo)
}

fn component_terms<T>(component: &Component<T>) -> usize {
    2 + component.tables.len() + component.corrected.iter().map(Vec::len).sum::<usize>()
}

impl<T> Component<T> {
    fn values(&self) -> impl Iterator<Item = &T> {
        std::iter::once(&self.constant)
            .chain(self.tables.iter().flat_map(|table| &table.values))
            .chain(
                self.corrected
                    .iter()
                    .flatten()
                    .flat_map(|table| &table.values),
            )
            .chain(self.tails.iter().flatten())
    }

    fn map<U>(&self, convert: &impl Fn(&T) -> U) -> Component<U> {
        let table = |table: &Table<T>| Table {
            stat: table.stat,
            raw_str: table.raw_str,
            offset: table.offset,
            values: table.values.iter().map(convert).collect(),
        };
        Component {
            constant: convert(&self.constant),
            tables: self.tables.iter().map(table).collect(),
            corrected: self
                .corrected
                .iter()
                .map(|group| group.iter().map(table).collect())
                .collect(),
            tails: self
                .tails
                .iter()
                .map(|tail| tail.as_ref().map(convert))
                .collect(),
        }
    }

    fn try_map<U>(&self, convert: &impl Fn(&T) -> Option<U>) -> Option<Component<U>> {
        let table = |table: &Table<T>| {
            Some(Table {
                stat: table.stat,
                raw_str: table.raw_str,
                offset: table.offset,
                values: table
                    .values
                    .iter()
                    .map(convert)
                    .collect::<Option<Vec<_>>>()?,
            })
        };
        Some(Component {
            constant: convert(&self.constant)?,
            tables: self.tables.iter().map(table).collect::<Option<Vec<_>>>()?,
            corrected: self
                .corrected
                .iter()
                .map(|group| group.iter().map(table).collect::<Option<Vec<_>>>())
                .collect::<Option<Vec<_>>>()?,
            tails: self
                .tails
                .iter()
                .map(|tail| match tail {
                    Some(tail) => convert(tail).map(Some),
                    None => Some(None),
                })
                .collect::<Option<Vec<_>>>()?,
        })
    }
}

/// The same components as 256-bit integers, when no candidate's sum can overflow: every value
/// stays below 2^250 and a key component adds at most 32 of them, so sums stay below 2^255.
pub(super) fn narrow(components: &[Component<BigInt>; KEY]) -> Option<[Component<I256>; KEY]> {
    let mut narrowed = Vec::with_capacity(KEY);
    for component in components {
        if component_terms(component) > 32 {
            return None;
        }
        narrowed.push(component.try_map(&I256::from_big)?);
    }
    narrowed.try_into().ok()
}

/// Integer operations the candidate keys need.
pub(super) trait KeyInt: Clone + Ord {
    fn zero() -> Self;
    fn add(&mut self, other: &Self);
}

impl KeyInt for BigInt {
    fn zero() -> Self {
        Zero::zero()
    }

    fn add(&mut self, other: &Self) {
        *self += other;
    }
}

/// A two's-complement 256-bit integer with exact addition and order; callers keep sums in
/// range (see `narrow`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct I256 {
    // Field order makes the derived order signed on `hi`, then unsigned on `lo`.
    hi: i128,
    lo: u128,
}

const MAX_MAG_HI_EXCLUSIVE: u128 = 1_u128 << 122; // 2^250 / 2^128

impl I256 {
    fn from_magnitude(mag_hi: u128, mag_lo: u128, negative: bool) -> Option<Self> {
        if mag_hi >= MAX_MAG_HI_EXCLUSIVE {
            return None;
        }
        if !negative || (mag_hi == 0 && mag_lo == 0) {
            return Some(Self {
                hi: mag_hi as i128,
                lo: mag_lo,
            });
        }
        let lo = (!mag_lo).wrapping_add(1);
        Some(Self {
            hi: (!(mag_hi as i128)).wrapping_add(i128::from(lo == 0)),
            lo,
        })
    }

    fn from_i128_shl(value: i128, shift: u32) -> Option<Self> {
        if value == 0 {
            return Some(Self::zero());
        }
        let mag = value.unsigned_abs();
        let (mag_hi, mag_lo) = if shift == 0 {
            (0, mag)
        } else if shift < 128 {
            (mag >> (128 - shift), mag << shift)
        } else if shift < 250 {
            if (mag >> (250 - shift)) != 0 {
                return None;
            }
            (mag << (shift - 128), 0)
        } else {
            return None;
        };
        Self::from_magnitude(mag_hi, mag_lo, value < 0)
    }

    fn from_i128_mul_u128(value: i128, factor: u128) -> Option<Self> {
        if value == 0 || factor == 0 {
            return Some(Self::zero());
        }
        let (hi, lo) = mul_u128_wide(value.unsigned_abs(), factor);
        Self::from_magnitude(hi, lo, value < 0)
    }

    fn from_big(value: &BigInt) -> Option<Self> {
        if value.bits() > 250 {
            return None;
        }
        let digits = value.magnitude().to_u64_digits();
        let digit = |index: usize| u128::from(digits.get(index).copied().unwrap_or(0));
        Self::from_magnitude(
            digit(2) | digit(3) << 64,
            digit(0) | digit(1) << 64,
            value.sign() == Sign::Minus,
        )
    }
}

impl KeyInt for I256 {
    fn zero() -> Self {
        Self { hi: 0, lo: 0 }
    }

    fn add(&mut self, other: &Self) {
        let (lo, carry) = self.lo.overflowing_add(other.lo);
        self.hi = self
            .hi
            .wrapping_add(other.hi)
            .wrapping_add(i128::from(carry));
        self.lo = lo;
    }
}

/// The best coupled allocation under these keys: the largest key, then the smaller combat.
/// `completions[spent]` holds the combat that completes each coupled spend.
pub(super) fn best_allocation<T: KeyInt, P: SearchProgress>(
    components: &[Component<T>; KEY],
    enumerated: &RelevantStatSearch,
    coupled: &[usize],
    completions: &[Option<Combat>],
    effective_str: impl Fn(u8) -> u16,
    progress: &mut P,
) -> Result<Option<Combat>, SearchError> {
    let mut best: Option<([T; KEY], Combat)> = None;
    let mut error = None;
    let mut current = enumerated.mins;
    // Uncoupled stats are filled like inactive ones here; only the coupled values are used.
    enumerated.visit(&mut current, |filled| {
        let candidate =
            progress.poll().and_then(|()| {
                let mut allocation = enumerated.mins;
                for &stat in coupled {
                    allocation[stat] = filled[stat];
                }
                let spent = coupled
                    .iter()
                    .map(|&stat| usize::from(allocation[stat] - enumerated.mins[stat]))
                    .sum::<usize>();
                let completion =
                    completions.get(spent).copied().flatten().ok_or_else(|| {
                        "feasible coupled allocation has no completion".to_string()
                    })?;
                let effective = effective_str(allocation[0]);
                let eval_component = |component: &Component<T>| -> Result<T, String> {
                    let mut sum = component.constant.clone();
                    for table in &component.tables {
                        sum.add(table_value(table, &allocation, effective)?);
                    }
                    for group in &component.corrected {
                        add_corrected_group(&mut sum, group, &allocation, effective)?;
                    }
                    sum.add(component.tails[spent].as_ref().ok_or_else(|| {
                        "feasible coupled allocation has no completion".to_string()
                    })?);
                    Ok(sum)
                };
                let build_combat = || {
                    let mut combat = completion;
                    for &stat in coupled {
                        combat[stat] = allocation[stat];
                    }
                    combat
                };
                match best.as_ref() {
                    None => {
                        let mut key: [Option<T>; KEY] = [const { None }; KEY];
                        for (slot, component) in key.iter_mut().zip(components) {
                            *slot = Some(eval_component(component)?);
                        }
                        let key = key.map(|slot| slot.expect("evaluated every key component"));
                        Ok(Some((key, build_combat())))
                    }
                    Some((best_key, best_combat)) => {
                        let mut key: [Option<T>; KEY] = [const { None }; KEY];
                        let mut ordering = std::cmp::Ordering::Equal;
                        for (index, component) in components.iter().enumerate() {
                            let value = eval_component(component)?;
                            if ordering == std::cmp::Ordering::Equal {
                                ordering = value.cmp(&best_key[index]);
                                if ordering == std::cmp::Ordering::Less {
                                    return Ok(None);
                                }
                            }
                            key[index] = Some(value);
                        }
                        let combat = build_combat();
                        if ordering == std::cmp::Ordering::Greater || combat < *best_combat {
                            let key = key.map(|slot| slot.expect("evaluated every key component"));
                            Ok(Some((key, combat)))
                        } else {
                            Ok(None)
                        }
                    }
                }
            });
        match candidate {
            Ok(Some(next)) => {
                best = Some(next);
                true
            }
            Ok(None) => true,
            Err(failure) => {
                error = Some(failure);
                false
            }
        }
    });
    if let Some(error) = error {
        return Err(error);
    }
    Ok(best.map(|(_, combat)| combat))
}

fn add_corrected_group<T: KeyInt>(
    sum: &mut T,
    group: &[Table<T>],
    allocation: &Combat,
    effective_str: u16,
) -> Result<(), String> {
    if group.is_empty() {
        return Ok(());
    }
    let zero = T::zero();
    if group.len() <= COMBAT_STAT_COUNT {
        let mut cached: [Option<&T>; COMBAT_STAT_COUNT] = [None; COMBAT_STAT_COUNT];
        let mut minimum: Option<&T> = None;
        for (slot, table) in cached.iter_mut().zip(group) {
            let value = table_value(table, allocation, effective_str)?;
            if minimum.is_none_or(|current| value < current) {
                minimum = Some(value);
            }
            *slot = Some(value);
        }
        match minimum {
            Some(minimum) if *minimum < zero => sum.add(minimum),
            Some(_) => {
                for value in cached.into_iter().take(group.len()).flatten() {
                    sum.add(value);
                }
            }
            None => {}
        }
        return Ok(());
    }
    let mut cached = Vec::with_capacity(group.len());
    let mut minimum: Option<&T> = None;
    for table in group {
        let value = table_value(table, allocation, effective_str)?;
        if minimum.is_none_or(|current| value < current) {
            minimum = Some(value);
        }
        cached.push(value);
    }
    match minimum {
        Some(minimum) if *minimum < zero => sum.add(minimum),
        Some(_) => {
            for value in cached {
                sum.add(value);
            }
        }
        None => {}
    }
    Ok(())
}

fn table_value<'a, T>(
    table: &'a Table<T>,
    allocation: &Combat,
    effective_str: u16,
) -> Result<&'a T, String> {
    let value = if table.stat == 0 && !table.raw_str {
        effective_str
    } else {
        u16::from(allocation[table.stat])
    };
    value
        .checked_sub(table.offset)
        .and_then(|index| table.values.get(usize::from(index)))
        .ok_or_else(|| format!("coupled key table has no value for stat {}", table.stat))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_integers_add_and_order_like_big_integers() {
        let samples: Vec<BigInt> = [
            "0",
            "1",
            "-1",
            "340282366920938463463374607431768211455",
            "-340282366920938463463374607431768211456",
            "123456789012345678901234567890123456789012345678901234567890",
            "-987654321098765432109876543210987654321098765432109876543210",
            "1809251394333065553493296640760748560207343510400633813116524750123642650623",
        ]
        .iter()
        .map(|text| text.parse().unwrap())
        .collect();
        for left in &samples {
            for right in &samples {
                let (Some(mut wide), Some(other)) = (I256::from_big(left), I256::from_big(right))
                else {
                    assert!(left.bits() > 250 || right.bits() > 250);
                    continue;
                };
                assert_eq!(wide.cmp(&other), left.cmp(right), "{left} vs {right}");
                let sum = left + right;
                if sum.bits() <= 250 {
                    wide.add(&other);
                    assert_eq!(Some(wide), I256::from_big(&sum), "{left} + {right}");
                }
            }
        }
        assert!(I256::from_big(&(BigInt::from(1) << 251)).is_none());
    }

    #[test]
    fn wide_integers_fast_constructors_match_big_integers() {
        let shift_values = [0_i128, 1, -1, 7, -42, i128::MAX, i128::MIN + 1];
        let shifts = [
            0_u32, 1, 63, 64, 122, 123, 126, 127, 128, 129, 249, 250, 255,
        ];
        for value in shift_values {
            for shift in shifts {
                let expected_big = BigInt::from(value) << (shift as usize);
                assert_eq!(
                    I256::from_i128_shl(value, shift),
                    I256::from_big(&expected_big),
                    "value={value} shift={shift}"
                );
            }
        }

        let mul_values = [
            0_i128,
            1,
            -1,
            123_456_789,
            -987_654_321,
            i128::MAX,
            i128::MIN + 1,
        ];
        let factors = [
            0_u128,
            1,
            2,
            3,
            (1_u128 << 64) - 1,
            1_u128 << 64,
            (1_u128 << 122) - 1,
            1_u128 << 122,
            1_u128 << 123,
            u128::MAX,
        ];
        for value in mul_values {
            for factor in factors {
                let expected_big = BigInt::from(value) * BigInt::from(factor);
                assert_eq!(
                    I256::from_i128_mul_u128(value, factor),
                    I256::from_big(&expected_big),
                    "value={value} factor={factor}"
                );
            }
        }
    }

    fn oracle_normalize(components: &[Component<ExactRational>; KEY]) -> [Component<BigInt>; KEY] {
        std::array::from_fn(|index| {
            let component = components[index].map(&ExactRational::to_big);
            let mut denominators: Vec<&BigInt> =
                component.values().map(|value| value.denom()).collect();
            denominators.sort_unstable();
            denominators.dedup();
            let denominator = denominators
                .iter()
                .fold(BigInt::from(1), |lcm, denominator| lcm.lcm(denominator));
            let factors: Vec<(&BigInt, BigInt)> = denominators
                .into_iter()
                .map(|value| (value, &denominator / value))
                .collect();
            component.map(&|value: &BigRational| {
                let (_, factor) = factors
                    .iter()
                    .find(|(denominator, _)| *denominator == value.denom())
                    .expect("every denominator was collected");
                value.numer() * factor
            })
        })
    }

    fn exact(numer: i128, denom: i128) -> ExactRational {
        ExactRational::new_raw(BigInt::from(numer), BigInt::from(denom))
    }

    fn assert_components_eq<T: PartialEq + std::fmt::Debug>(
        actual: &[Component<T>; KEY],
        expected: &[Component<T>; KEY],
    ) {
        for index in 0..KEY {
            assert_eq!(actual[index].constant, expected[index].constant);
            assert_eq!(actual[index].tables.len(), expected[index].tables.len());
            for (a, b) in actual[index].tables.iter().zip(&expected[index].tables) {
                assert_eq!(a.values, b.values);
            }
            assert_eq!(
                actual[index].corrected.len(),
                expected[index].corrected.len()
            );
            for (ga, gb) in actual[index]
                .corrected
                .iter()
                .zip(&expected[index].corrected)
            {
                assert_eq!(ga.len(), gb.len());
                for (a, b) in ga.iter().zip(gb) {
                    assert_eq!(a.values, b.values);
                }
            }
            assert_eq!(actual[index].tails, expected[index].tails);
        }
    }

    #[test]
    fn fast_normalize_matches_big_oracle_and_falls_back_on_overflow() {
        let dyadic_comp = Component {
            constant: exact(3, 8),
            tables: vec![Table {
                stat: 0,
                raw_str: true,
                offset: 10,
                // Includes unreduced 2/4 and negative/zero values.
                values: vec![exact(0, 1), exact(2, 4), exact(-5, 16), exact(7, 2)],
            }],
            corrected: vec![vec![Table {
                stat: 1,
                raw_str: true,
                offset: 10,
                values: vec![exact(-1, 32), exact(3, 4)],
            }]],
            tails: vec![Some(exact(1, 4)), None],
        };
        let general_comp = Component {
            constant: exact(1, 6),
            tables: vec![Table {
                stat: 0,
                raw_str: true,
                offset: 10,
                // Includes unreduced 6/9 -> 2/3, dyadic 1/8, and odd denom 5/7.
                values: vec![exact(6, 9), exact(-1, 8), exact(5, 7), exact(0, 5)],
            }],
            corrected: Vec::new(),
            tails: vec![Some(exact(2, 15)), Some(exact(-3, 14))],
        };
        let components: [Component<ExactRational>; KEY] = [
            dyadic_comp.clone(),
            general_comp.clone(),
            dyadic_comp,
            general_comp,
            Component {
                constant: ExactRational::zero(),
                tables: Vec::new(),
                corrected: Vec::new(),
                tails: vec![Some(ExactRational::zero())],
            },
        ];

        let expected = oracle_normalize(&components);
        let actual = normalize(&components);
        assert_components_eq(&actual, &expected);

        let expected_wide = narrow(&expected).expect("oracle components fit in I256");
        let actual_wide =
            normalize_i256_fast(&components).expect("small components take fast I256 path");
        assert_components_eq(&actual_wide, &expected_wide);

        // Overflow fallback: exact value needing >= 2^250 after scaling returns None in fast path
        // while `normalize` still produces exact BigInt values.
        let mut overflow = components.clone();
        overflow[0].constant = exact(i128::MAX, 1);
        overflow[0].tables[0].values[0] = exact(1, 1_i128 << 124);
        assert!(normalize_i256_fast(&overflow).is_none());
        assert!(narrow(&normalize(&overflow)).is_none());
        assert_components_eq(&normalize(&overflow), &oracle_normalize(&overflow));

        // Non-Small fallback: ExactRational::Big forces oracle path cleanly.
        let mut with_big = components.clone();
        with_big[1].constant = ExactRational::from_integer(BigInt::from(1) << 130);
        assert!(normalize_i256_fast(&with_big).is_none());
        assert_components_eq(&normalize(&with_big), &oracle_normalize(&with_big));

        // Terms > 32 fallback: fast I256 path rejects just like `narrow`.
        let mut many_terms = components;
        many_terms[0].tables = (0..31)
            .map(|_| Table {
                stat: 0,
                raw_str: true,
                offset: 10,
                values: vec![exact(1, 2)],
            })
            .collect();
        assert!(normalize_i256_fast(&many_terms).is_none());
        assert!(narrow(&normalize(&many_terms)).is_none());
    }

    #[test]
    fn best_allocation_short_circuits_ties_and_handles_corrected_groups() {
        struct NoopProgress;
        impl SearchProgress for NoopProgress {
            fn advance(
                &mut self,
                _checked_delta: u64,
                _eligible_delta: u64,
                _best_score: Option<f32>,
            ) -> Result<(), SearchError> {
                Ok(())
            }

            fn is_cancelled(&self) -> bool {
                false
            }

            fn poll(&mut self) -> Result<(), SearchError> {
                Ok(())
            }
        }

        let mins: Combat = [10, 10, 10, 10, 10];
        let mut maxs: Combat = mins;
        maxs[0] = 12;
        maxs[1] = 11;
        // Inactive stat 2 has capacity 2 so every (str, dex) with spent <= 2 is feasible.
        maxs[2] = 12;
        let enumerated = RelevantStatSearch {
            mins,
            maxs,
            active: [true, true, false, false, false],
            remaining_free: 2,
            candidate_count: 5,
        };
        let coupled = [0_usize, 1_usize];
        let completions = [
            Some([10, 10, 10, 10, 10]),
            Some([10, 10, 10, 10, 10]),
            Some([10, 10, 10, 10, 10]),
        ];

        // Component 0 ties for all candidates; component 1 ties for (11,10) and (10,11);
        // component 4 selects (10,11) over (11,10).
        // Component 0 also has a corrected group with a negative branch selecting min,
        // and a non-negative branch summing all entries (plus a 6-table group for Vec fallback).
        let zero_tbl = |stat: usize, values: Vec<ExactRational>| Table {
            stat,
            raw_str: true,
            offset: 10,
            values,
        };
        let comp0 = Component {
            constant: exact(10, 1),
            tables: Vec::new(),
            corrected: vec![
                vec![
                    zero_tbl(0, vec![exact(-3, 2), exact(1, 2), exact(2, 1)]),
                    zero_tbl(1, vec![exact(4, 1), exact(-1, 2)]),
                ],
                // > COMBAT_STAT_COUNT (6 tables) exercises Vec fallback in add_corrected_group.
                (0..6)
                    .map(|i| zero_tbl(i % 2, vec![exact(1, 4); if i % 2 == 0 { 3 } else { 2 }]))
                    .collect(),
            ],
            tails: vec![Some(exact(0, 1)), Some(exact(0, 1)), Some(exact(0, 1))],
        };
        let tie_breaker_comp = |str_vals: [i128; 3], dex_vals: [i128; 2]| Component {
            constant: exact(0, 1),
            tables: vec![
                zero_tbl(0, str_vals.into_iter().map(|n| exact(n, 1)).collect()),
                zero_tbl(1, dex_vals.into_iter().map(|n| exact(n, 1)).collect()),
            ],
            corrected: Vec::new(),
            tails: vec![Some(exact(0, 1)), Some(exact(0, 1)), Some(exact(0, 1))],
        };
        // Make comp0 constant across all feasible (str, dex) with str+dex <= 12 by resetting to 0
        // in a separate tie-test below; first verify corrected-group negative min vs positive sum.
        let neg_group_components: [Component<ExactRational>; KEY] = [
            comp0,
            tie_breaker_comp([0, 0, 0], [0, 0]),
            tie_breaker_comp([0, 0, 0], [0, 0]),
            tie_breaker_comp([0, 0, 0], [0, 0]),
            tie_breaker_comp([0, 0, 0], [0, 0]),
        ];
        // Hand-check comp0 value for every feasible (str, dex):
        // (10,10): group1 = min(-3/2, 4) = -3/2; group2 = 6*(1/4) = 3/2 -> total 10
        // (10,11): group1 = min(-3/2, -1/2) = -3/2; group2 = 3/2 -> total 10
        // (11,10): group1 = sum(1/2, 4) = 9/2; group2 = 3/2 -> total 16
        // (11,11): group1 = min(1/2, -1/2) = -1/2; group2 = 3/2 -> total 11
        // (12,10): group1 = sum(2, 4) = 6; group2 = 3/2 -> total 17.5  <-- WINNER!
        let big_norm = normalize(&neg_group_components);
        let wide_norm = normalize_i256_fast(&neg_group_components).unwrap();
        let best_big = best_allocation(
            &big_norm,
            &enumerated,
            &coupled,
            &completions,
            u16::from,
            &mut NoopProgress,
        )
        .unwrap();
        let best_wide = best_allocation(
            &wide_norm,
            &enumerated,
            &coupled,
            &completions,
            u16::from,
            &mut NoopProgress,
        )
        .unwrap();
        assert_eq!(best_big, Some([12, 10, 10, 10, 10]));
        assert_eq!(best_wide, best_big);

        // Now force exact ties on components 0..4 and break on component 4.
        let tie_components: [Component<ExactRational>; KEY] = [
            tie_breaker_comp([0, 0, 0], [0, 0]),
            tie_breaker_comp([0, 1, 0], [1, 0]),
            tie_breaker_comp([0, 0, 0], [0, 0]),
            tie_breaker_comp([0, 0, 0], [0, 0]),
            tie_breaker_comp([0, 1, 0], [0, 2]),
        ];
        // Comp1 peaks at (11,10) with 2 and (10,11) with 1 -> WAIT: make (11,10) and (10,11) tie!
        let mut tie_components = tie_components;
        tie_components[1] = tie_breaker_comp([0, 1, 0], [0, 1]);
        // (10,10): [0,0,0,0,0]; (11,10): [0,1,0,0,1]; (10,11): [0,1,0,0,2]; (11,11): [0,2,0,0,3]
        // Restrict inactive capacity to 0 and remaining_free to 1 so only (11,10) and (10,11) are feasible.
        let mut tie_maxs = mins;
        tie_maxs[0] = 12;
        tie_maxs[1] = 11;
        let tie_search = RelevantStatSearch {
            maxs: tie_maxs,
            remaining_free: 1,
            candidate_count: 2,
            ..enumerated
        };
        let tie_big = best_allocation(
            &normalize(&tie_components),
            &tie_search,
            &coupled,
            &completions[..2],
            u16::from,
            &mut NoopProgress,
        )
        .unwrap();
        let tie_wide = best_allocation(
            &normalize_i256_fast(&tie_components).unwrap(),
            &tie_search,
            &coupled,
            &completions[..2],
            u16::from,
            &mut NoopProgress,
        )
        .unwrap();
        assert_eq!(tie_big, Some([10, 11, 10, 10, 10]));
        assert_eq!(tie_wide, tie_big);
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    const BOUND_TERM: I256 = I256 {
        hi: (1_i128 << 122) - 1,
        lo: u128::MAX,
    };
    const NEG_BOUND_TERM: I256 = I256 {
        hi: -(1_i128 << 122),
        lo: 1,
    };

    fn i256_add(mut left: I256, right: I256) -> I256 {
        left.add(&right);
        left
    }

    fn i256_neg(value: I256) -> I256 {
        let lo = (!value.lo).wrapping_add(1);
        I256 {
            hi: (!value.hi).wrapping_add(i128::from(lo == 0)),
            lo,
        }
    }

    fn k_times_bound(k: u8) -> I256 {
        if k == 0 {
            return I256::zero();
        }
        let hi = ((u128::from(k) << 122) - 1) as i128;
        let lo = 0_u128.wrapping_sub(u128::from(k));
        I256 { hi, lo }
    }

    #[kani::proof]
    fn proof_i256_ring_and_ord() {
        let a = I256 {
            hi: kani::any(),
            lo: kani::any(),
        };
        let b = I256 {
            hi: kani::any(),
            lo: kani::any(),
        };
        let c = I256 {
            hi: kani::any(),
            lo: kani::any(),
        };
        let z = I256::zero();

        // Ord axioms.
        assert_eq!(a.cmp(&a), std::cmp::Ordering::Equal);
        assert_eq!(a.cmp(&b), b.cmp(&a).reverse());
        if a <= b && b <= c {
            assert!(a <= c);
            if a < b || b < c {
                assert!(a < c);
            }
        }

        // Abelian group axioms for wrapping two's-complement addition.
        assert_eq!(i256_add(a, z), a);
        assert_eq!(i256_add(z, a), a);
        assert_eq!(i256_add(a, b), i256_add(b, a));
        assert_eq!(i256_add(i256_add(a, b), c), i256_add(a, i256_add(b, c)));
    }

    #[kani::proof]
    fn proof_i256_add_32_terms_no_overflow() {
        let k: u8 = kani::any();
        kani::assume(k < 32);
        let acc = I256 {
            hi: kani::any(),
            lo: kani::any(),
        };
        let x = I256 {
            hi: kani::any(),
            lo: kani::any(),
        };

        let k_bound = k_times_bound(k);
        let neg_k_bound = i256_neg(k_bound);
        kani::assume(acc >= neg_k_bound && acc <= k_bound);
        kani::assume(x >= NEG_BOUND_TERM && x <= BOUND_TERM);

        let sum = i256_add(acc, x);
        let next_bound = k_times_bound(k + 1);
        let neg_next_bound = i256_neg(next_bound);
        assert!(sum >= neg_next_bound && sum <= next_bound);
        assert!(!(sum.hi == i128::MIN && sum.lo == 0));

        let z = I256::zero();
        if x > z {
            assert!(sum > acc);
        } else if x < z {
            assert!(sum < acc);
        } else {
            assert_eq!(sum, acc);
        }
    }

    #[kani::proof]
    fn proof_i256_add_monotone_bounded() {
        let a = I256 {
            hi: kani::any(),
            lo: kani::any(),
        };
        let b = I256 {
            hi: kani::any(),
            lo: kani::any(),
        };
        let c = I256 {
            hi: kani::any(),
            lo: kani::any(),
        };
        kani::assume(a >= NEG_BOUND_TERM && a <= BOUND_TERM);
        kani::assume(b >= NEG_BOUND_TERM && b <= BOUND_TERM);
        kani::assume(c >= NEG_BOUND_TERM && c <= BOUND_TERM);

        let ac = i256_add(a, c);
        let bc = i256_add(b, c);
        assert_eq!(a < b, ac < bc);
        assert_eq!(a == b, ac == bc);
    }
}
