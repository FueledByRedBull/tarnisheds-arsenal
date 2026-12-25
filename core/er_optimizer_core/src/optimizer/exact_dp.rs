use std::cmp::Ordering;
use std::ops::Add;

use num_bigint::BigInt;
use num_integer::Integer;
use num_rational::{BigRational, Ratio};
use num_traits::{One, Signed, ToPrimitive, Zero};

use crate::error::SearchError;
use crate::math::exact_value::ExactRational;
use crate::model::COMBAT_STAT_COUNT;

type Combat = [u8; COMBAT_STAT_COUNT];
type Key<I, const N: usize> = [I; N];
type Additions = [Vec<Vec<u8>>; COMBAT_STAT_COUNT];
type BigKey<const N: usize> = Key<BigInt, N>;
type BigDeltas<const N: usize> = [Vec<BigKey<N>>; COMBAT_STAT_COUNT];
type SmallKey<const N: usize> = Key<i128, N>;
type SmallDeltas<const N: usize> = [Vec<SmallKey<N>>; COMBAT_STAT_COUNT];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DpResult {
    pub combat: Vec<Option<Combat>>,
    pub additions: Additions,
    pub ranks: Vec<Option<usize>>,
}

#[allow(clippy::too_many_arguments)]
pub fn solve<const N: usize>(
    base: &[BigRational; N],
    deltas: &[Vec<[BigRational; N]>; COMBAT_STAT_COUNT],
    mins: Combat,
    active: [bool; COMBAT_STAT_COUNT],
    budget: usize,
    primary_only: bool,
    allowed: Option<&Additions>,
    should_continue: &mut impl FnMut() -> bool,
) -> Result<DpResult, SearchError> {
    let slots = budget
        .checked_add(1)
        .ok_or_else(|| "exact DP budget is too large".to_string())?;
    check_continue(should_continue)?;
    let normalized = normalize(base, deltas, active, slots, should_continue)?;
    if normalized.fits_i128 {
        let (base, deltas) = to_i128(&normalized)?;
        run_dp(
            base,
            deltas,
            mins,
            active,
            budget,
            primary_only,
            primary_only,
            allowed,
            should_continue,
        )
    } else {
        run_dp(
            normalized.base,
            normalized.deltas,
            mins,
            active,
            budget,
            primary_only,
            primary_only,
            allowed,
            should_continue,
        )
    }
}

#[allow(clippy::too_many_arguments)]
pub fn solve_exact<const N: usize>(
    base: &[ExactRational; N],
    deltas: &[Vec<[ExactRational; N]>; COMBAT_STAT_COUNT],
    mins: Combat,
    active: [bool; COMBAT_STAT_COUNT],
    budget: usize,
    primary_only: bool,
    allowed: Option<&Additions>,
    should_continue: &mut impl FnMut() -> bool,
) -> Result<DpResult, SearchError> {
    let slots = budget
        .checked_add(1)
        .ok_or_else(|| "exact DP budget is too large".to_string())?;
    check_continue(should_continue)?;
    let Some((base, deltas)) = normalize_small(base, deltas, active, slots, should_continue)?
    else {
        let base = std::array::from_fn(|component| base[component].to_big());
        let mut big_deltas: [Vec<[BigRational; N]>; COMBAT_STAT_COUNT] =
            std::array::from_fn(|_| Vec::new());
        for (stat, values) in deltas.iter().enumerate() {
            for delta in values {
                check_continue(should_continue)?;
                big_deltas[stat].push(std::array::from_fn(|component| delta[component].to_big()));
            }
        }
        return solve(
            &base,
            &big_deltas,
            mins,
            active,
            budget,
            primary_only,
            allowed,
            should_continue,
        );
    };
    run_dp(
        base,
        deltas,
        mins,
        active,
        budget,
        primary_only,
        primary_only,
        allowed,
        should_continue,
    )
}

struct Normalized<const N: usize> {
    base: BigKey<N>,
    deltas: BigDeltas<N>,
    fits_i128: bool,
}

fn check_continue<F: FnMut() -> bool + ?Sized>(should_continue: &mut F) -> Result<(), SearchError> {
    if should_continue() {
        Ok(())
    } else {
        Err(SearchError::Cancelled)
    }
}

fn normalize<const N: usize>(
    base: &[BigRational; N],
    deltas: &[Vec<[BigRational; N]>; COMBAT_STAT_COUNT],
    active: [bool; COMBAT_STAT_COUNT],
    slots: usize,
    should_continue: &mut impl FnMut() -> bool,
) -> Result<Normalized<N>, SearchError> {
    let mut normalized_deltas: BigDeltas<N> = std::array::from_fn(|_| Vec::new());
    for stat in 0..COMBAT_STAT_COUNT {
        if !active[stat] {
            continue;
        }
        check_continue(should_continue)?;
        if deltas[stat].is_empty() {
            return Err(format!("exact DP stat {stat} is missing its zero delta").into());
        }
        let length = deltas[stat].len().min(slots);
        normalized_deltas[stat] = vec![std::array::from_fn(|_| BigInt::zero()); length];
    }

    let mut normalized_base: BigKey<N> = std::array::from_fn(|_| BigInt::zero());
    for component in 0..N {
        check_continue(should_continue)?;
        if base[component].is_zero()
            && deltas.iter().enumerate().all(|(stat, values)| {
                !active[stat]
                    || values
                        .iter()
                        .take(slots)
                        .all(|value| value[component].is_zero())
            })
        {
            continue;
        }
        if let Some(previous) = (0..component).find(|&previous| {
            base[component] == base[previous]
                && deltas.iter().enumerate().all(|(stat, values)| {
                    !active[stat]
                        || values
                            .iter()
                            .take(slots)
                            .all(|value| value[component] == value[previous])
                })
        }) {
            normalized_base[component] = normalized_base[previous].clone();
            for stat_values in &mut normalized_deltas {
                for value in stat_values {
                    value[component] = value[previous].clone();
                }
            }
            continue;
        }
        let mut denominator_exponent = Some(0usize);
        let mut denominator = None;
        collect_denominator(
            &mut denominator_exponent,
            &mut denominator,
            base[component].denom(),
        );
        for (stat, stat_deltas) in deltas.iter().enumerate() {
            if !active[stat] {
                continue;
            }
            for delta in stat_deltas.iter().take(slots) {
                check_continue(should_continue)?;
                collect_denominator(
                    &mut denominator_exponent,
                    &mut denominator,
                    delta[component].denom(),
                );
            }
        }

        let denominator = denominator.as_ref();

        let mut values = Vec::with_capacity(
            1 + (0..COMBAT_STAT_COUNT)
                .filter(|&stat| active[stat])
                .map(|stat| normalized_deltas[stat].len())
                .sum::<usize>(),
        );
        values.push(match denominator_exponent {
            Some(exponent) => scale_rational_dyadic(&base[component], exponent),
            None => scale_rational(&base[component], denominator.expect("generic denominator")),
        });
        for (stat, stat_deltas) in deltas.iter().enumerate() {
            if !active[stat] {
                continue;
            }
            for delta in stat_deltas.iter().take(slots) {
                check_continue(should_continue)?;
                values.push(match denominator_exponent {
                    Some(exponent) => scale_rational_dyadic(&delta[component], exponent),
                    None => {
                        scale_rational(&delta[component], denominator.expect("generic denominator"))
                    }
                });
            }
        }

        let mut divisor = BigInt::zero();
        for value in &values {
            check_continue(should_continue)?;
            divisor = divisor.gcd(value);
            if divisor.is_one() {
                break;
            }
        }
        if !divisor.is_zero() && divisor != BigInt::from(1u8) {
            for value in &mut values {
                check_continue(should_continue)?;
                *value /= &divisor;
            }
        }

        let mut value_index = 0;
        normalized_base[component] = values[value_index].clone();
        value_index += 1;
        for stat in 0..COMBAT_STAT_COUNT {
            if !active[stat] {
                continue;
            }
            for add in 0..normalized_deltas[stat].len() {
                check_continue(should_continue)?;
                normalized_deltas[stat][add][component] = values[value_index].clone();
                value_index += 1;
            }
        }
    }

    let max_i128 = BigInt::from(i128::MAX);
    let mut fits_i128 = true;
    for component in 0..N {
        check_continue(should_continue)?;
        let mut bound = normalized_base[component].abs();
        for (stat, stat_deltas) in normalized_deltas.iter().enumerate() {
            if !active[stat] {
                continue;
            }
            check_continue(should_continue)?;
            let mut max_delta = BigInt::zero();
            for delta in stat_deltas {
                check_continue(should_continue)?;
                let magnitude = delta[component].abs();
                if magnitude > max_delta {
                    max_delta = magnitude;
                }
            }
            bound += max_delta;
        }
        if bound > max_i128 {
            fits_i128 = false;
        }
    }

    Ok(Normalized {
        base: normalized_base,
        deltas: normalized_deltas,
        fits_i128,
    })
}

/// Polls once per `POLL_STRIDE` ticks: a poll costs more than the exact arithmetic of one
/// table entry, and a stride is still microseconds of work.
#[derive(Default)]
struct PollTicker(usize);

const POLL_STRIDE: usize = 64;

impl PollTicker {
    fn tick(&mut self, should_continue: &mut impl FnMut() -> bool) -> Result<(), SearchError> {
        self.0 += 1;
        if self.0.is_multiple_of(POLL_STRIDE) {
            check_continue(should_continue)?;
        }
        Ok(())
    }
}

fn normalize_small<const N: usize>(
    base: &[ExactRational; N],
    deltas: &[Vec<[ExactRational; N]>; COMBAT_STAT_COUNT],
    active: [bool; COMBAT_STAT_COUNT],
    slots: usize,
    should_continue: &mut impl FnMut() -> bool,
) -> Result<Option<(SmallKey<N>, SmallDeltas<N>)>, SearchError> {
    let mut ticker = PollTicker::default();
    let mut normalized_deltas: SmallDeltas<N> = std::array::from_fn(|_| Vec::new());
    for stat in 0..COMBAT_STAT_COUNT {
        if !active[stat] {
            continue;
        }
        check_continue(should_continue)?;
        if deltas[stat].is_empty() {
            return Err(format!("exact DP stat {stat} is missing its zero delta").into());
        }
        let length = deltas[stat].len().min(slots);
        normalized_deltas[stat] = vec![[0i128; N]; length];
    }

    for component in 0..N {
        check_continue(should_continue)?;
        if base[component].small().is_none() {
            return Ok(None);
        }
        for (stat, stat_deltas) in deltas.iter().enumerate() {
            if !active[stat] {
                continue;
            }
            for delta in stat_deltas.iter().take(slots) {
                ticker.tick(should_continue)?;
                if delta[component].small().is_none() {
                    return Ok(None);
                }
            }
        }
    }

    let mut normalized_base = [0i128; N];
    for component in 0..N {
        check_continue(should_continue)?;
        let base_value = base[component]
            .small()
            .expect("small normalization checked base values");
        if base_value.is_zero()
            && deltas.iter().enumerate().all(|(stat, values)| {
                !active[stat]
                    || values.iter().take(slots).all(|value| {
                        value[component]
                            .small()
                            .is_some_and(|value| value.is_zero())
                    })
            })
        {
            continue;
        }
        if let Some(previous) = (0..component).find(|&previous| {
            base[component].small() == base[previous].small()
                && deltas.iter().enumerate().all(|(stat, values)| {
                    !active[stat]
                        || values
                            .iter()
                            .take(slots)
                            .all(|value| value[component].small() == value[previous].small())
                })
        }) {
            normalized_base[component] = normalized_base[previous];
            for stat_values in &mut normalized_deltas {
                for value in stat_values {
                    value[component] = value[previous];
                }
            }
            continue;
        }

        let mut denominator = 1i128;
        let mut add_denominator = |value: &Ratio<i128>| -> Option<()> {
            denominator = checked_lcm_i128(denominator, *value.denom())?;
            Some(())
        };
        if add_denominator(base_value).is_none() {
            return Ok(None);
        }
        for (stat, stat_deltas) in deltas.iter().enumerate() {
            if !active[stat] {
                continue;
            }
            for delta in stat_deltas.iter().take(slots) {
                ticker.tick(should_continue)?;
                let value = delta[component]
                    .small()
                    .expect("small normalization checked delta values");
                if add_denominator(value).is_none() {
                    return Ok(None);
                }
            }
        }

        let mut values = Vec::with_capacity(
            1 + (0..COMBAT_STAT_COUNT)
                .filter(|&stat| active[stat])
                .map(|stat| normalized_deltas[stat].len())
                .sum::<usize>(),
        );
        let Some(value) = checked_scale_ratio(base_value, denominator) else {
            return Ok(None);
        };
        values.push(value);
        for (stat, stat_deltas) in deltas.iter().enumerate() {
            if !active[stat] {
                continue;
            }
            for delta in stat_deltas.iter().take(slots) {
                ticker.tick(should_continue)?;
                let value = delta[component]
                    .small()
                    .expect("small normalization checked delta values");
                let Some(value) = checked_scale_ratio(value, denominator) else {
                    return Ok(None);
                };
                values.push(value);
            }
        }

        let mut divisor = 0i128;
        for value in &values {
            ticker.tick(should_continue)?;
            let Some(magnitude) = value.checked_abs() else {
                return Ok(None);
            };
            divisor = gcd_i128(divisor, magnitude);
            if divisor == 1 {
                break;
            }
        }
        if divisor != 0 && divisor != 1 {
            let shift = is_power_of_two(divisor).then(|| divisor.trailing_zeros());
            for value in &mut values {
                ticker.tick(should_continue)?;
                // Every value is a multiple of the divisor, so the shift is exact.
                *value = match shift {
                    Some(shift) => *value >> shift,
                    None => *value / divisor,
                };
            }
        }

        let mut value_index = 0;
        normalized_base[component] = values[value_index];
        value_index += 1;
        for stat in 0..COMBAT_STAT_COUNT {
            if !active[stat] {
                continue;
            }
            for add in 0..normalized_deltas[stat].len() {
                ticker.tick(should_continue)?;
                normalized_deltas[stat][add][component] = values[value_index];
                value_index += 1;
            }
        }
    }

    for component in 0..N {
        check_continue(should_continue)?;
        let Some(mut bound) = normalized_base[component].checked_abs() else {
            return Ok(None);
        };
        for (stat, stat_deltas) in normalized_deltas.iter().enumerate() {
            if !active[stat] {
                continue;
            }
            check_continue(should_continue)?;
            let mut max_delta = 0i128;
            for delta in stat_deltas {
                ticker.tick(should_continue)?;
                let Some(magnitude) = delta[component].checked_abs() else {
                    return Ok(None);
                };
                max_delta = max_delta.max(magnitude);
            }
            let Some(next_bound) = bound.checked_add(max_delta) else {
                return Ok(None);
            };
            bound = next_bound;
        }
    }

    Ok(Some((normalized_base, normalized_deltas)))
}

fn is_power_of_two(value: i128) -> bool {
    value > 0 && value & (value - 1) == 0
}

/// `gcd` of a running divisor and a nonnegative value. Once the divisor settles nearly every
/// value is a multiple of it, which is cheaper to see than to run the full algorithm.
fn gcd_i128(divisor: i128, magnitude: i128) -> i128 {
    if is_power_of_two(divisor) {
        return 1i128 << divisor.trailing_zeros().min(magnitude.trailing_zeros());
    }
    if divisor > 0 && (magnitude as u128).is_multiple_of(divisor as u128) {
        return divisor;
    }
    divisor.gcd(&magnitude)
}

fn checked_lcm_i128(left: i128, right: i128) -> Option<i128> {
    if left <= 0 || right <= 0 {
        return None;
    }
    if left == right || left >> left.trailing_zeros() == right >> right.trailing_zeros() {
        return Some(left.max(right));
    }
    let divisor = left.gcd(&right);
    left.checked_div(divisor)?.checked_mul(right)
}

fn checked_scale_ratio(value: &Ratio<i128>, denominator: i128) -> Option<i128> {
    if denominator == *value.denom() {
        return Some(*value.numer());
    }
    let source_shift = value.denom().trailing_zeros();
    let target_shift = denominator.trailing_zeros();
    if target_shift >= source_shift && denominator >> target_shift == *value.denom() >> source_shift
    {
        return value
            .numer()
            .checked_mul(1i128 << (target_shift - source_shift));
    }
    let multiplier = denominator.checked_div(*value.denom())?;
    value.numer().checked_mul(multiplier)
}

fn to_i128<const N: usize>(
    normalized: &Normalized<N>,
) -> Result<(SmallKey<N>, SmallDeltas<N>), SearchError> {
    let mut base = [0i128; N];
    for (index, value) in normalized.base.iter().enumerate() {
        base[index] = value
            .to_i128()
            .ok_or_else(|| "exact DP coefficient exceeded i128 after normalization".to_string())?;
    }

    let mut deltas: SmallDeltas<N> = std::array::from_fn(|_| Vec::new());
    for (stat, source) in normalized.deltas.iter().enumerate() {
        deltas[stat] = source
            .iter()
            .map(|delta| {
                let mut converted = [0i128; N];
                for (index, value) in delta.iter().enumerate() {
                    converted[index] = value.to_i128().ok_or_else(|| {
                        "exact DP coefficient exceeded i128 after normalization".to_string()
                    })?;
                }
                Ok(converted)
            })
            .collect::<Result<_, SearchError>>()?;
    }
    Ok((base, deltas))
}

#[derive(Clone)]
struct State<I, const N: usize> {
    key: Key<I, N>,
    combat: Combat,
}

enum AddSink<'a> {
    None,
    Mask(&'a mut u128),
    Vec(&'a mut Vec<u8>),
}

impl AddSink<'_> {
    #[inline]
    fn set_single(&mut self, add: u8) {
        match self {
            Self::None => {}
            Self::Mask(mask) => **mask = 1_u128 << add,
            Self::Vec(vec) => {
                vec.clear();
                vec.push(add);
            }
        }
    }

    #[inline]
    fn add_tie(&mut self, add: u8) {
        match self {
            Self::None => {}
            Self::Mask(mask) => **mask |= 1_u128 << add,
            Self::Vec(vec) => vec.push(add),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_dp<I, const N: usize>(
    base: Key<I, N>,
    deltas: [Vec<Key<I, N>>; COMBAT_STAT_COUNT],
    mins: Combat,
    active: [bool; COMBAT_STAT_COUNT],
    budget: usize,
    primary_only: bool,
    track_additions: bool,
    allowed: Option<&Additions>,
    should_continue: &mut impl FnMut() -> bool,
) -> Result<DpResult, SearchError>
where
    I: Clone + Ord + Add<Output = I>,
{
    let slots = budget + 1;
    let mut states: Vec<Option<State<I, N>>> = vec![None; slots];
    let mut next: Vec<Option<State<I, N>>> = vec![None; slots];
    states[0] = Some(State {
        key: base,
        combat: mins,
    });
    let mut additions: Additions = std::array::from_fn(|_| Vec::new());
    let mut masks: Vec<u128> = Vec::new();
    let mut max_reachable = 0;

    for stat in 0..COMBAT_STAT_COUNT {
        if !active[stat] {
            continue;
        }
        check_continue(should_continue)?;
        next[..=max_reachable].fill(None);
        let cap = deltas[stat].len() - 1;
        let next_max = budget.min(max_reachable + cap);
        let use_mask = track_additions && deltas[stat].len() <= 128;
        if use_mask {
            masks.clear();
            masks.resize(next_max + 1, 0);
        } else if track_additions {
            additions[stat] = vec![Vec::new(); slots];
        }
        for destination in 0..=next_max {
            check_continue(should_continue)?;
            let mut sink = if use_mask {
                AddSink::Mask(&mut masks[destination])
            } else if track_additions {
                AddSink::Vec(&mut additions[stat][destination])
            } else {
                AddSink::None
            };
            if let Some(allowed_stat) = allowed.map(|entries| &entries[stat]) {
                if let Some(adds) = allowed_stat.get(destination) {
                    for &add in adds {
                        consider(
                            &states,
                            &mut next,
                            &deltas[stat],
                            mins[stat],
                            stat,
                            destination,
                            usize::from(add),
                            primary_only,
                            &mut sink,
                        )?;
                    }
                }
            } else {
                let min_add = destination.saturating_sub(max_reachable);
                let max_add = destination.min(cap);
                for add in min_add..=max_add {
                    consider(
                        &states,
                        &mut next,
                        &deltas[stat],
                        mins[stat],
                        stat,
                        destination,
                        add,
                        primary_only,
                        &mut sink,
                    )?;
                }
            }
        }
        if use_mask {
            let mut stat_additions = vec![Vec::new(); slots];
            for (destination, mut mask) in masks.iter().copied().enumerate() {
                if mask == 0 {
                    continue;
                }
                let mut entry = Vec::with_capacity(mask.count_ones() as usize);
                while mask != 0 {
                    let add = mask.trailing_zeros() as u8;
                    mask &= mask - 1;
                    entry.push(add);
                }
                stat_additions[destination] = entry;
            }
            additions[stat] = stat_additions;
        }
        std::mem::swap(&mut states, &mut next);
        max_reachable = next_max;
    }

    let ranks = rank_states(&states, primary_only);
    Ok(DpResult {
        combat: states
            .into_iter()
            .map(|state| state.map(|state| state.combat))
            .collect(),
        additions,
        ranks,
    })
}

fn rank_states<I: Ord, const N: usize>(
    states: &[Option<State<I, N>>],
    primary_only: bool,
) -> Vec<Option<usize>> {
    let mut indices = states
        .iter()
        .enumerate()
        .filter_map(|(index, state)| state.as_ref().map(|_| index))
        .collect::<Vec<_>>();
    indices.sort_by(|&left, &right| {
        compare_keys(
            &states[left].as_ref().expect("ranked state exists").key,
            &states[right].as_ref().expect("ranked state exists").key,
            primary_only,
        )
    });

    let mut ranks = vec![None; states.len()];
    let mut rank = 0;
    for (position, &index) in indices.iter().enumerate() {
        if position > 0 {
            let previous = indices[position - 1];
            if compare_keys(
                &states[index].as_ref().expect("ranked state exists").key,
                &states[previous].as_ref().expect("ranked state exists").key,
                primary_only,
            ) != Ordering::Equal
            {
                rank += 1;
            }
        }
        ranks[index] = Some(rank);
    }
    ranks
}

#[allow(clippy::too_many_arguments)]
fn consider<I, const N: usize>(
    states: &[Option<State<I, N>>],
    next: &mut [Option<State<I, N>>],
    deltas: &[Key<I, N>],
    min: u8,
    stat: usize,
    destination: usize,
    add: usize,
    primary_only: bool,
    additions: &mut AddSink<'_>,
) -> Result<(), SearchError>
where
    I: Clone + Ord + Add<Output = I>,
{
    if add > destination || add >= deltas.len() {
        return Ok(());
    }
    let add = u8::try_from(add).map_err(|_| "exact DP addition exceeds u8".to_string())?;
    let value = min
        .checked_add(add)
        .ok_or_else(|| "exact DP combat stat exceeds u8".to_string())?;
    let Some(previous) = states[destination - usize::from(add)].as_ref() else {
        return Ok(());
    };
    let current = next[destination].as_ref();
    let mut ordering = if current.is_some() {
        Ordering::Equal
    } else {
        Ordering::Greater
    };
    let mut key = previous.key.clone();
    let components = if primary_only { N.min(2) } else { N };
    for component in 0..components {
        key[component] =
            previous.key[component].clone() + deltas[usize::from(add)][component].clone();
        if ordering == Ordering::Equal {
            ordering = key[component].cmp(&current.expect("compared state exists").key[component]);
            if ordering == Ordering::Less {
                return Ok(());
            }
        }
    }
    let mut combat = previous.combat;
    combat[stat] = value;
    let candidate = State { key, combat };

    let Some(current) = next[destination].as_ref() else {
        next[destination] = Some(candidate);
        additions.set_single(add);
        return Ok(());
    };
    let better = ordering == Ordering::Greater
        || (ordering == Ordering::Equal && !primary_only && candidate.combat < current.combat);
    if better {
        next[destination] = Some(candidate);
        additions.set_single(add);
    } else if primary_only && ordering == Ordering::Equal {
        if candidate.combat < current.combat {
            next[destination] = Some(candidate);
        }
        additions.add_tie(add);
    }
    Ok(())
}

fn compare_keys<I: Ord, const N: usize>(
    left: &Key<I, N>,
    right: &Key<I, N>,
    primary_only: bool,
) -> Ordering {
    let components = if primary_only { N.min(2) } else { N };
    for component in 0..components {
        let ordering = left[component].cmp(&right[component]);
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    Ordering::Equal
}

fn scale_rational(value: &BigRational, denominator: &BigInt) -> BigInt {
    if value.is_zero() {
        BigInt::zero()
    } else if denominator == value.denom() {
        value.numer().clone()
    } else {
        value.numer() * (denominator / value.denom())
    }
}

fn scale_rational_dyadic(value: &BigRational, denominator_exponent: usize) -> BigInt {
    if value.is_zero() {
        return BigInt::zero();
    }
    let value_exponent = dyadic_exponent(value.denom()).expect("dyadic denominator");
    value.numer() << (denominator_exponent - value_exponent)
}

fn dyadic_exponent(value: &BigInt) -> Option<usize> {
    if !value.is_positive() {
        return None;
    }
    let trailing_zeros = value.trailing_zeros()?;
    (value.bits() == trailing_zeros.saturating_add(1))
        .then(|| usize::try_from(trailing_zeros).ok())
        .flatten()
}

fn collect_denominator(
    denominator_exponent: &mut Option<usize>,
    denominator: &mut Option<BigInt>,
    value: &BigInt,
) {
    match (*denominator_exponent, dyadic_exponent(value)) {
        (Some(current), Some(exponent)) => {
            *denominator_exponent = Some(current.max(exponent));
        }
        (Some(current), None) => {
            *denominator_exponent = None;
            let dyadic_lcm = BigInt::one() << current;
            *denominator = Some(lcm(&dyadic_lcm, value));
        }
        (None, _) => {
            let current = denominator
                .as_ref()
                .expect("generic denominator initialized");
            *denominator = Some(lcm(current, value));
        }
    }
}

fn lcm(left: &BigInt, right: &BigInt) -> BigInt {
    if left == right || right.is_one() {
        return left.clone();
    }
    if left.is_one() {
        return right.clone();
    }
    if left.is_zero() || right.is_zero() {
        return BigInt::zero();
    }
    left.lcm(right)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rational(value: i64) -> BigRational {
        BigRational::from_integer(BigInt::from(value))
    }

    fn rational_text(numerator: &str, denominator: &str) -> BigRational {
        BigRational::new(
            BigInt::parse_bytes(numerator.as_bytes(), 10).expect("valid numerator"),
            BigInt::parse_bytes(denominator.as_bytes(), 10).expect("valid denominator"),
        )
    }

    fn row(score: BigRational, ar: BigRational, full: BigRational) -> [BigRational; 5] {
        [score, ar, full, rational(0), rational(0)]
    }

    fn zero_row() -> [BigRational; 5] {
        row(rational(0), rational(0), rational(0))
    }

    fn zero_deltas() -> [Vec<[BigRational; 5]>; 5] {
        std::array::from_fn(|_| vec![zero_row()])
    }

    fn exact_integer(value: i128) -> ExactRational {
        ExactRational::from_integer(BigInt::from(value))
    }

    fn exact_ratio(numerator: i128, denominator: i128) -> ExactRational {
        ExactRational::new(BigInt::from(numerator), BigInt::from(denominator))
    }

    fn exact_row(
        score: ExactRational,
        ar: ExactRational,
        full: ExactRational,
    ) -> [ExactRational; COMBAT_STAT_COUNT] {
        [
            score,
            ar,
            full,
            ExactRational::zero(),
            ExactRational::zero(),
        ]
    }

    fn exact_zero_row() -> [ExactRational; COMBAT_STAT_COUNT] {
        exact_row(exact_integer(0), exact_integer(0), exact_integer(0))
    }

    fn to_big_inputs(
        base: &[ExactRational; COMBAT_STAT_COUNT],
        deltas: &[Vec<[ExactRational; COMBAT_STAT_COUNT]>; COMBAT_STAT_COUNT],
    ) -> (
        [BigRational; COMBAT_STAT_COUNT],
        [Vec<[BigRational; COMBAT_STAT_COUNT]>; COMBAT_STAT_COUNT],
    ) {
        let base = std::array::from_fn(|component| base[component].to_big());
        let deltas = std::array::from_fn(|stat| {
            deltas[stat]
                .iter()
                .map(|delta| std::array::from_fn(|component| delta[component].to_big()))
                .collect()
        });
        (base, deltas)
    }

    #[test]
    fn small_normalization_matches_big_solve() {
        let base = [
            exact_ratio(1, 3),
            exact_integer(2),
            exact_integer(0),
            exact_integer(0),
            exact_integer(0),
        ];
        let mut deltas: [Vec<[ExactRational; COMBAT_STAT_COUNT]>; COMBAT_STAT_COUNT] =
            std::array::from_fn(|_| vec![exact_zero_row()]);
        deltas[0].push(exact_row(
            exact_ratio(1, 6),
            exact_ratio(1, 4),
            exact_integer(0),
        ));
        deltas[1].push(exact_row(
            exact_ratio(1, 4),
            exact_ratio(1, 3),
            exact_integer(1),
        ));

        let (big_base, big_deltas) = to_big_inputs(&base, &deltas);
        let mut small_continue = || true;
        let small = solve_exact(
            &base,
            &deltas,
            [0; COMBAT_STAT_COUNT],
            [true, true, false, false, false],
            2,
            false,
            None,
            &mut small_continue,
        )
        .expect("small exact DP succeeds");
        let mut big_continue = || true;
        let big = solve(
            &big_base,
            &big_deltas,
            [0; COMBAT_STAT_COUNT],
            [true, true, false, false, false],
            2,
            false,
            None,
            &mut big_continue,
        )
        .expect("big exact DP succeeds");
        assert_eq!(small, big);
    }

    #[test]
    fn small_normalization_promotes_on_checked_i128_overflow() {
        let maximum = exact_integer(i128::MAX);
        let base = [
            maximum.clone(),
            exact_integer(0),
            exact_integer(0),
            exact_integer(0),
            exact_integer(0),
        ];
        let mut deltas: [Vec<[ExactRational; COMBAT_STAT_COUNT]>; COMBAT_STAT_COUNT] =
            std::array::from_fn(|_| vec![exact_zero_row()]);
        deltas[0].push(exact_row(
            exact_ratio(i128::MAX, 2),
            exact_integer(0),
            exact_integer(0),
        ));
        let active = [true, false, false, false, false];
        let mut normalize_continue = || true;
        assert!(
            normalize_small(&base, &deltas, active, 2, &mut normalize_continue)
                .expect("small normalization succeeds")
                .is_none()
        );

        let (big_base, big_deltas) = to_big_inputs(&base, &deltas);
        let mut small_continue = || true;
        let promoted = solve_exact(
            &base,
            &deltas,
            [0; COMBAT_STAT_COUNT],
            active,
            1,
            false,
            None,
            &mut small_continue,
        )
        .expect("promoted exact DP succeeds");
        let mut big_continue = || true;
        let expected = solve(
            &big_base,
            &big_deltas,
            [0; COMBAT_STAT_COUNT],
            active,
            1,
            false,
            None,
            &mut big_continue,
        )
        .expect("big exact DP succeeds");
        assert_eq!(promoted, expected);
    }

    #[test]
    fn small_normalization_promotes_when_multiple_stat_bounds_sum_past_i128() {
        let base: [ExactRational; COMBAT_STAT_COUNT] = std::array::from_fn(|_| exact_integer(0));
        let mut deltas: [Vec<[ExactRational; COMBAT_STAT_COUNT]>; COMBAT_STAT_COUNT] =
            std::array::from_fn(|_| vec![exact_zero_row()]);
        let mut first = exact_zero_row();
        first[0] = exact_integer(i128::MAX);
        deltas[0].push(first);
        let mut second = exact_zero_row();
        second[0] = exact_integer(i128::MAX - 1);
        deltas[1].push(second);
        let active = [true, true, false, false, false];
        let mut normalize_continue = || true;
        assert!(
            normalize_small(&base, &deltas, active, 2, &mut normalize_continue)
                .expect("small normalization succeeds")
                .is_none()
        );
        let result =
            solve_exact(&base, &deltas, [0; 5], active, 2, false, None, &mut || true).unwrap();
        assert_eq!(result.combat[2], Some([1, 1, 0, 0, 0]));
    }

    #[test]
    fn i128_and_bigint_run_dp_match_for_same_normalized_inputs() {
        let base: SmallKey<COMBAT_STAT_COUNT> = [7, -3, 11, 5, -2];
        let deltas: SmallDeltas<COMBAT_STAT_COUNT> = [
            vec![[0; COMBAT_STAT_COUNT], [2, 1, -1, 0, 3], [5, -2, 2, 1, -1]],
            vec![[0; COMBAT_STAT_COUNT], [2, 1, 0, 4, -2], [1, 3, -2, -1, 2]],
            vec![[0; COMBAT_STAT_COUNT], [1, -1, 3, 2, 0], [4, 2, -1, 0, -3]],
            vec![[0; COMBAT_STAT_COUNT], [3, 0, 1, -2, 1], [2, -3, 0, 1, 4]],
            vec![[0; COMBAT_STAT_COUNT], [1, 2, -2, 3, -1], [3, -1, 1, -1, 2]],
        ];
        let mins = [10, 20, 30, 40, 50];
        let active = [true; COMBAT_STAT_COUNT];
        let big_base: BigKey<COMBAT_STAT_COUNT> =
            std::array::from_fn(|component| BigInt::from(base[component]));
        let big_deltas: BigDeltas<COMBAT_STAT_COUNT> = std::array::from_fn(|stat| {
            deltas[stat]
                .iter()
                .map(|delta| std::array::from_fn(|component| BigInt::from(delta[component])))
                .collect()
        });

        for primary_only in [false, true] {
            let mut small_continue = || true;
            let small = run_dp(
                base,
                deltas.clone(),
                mins,
                active,
                2,
                primary_only,
                primary_only,
                None,
                &mut small_continue,
            )
            .expect("i128 DP succeeds");
            let mut big_continue = || true;
            let big = run_dp(
                big_base.clone(),
                big_deltas.clone(),
                mins,
                active,
                2,
                primary_only,
                primary_only,
                None,
                &mut big_continue,
            )
            .expect("BigInt DP succeeds");
            assert_eq!(small, big, "primary_only={primary_only}");
        }
    }

    #[test]
    fn reachability_bounds_preserve_holes_and_unused_budget() {
        let deltas = [
            vec![[0i128], [1], [2]],
            vec![[0], [1]],
            vec![],
            vec![],
            vec![],
        ];
        let mut allowed: Additions = std::array::from_fn(|_| vec![vec![]; 9]);
        allowed[0][0] = vec![0];
        allowed[0][2] = vec![2];
        allowed[1][1] = vec![1];
        allowed[1][2] = vec![0];
        allowed[1][3] = vec![1];
        let result = run_dp(
            [0],
            deltas,
            [10; 5],
            [true, true, false, false, false],
            8,
            false,
            true,
            Some(&allowed),
            &mut || true,
        )
        .unwrap();
        assert_eq!(
            result.combat,
            vec![
                None,
                Some([10, 11, 10, 10, 10]),
                Some([12, 10, 10, 10, 10]),
                Some([12, 11, 10, 10, 10]),
                None,
                None,
                None,
                None,
                None,
            ]
        );
        assert_eq!(
            result.ranks,
            vec![
                None,
                Some(0),
                Some(1),
                Some(2),
                None,
                None,
                None,
                None,
                None
            ]
        );
        assert_eq!(result.additions[1][3], vec![1]);
    }

    #[test]
    fn normalized_dp_matches_independent_rational_exhaustion() {
        for primary_only in [false, true] {
            for mask in 0_u8..32 {
                let active = std::array::from_fn(|stat| mask & (1 << stat) != 0);
                let mins = [10, 20, 30, 40, 50];
                let budget = usize::from(mask % 5);
                let base: [BigRational; 5] = std::array::from_fn(|component| {
                    BigRational::new((component + 1).into(), (component + 2).into())
                });
                let deltas: [Vec<[BigRational; 5]>; 5] = std::array::from_fn(|stat| {
                    (0..if active[stat] { 3 } else { 1 })
                        .map(|add| {
                            std::array::from_fn(|component| {
                                let sign = if (stat + component + add) % 2 == 0 {
                                    1
                                } else {
                                    -1
                                };
                                BigRational::new(
                                    (sign * ((stat + 1) * (component + 1) * add) as i64).into(),
                                    (stat + component + 2).into(),
                                )
                            })
                        })
                        .collect()
                });
                let exact_base: [ExactRational; 5] = base.clone().map(ExactRational::from);
                let exact_deltas = deltas.clone().map(|values| {
                    values
                        .into_iter()
                        .map(|key| key.map(ExactRational::from))
                        .collect()
                });
                let actual = solve_exact(
                    &exact_base,
                    &exact_deltas,
                    mins,
                    active,
                    budget,
                    primary_only,
                    None,
                    &mut || true,
                )
                .unwrap();

                // Enumerate all five input domains without the DP's normalization or active mask.
                let mut expected = vec![None::<([BigRational; 5], Combat)>; budget + 1];
                for encoded in 0..3_usize.pow(5) {
                    let adds: [usize; 5] =
                        std::array::from_fn(|stat| encoded / 3_usize.pow(stat as u32) % 3);
                    let spent: usize = adds.iter().sum();
                    if spent > budget || (0..5).any(|stat| adds[stat] >= deltas[stat].len()) {
                        continue;
                    }
                    let mut key: [BigRational; 5] = std::array::from_fn(|component| {
                        &base[component]
                            + (0..5)
                                .map(|stat| deltas[stat][adds[stat]][component].clone())
                                .sum::<BigRational>()
                    });
                    if primary_only {
                        key[2..].fill(BigRational::zero());
                    }
                    let combat: Combat = std::array::from_fn(|stat| mins[stat] + adds[stat] as u8);
                    if expected[spent]
                        .as_ref()
                        .is_none_or(|(best_key, best_combat)| {
                            key > *best_key || key == *best_key && combat < *best_combat
                        })
                    {
                        expected[spent] = Some((key, combat));
                    }
                }
                let mut keys = expected
                    .iter()
                    .flatten()
                    .map(|(key, _)| key.clone())
                    .collect::<Vec<_>>();
                keys.sort();
                keys.dedup();
                let ranks = expected
                    .iter()
                    .map(|state| {
                        state
                            .as_ref()
                            .map(|(key, _)| keys.binary_search(key).unwrap())
                    })
                    .collect::<Vec<_>>();
                let combat = expected
                    .into_iter()
                    .map(|state| state.map(|(_, combat)| combat))
                    .collect::<Vec<_>>();
                assert_eq!(
                    actual.combat, combat,
                    "active mask={mask}, primary={primary_only}"
                );
                assert_eq!(
                    actual.ranks, ranks,
                    "active mask={mask}, primary={primary_only}"
                );
            }
        }
    }

    #[test]
    fn epsilon_completion_is_strict() {
        let base = [
            rational(0),
            rational(0),
            rational(0),
            rational(0),
            rational(0),
        ];
        let epsilon = rational_text(
            "1000000000000000000000000000001",
            "1000000000000000000000000000000",
        );
        let mut deltas = zero_deltas();
        deltas[0].push(row(rational(1), rational(0), rational(0)));
        deltas[1].push(row(epsilon, rational(0), rational(0)));
        let mut should_continue = || true;
        let result = solve(
            &base,
            &deltas,
            [0; 5],
            [true, true, false, false, false],
            1,
            false,
            None,
            &mut should_continue,
        )
        .expect("epsilon DP succeeds");

        assert_eq!(result.combat[1], Some([0, 1, 0, 0, 0]));
    }

    #[test]
    fn primary_ties_retain_every_addition() {
        let base = [
            rational(0),
            rational(0),
            rational(0),
            rational(0),
            rational(0),
        ];
        let mut deltas = zero_deltas();
        deltas[0].push(row(rational(1), rational(0), rational(0)));
        deltas[1].push(row(rational(1), rational(0), rational(5)));
        let mut should_continue = || true;
        let result = solve(
            &base,
            &deltas,
            [0; 5],
            [true, true, false, false, false],
            1,
            true,
            None,
            &mut should_continue,
        )
        .expect("primary DP succeeds");

        assert_eq!(result.additions[1][1], vec![0, 1]);
        assert_eq!(result.ranks, vec![Some(0), Some(1)]);
        assert_eq!(result.combat[1], Some([0, 1, 0, 0, 0]));
    }

    #[test]
    fn dyadic_normalization_matches_generic_lcm() {
        let dyadic_base = [
            rational_text("3", "8"),
            rational(0),
            rational(0),
            rational(0),
            rational(0),
        ];
        let mut dyadic_deltas = zero_deltas();
        dyadic_deltas[0].push(row(rational_text("1", "8"), rational(0), rational(0)));
        dyadic_deltas[1].push(row(rational_text("1", "4"), rational(0), rational(0)));

        let generic_base = [
            BigRational::new_raw(BigInt::from(9), BigInt::from(24)),
            rational(0),
            rational(0),
            rational(0),
            rational(0),
        ];
        let mut generic_deltas = zero_deltas();
        generic_deltas[0].push(row(
            BigRational::new_raw(BigInt::from(3), BigInt::from(24)),
            rational(0),
            rational(0),
        ));
        generic_deltas[1].push(row(
            BigRational::new_raw(BigInt::from(6), BigInt::from(24)),
            rational(0),
            rational(0),
        ));

        assert_eq!(dyadic_exponent(&BigInt::from(1)), Some(0));
        assert_eq!(dyadic_exponent(&BigInt::from(8)), Some(3));
        assert_eq!(dyadic_exponent(&BigInt::from(24)), None);

        let active = [true, true, false, false, false];
        let mut dyadic_continue = || true;
        let dyadic = normalize(
            &dyadic_base,
            &dyadic_deltas,
            active,
            2,
            &mut dyadic_continue,
        )
        .expect("dyadic normalization succeeds");
        let mut generic_continue = || true;
        let generic = normalize(
            &generic_base,
            &generic_deltas,
            active,
            2,
            &mut generic_continue,
        )
        .expect("generic normalization succeeds");

        assert_eq!(dyadic.base, generic.base);
        assert_eq!(dyadic.deltas, generic.deltas);
        assert_eq!(dyadic.fits_i128, generic.fits_i128);
    }

    #[test]
    fn cancellation_is_checked_before_and_during_normalization() {
        let base = [
            rational(0),
            rational(0),
            rational(0),
            rational(0),
            rational(0),
        ];
        let deltas = zero_deltas();

        let mut initial_calls = 0;
        let mut initially_cancelled = || {
            initial_calls += 1;
            false
        };
        let error = solve(
            &base,
            &deltas,
            [0; 5],
            [true, true, false, false, false],
            1,
            false,
            None,
            &mut initially_cancelled,
        )
        .expect_err("initial cancellation should stop normalization");
        assert_eq!(error, SearchError::Cancelled);
        assert_eq!(initial_calls, 1);

        let mut periodic_calls = 0;
        let mut cancel_during_normalization = || {
            periodic_calls += 1;
            periodic_calls < 5
        };
        let error = solve(
            &base,
            &deltas,
            [0; 5],
            [true, true, false, false, false],
            1,
            false,
            None,
            &mut cancel_during_normalization,
        )
        .expect_err("normalization cancellation should stop the DP");
        assert_eq!(error, SearchError::Cancelled);
        assert_eq!(periodic_calls, 5);
    }

    #[test]
    fn bitmask_and_vec_fallback_and_untracked_additions_agree() {
        // Exercise > 128 deltas (Vec<u8> fallback) and verify untracked mode matches combat/ranks.
        let big_stat: Vec<[i128; 1]> = (0..135)
            .map(|i| [if i % 10 == 0 { i } else { 0 }])
            .collect();
        let deltas = [big_stat, vec![[0]; 1], vec![], vec![], vec![]];
        let tracked = run_dp(
            [0_i128],
            deltas.clone(),
            [0; 5],
            [true, false, false, false, false],
            134,
            true,
            true,
            None,
            &mut || true,
        )
        .unwrap();
        let untracked = run_dp(
            [0_i128],
            deltas,
            [0; 5],
            [true, false, false, false, false],
            134,
            true,
            false,
            None,
            &mut || true,
        )
        .unwrap();
        assert_eq!(tracked.combat, untracked.combat);
        assert_eq!(tracked.ranks, untracked.ranks);
        assert!(untracked.additions.iter().all(Vec::is_empty));
        assert_eq!(tracked.additions[0][130], vec![130]);

        // Exercise u128 bitmask tracking with ties.
        let small_deltas = [
            vec![[0_i128], [1], [2]],
            vec![[0], [1], [2]],
            vec![],
            vec![],
            vec![],
        ];
        let masked = run_dp(
            [0_i128],
            small_deltas.clone(),
            [0; 5],
            [true, true, false, false, false],
            4,
            true,
            true,
            None,
            &mut || true,
        )
        .unwrap();
        let untracked_small = run_dp(
            [0_i128],
            small_deltas,
            [0; 5],
            [true, true, false, false, false],
            4,
            true,
            false,
            None,
            &mut || true,
        )
        .unwrap();
        assert_eq!(masked.combat, untracked_small.combat);
        assert_eq!(masked.ranks, untracked_small.ranks);
        assert!(untracked_small.additions.iter().all(Vec::is_empty));
        assert_eq!(masked.additions[1][2], vec![0, 1, 2]);
    }
}
