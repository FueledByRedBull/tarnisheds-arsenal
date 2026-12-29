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
type DynBigDeltas = [Vec<Vec<BigInt>>; COMBAT_STAT_COUNT];
struct FlatSmallDeltas {
    stat_lens: [usize; COMBAT_STAT_COUNT],
    stat_offsets: [usize; COMBAT_STAT_COUNT],
    total_values: usize,
    k_count: usize,
    /// Column-major: data[k_idx * total_values + stat_offsets[stat] + add]
    data: Vec<i128>,
}

impl FlatSmallDeltas {
    fn new(stat_lens: [usize; COMBAT_STAT_COUNT], k_count: usize) -> Self {
        let mut stat_offsets = [0_usize; COMBAT_STAT_COUNT];
        let mut total_values = 0_usize;
        for stat in 0..COMBAT_STAT_COUNT {
            stat_offsets[stat] = total_values;
            total_values = total_values
                .checked_add(stat_lens[stat])
                .expect("flat small deltas stat count overflow");
        }
        let data_len = k_count
            .checked_mul(total_values)
            .expect("flat small deltas allocation size overflow");
        Self {
            stat_lens,
            stat_offsets,
            total_values,
            k_count,
            data: vec![0_i128; data_len],
        }
    }

    #[inline]
    fn stat_lens(&self) -> [usize; COMBAT_STAT_COUNT] {
        self.stat_lens
    }

    #[inline]
    fn col(&self, k_idx: usize) -> &[i128] {
        debug_assert!(k_idx < self.k_count);
        let start = k_idx * self.total_values;
        &self.data[start..start + self.total_values]
    }

    #[inline]
    fn col_mut(&mut self, k_idx: usize) -> &mut [i128] {
        debug_assert!(k_idx < self.k_count);
        let start = k_idx * self.total_values;
        &mut self.data[start..start + self.total_values]
    }

    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    fn stat_slice(&self, k_idx: usize, stat: usize) -> &[i128] {
        debug_assert!(k_idx < self.k_count && stat < COMBAT_STAT_COUNT);
        let start = k_idx * self.total_values + self.stat_offsets[stat];
        &self.data[start..start + self.stat_lens[stat]]
    }
}
type BigCoreResult = (Vec<Vec<BigInt>>, Vec<u64>, usize, DpAdditions);

/// Sentinel for unreachable packed combat vectors. Valid packed values use only 40 bits.
const UNREACHABLE: u64 = u64::MAX;

/// Polls once per `POLL_STRIDE` ticks: a poll costs more than the exact arithmetic of one
/// table entry, and a stride is still microseconds of work.
const POLL_STRIDE: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatAdditions {
    Empty,
    Mask(Vec<u128>),
    Sparse(Vec<Vec<u8>>),
}

pub type DpAdditions = [StatAdditions; COMBAT_STAT_COUNT];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompactDpResult {
    pub combat: Vec<Option<Combat>>,
    pub additions: DpAdditions,
    pub ranks: Vec<Option<usize>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DpResult {
    pub combat: Vec<Option<Combat>>,
    pub additions: Additions,
    pub ranks: Vec<Option<usize>>,
}

trait DpInt: Copy + Ord + Add<Output = Self> + Default {
    fn zero() -> Self;
}

impl DpInt for i64 {
    #[inline(always)]
    fn zero() -> Self {
        0
    }
}

impl DpInt for i128 {
    #[inline(always)]
    fn zero() -> Self {
        0
    }
}

#[inline(always)]
const fn pack_combat(c: Combat) -> u64 {
    ((c[0] as u64) << 32)
        | ((c[1] as u64) << 24)
        | ((c[2] as u64) << 16)
        | ((c[3] as u64) << 8)
        | (c[4] as u64)
}

#[inline(always)]
const fn unpack_combat(packed: u64) -> Combat {
    [
        (packed >> 32) as u8,
        (packed >> 24) as u8,
        (packed >> 16) as u8,
        (packed >> 8) as u8,
        packed as u8,
    ]
}

#[inline(always)]
const fn set_combat_stat(packed: u64, stat: usize, value: u8) -> u64 {
    let shift = (COMBAT_STAT_COUNT - 1 - stat) * 8;
    (packed & !(0xFF_u64 << shift)) | ((value as u64) << shift)
}

#[derive(Default)]
struct PollTicker(usize);

impl PollTicker {
    #[inline]
    fn tick(&mut self, should_continue: &mut dyn FnMut() -> bool) -> Result<(), SearchError> {
        self.0 += 1;
        if self.0.is_multiple_of(POLL_STRIDE) {
            check_continue(should_continue)?;
        }
        Ok(())
    }
}

fn check_continue<F: FnMut() -> bool + ?Sized>(should_continue: &mut F) -> Result<(), SearchError> {
    if should_continue() {
        Ok(())
    } else {
        Err(SearchError::Cancelled)
    }
}

#[inline]
fn validate_active_deltas<T>(
    deltas: &[Vec<T>; COMBAT_STAT_COUNT],
    active: [bool; COMBAT_STAT_COUNT],
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<(), SearchError> {
    for stat in 0..COMBAT_STAT_COUNT {
        if !active[stat] {
            continue;
        }
        check_continue(should_continue)?;
        if deltas[stat].is_empty() {
            return Err(format!("exact DP stat {stat} is missing its zero delta").into());
        }
    }
    Ok(())
}

#[inline]
fn validate_stat_add_range(min_val: u8, max_add: usize) -> Result<(), SearchError> {
    let add_u8 = u8::try_from(max_add).map_err(|_| "exact DP addition exceeds u8".to_string())?;
    min_val
        .checked_add(add_u8)
        .ok_or_else(|| "exact DP combat stat exceeds u8".to_string())?;
    Ok(())
}

fn empty_dp_additions() -> DpAdditions {
    std::array::from_fn(|_| StatAdditions::Empty)
}

fn additions_to_dp(additions: &Additions) -> DpAdditions {
    std::array::from_fn(|stat| {
        if additions[stat].is_empty() {
            StatAdditions::Empty
        } else {
            StatAdditions::Sparse(additions[stat].clone())
        }
    })
}

fn compact_to_dp_result(
    compact: CompactDpResult,
    active: [bool; COMBAT_STAT_COUNT],
    track_additions: bool,
    slots: usize,
) -> DpResult {
    let mut additions: Additions = std::array::from_fn(|_| Vec::new());
    if track_additions {
        for (stat, entry) in compact.additions.into_iter().enumerate() {
            if !active[stat] {
                continue;
            }
            additions[stat] = match entry {
                StatAdditions::Empty => vec![Vec::new(); slots],
                StatAdditions::Mask(masks) => {
                    let mut expanded = vec![Vec::new(); slots];
                    for (destination, mut mask) in masks.into_iter().enumerate() {
                        if destination >= slots || mask == 0 {
                            continue;
                        }
                        let mut list = Vec::with_capacity(mask.count_ones() as usize);
                        while mask != 0 {
                            let add = mask.trailing_zeros() as u8;
                            mask &= mask - 1;
                            list.push(add);
                        }
                        expanded[destination] = list;
                    }
                    expanded
                }
                StatAdditions::Sparse(mut vecs) => {
                    vecs.resize_with(slots, Vec::new);
                    vecs
                }
            };
        }
    }
    DpResult {
        combat: compact.combat,
        additions,
        ranks: compact.ranks,
    }
}

#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub fn solve<const N: usize>(
    base: &[BigRational; N],
    deltas: &[Vec<[BigRational; N]>; COMBAT_STAT_COUNT],
    mins: Combat,
    active: [bool; COMBAT_STAT_COUNT],
    budget: usize,
    primary_only: bool,
    allowed: Option<&Additions>,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<DpResult, SearchError> {
    let slots = budget
        .checked_add(1)
        .ok_or_else(|| "exact DP budget is too large".to_string())?;
    check_continue(should_continue)?;
    let normalized = normalize(base, deltas, active, slots, should_continue)?;
    let dp_allowed = allowed.map(additions_to_dp);
    let compact = if normalized.fits_i128 {
        let (_base, small_deltas) = to_i128(&normalized)?;
        run_big_normalized_from_i128(
            &small_deltas,
            mins,
            active,
            budget,
            primary_only,
            primary_only,
            dp_allowed.as_ref(),
            true,
            should_continue,
        )?
    } else {
        let (kept_indices, compacted_deltas) = compact_big_deltas(
            &normalized.deltas,
            active,
            slots,
            primary_only,
            should_continue,
        )?;
        let _ = kept_indices;
        run_big_dp_compact(
            compacted_deltas,
            mins,
            active,
            budget,
            primary_only,
            primary_only,
            dp_allowed.as_ref(),
            true,
            should_continue,
        )?
    };
    Ok(compact_to_dp_result(compact, active, primary_only, slots))
}

#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub fn solve_exact<const N: usize>(
    base: &[ExactRational; N],
    deltas: &[Vec<[ExactRational; N]>; COMBAT_STAT_COUNT],
    mins: Combat,
    active: [bool; COMBAT_STAT_COUNT],
    budget: usize,
    primary_only: bool,
    allowed: Option<&Additions>,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<DpResult, SearchError> {
    let slots = budget
        .checked_add(1)
        .ok_or_else(|| "exact DP budget is too large".to_string())?;
    let dp_allowed = allowed.map(additions_to_dp);
    let compact = solve_exact_compact(
        base,
        deltas,
        mins,
        active,
        budget,
        primary_only,
        dp_allowed.as_ref(),
        true,
        should_continue,
    )?;
    Ok(compact_to_dp_result(compact, active, primary_only, slots))
}

#[allow(clippy::too_many_arguments)]
pub fn solve_exact_compact<const N: usize>(
    base: &[ExactRational; N],
    deltas: &[Vec<[ExactRational; N]>; COMBAT_STAT_COUNT],
    mins: Combat,
    active: [bool; COMBAT_STAT_COUNT],
    budget: usize,
    primary_only: bool,
    allowed: Option<&DpAdditions>,
    need_ranks: bool,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<CompactDpResult, SearchError> {
    let _ = base; // Constant base cancels out of every comparison and ranking.
    let slots = budget
        .checked_add(1)
        .ok_or_else(|| "exact DP budget is too large".to_string())?;
    check_continue(should_continue)?;
    validate_active_deltas(deltas, active, should_continue)?;
    let used_components = if primary_only { N.min(2) } else { N };
    let mut ticker = PollTicker::default();

    let kept_components = find_kept_exact_components(
        deltas,
        active,
        slots,
        used_components,
        &mut ticker,
        should_continue,
    )?;

    if kept_components.is_empty() {
        let stat_lens = std::array::from_fn(|i| deltas[i].len());
        return run_copy_dp_zero(
            mins,
            active,
            stat_lens,
            budget,
            primary_only,
            primary_only,
            allowed,
            need_ranks,
            should_continue,
        );
    }

    if kept_components.len() <= COMBAT_STAT_COUNT
        && let Some((small_deltas, max_bound)) = normalize_kept_small(
            deltas,
            active,
            slots,
            &kept_components,
            &mut ticker,
            should_continue,
        )?
    {
        if max_bound <= i128::from(i64::MAX) {
            return dispatch_copy_dp_i64(
                &small_deltas,
                kept_components.len(),
                mins,
                active,
                budget,
                primary_only,
                primary_only,
                allowed,
                need_ranks,
                should_continue,
            );
        } else {
            return dispatch_copy_dp_i128(
                &small_deltas,
                kept_components.len(),
                mins,
                active,
                budget,
                primary_only,
                primary_only,
                allowed,
                need_ranks,
                should_continue,
            );
        }
    }

    let big_deltas = normalize_kept_big(deltas, active, slots, &kept_components, should_continue)?;
    run_big_dp_compact(
        big_deltas,
        mins,
        active,
        budget,
        primary_only,
        primary_only,
        allowed,
        need_ranks,
        should_continue,
    )
}

/// Finds the best `(spend, combat)` in `p_min..=p_max` comparing raw completed active stats
/// (with inactive stats left at `mins`). Callers that must fill inactive stats before comparing
/// across different spends must use [`solve_exact_compact`] with `need_ranks: false` instead.
#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub fn solve_exact_best<const N: usize>(
    base: &[ExactRational; N],
    deltas: &[Vec<[ExactRational; N]>; COMBAT_STAT_COUNT],
    mins: Combat,
    active: [bool; COMBAT_STAT_COUNT],
    budget: usize,
    p_min: usize,
    p_max: usize,
    primary_only: bool,
    allowed: Option<&DpAdditions>,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<Option<(usize, Combat)>, SearchError> {
    let _ = base; // Constant base cancels out of every comparison.
    let slots = budget
        .checked_add(1)
        .ok_or_else(|| "exact DP budget is too large".to_string())?;
    check_continue(should_continue)?;
    validate_active_deltas(deltas, active, should_continue)?;
    let p_end = p_max.min(budget);
    if p_min > p_end {
        return Ok(None);
    }

    let used_components = if primary_only { N.min(2) } else { N };
    let mut ticker = PollTicker::default();
    let kept_components = find_kept_exact_components(
        deltas,
        active,
        slots,
        used_components,
        &mut ticker,
        should_continue,
    )?;

    if kept_components.is_empty() {
        let stat_lens = std::array::from_fn(|i| deltas[i].len());
        return run_copy_dp_zero_best(
            mins,
            active,
            stat_lens,
            budget,
            p_min,
            p_end,
            allowed,
            should_continue,
        );
    }

    if kept_components.len() <= COMBAT_STAT_COUNT
        && let Some((small_deltas, max_bound)) = normalize_kept_small(
            deltas,
            active,
            slots,
            &kept_components,
            &mut ticker,
            should_continue,
        )?
    {
        if max_bound <= i128::from(i64::MAX) {
            return dispatch_copy_dp_best_i64(
                &small_deltas,
                kept_components.len(),
                mins,
                active,
                budget,
                p_min,
                p_end,
                primary_only,
                allowed,
                should_continue,
            );
        } else {
            return dispatch_copy_dp_best_i128(
                &small_deltas,
                kept_components.len(),
                mins,
                active,
                budget,
                p_min,
                p_end,
                primary_only,
                allowed,
                should_continue,
            );
        }
    }

    let big_deltas = normalize_kept_big(deltas, active, slots, &kept_components, should_continue)?;
    run_big_dp_best(
        big_deltas,
        mins,
        active,
        budget,
        p_min,
        p_end,
        primary_only,
        allowed,
        should_continue,
    )
}

#[cfg_attr(not(test), allow(dead_code))]
struct Normalized<const N: usize> {
    base: BigKey<N>,
    deltas: BigDeltas<N>,
    fits_i128: bool,
}

fn find_kept_exact_components<const N: usize>(
    deltas: &[Vec<[ExactRational; N]>; COMBAT_STAT_COUNT],
    active: [bool; COMBAT_STAT_COUNT],
    slots: usize,
    used_components: usize,
    ticker: &mut PollTicker,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<Vec<usize>, SearchError> {
    let mut kept = Vec::with_capacity(used_components);
    for component in 0..used_components {
        check_continue(should_continue)?;
        let mut all_zero = true;
        'zero_check: for (stat, values) in deltas.iter().enumerate() {
            if !active[stat] {
                continue;
            }
            for value in values.iter().take(slots) {
                ticker.tick(should_continue)?;
                if !value[component].is_zero() {
                    all_zero = false;
                    break 'zero_check;
                }
            }
        }
        if all_zero {
            continue;
        }
        let mut duplicate = false;
        for &previous in &kept {
            let mut same = true;
            'dup_check: for (stat, values) in deltas.iter().enumerate() {
                if !active[stat] {
                    continue;
                }
                for value in values.iter().take(slots) {
                    ticker.tick(should_continue)?;
                    if value[component] != value[previous] {
                        same = false;
                        break 'dup_check;
                    }
                }
            }
            if same {
                duplicate = true;
                break;
            }
        }
        if !duplicate {
            kept.push(component);
        }
    }
    Ok(kept)
}

#[cfg_attr(not(test), allow(dead_code))]
fn compact_big_deltas<const N: usize>(
    deltas: &BigDeltas<N>,
    active: [bool; COMBAT_STAT_COUNT],
    slots: usize,
    primary_only: bool,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<(Vec<usize>, DynBigDeltas), SearchError> {
    let used_components = if primary_only { N.min(2) } else { N };
    let mut kept = Vec::with_capacity(used_components);
    for component in 0..used_components {
        check_continue(should_continue)?;
        let all_zero = deltas.iter().enumerate().all(|(stat, values)| {
            !active[stat]
                || values
                    .iter()
                    .take(slots)
                    .all(|value| value[component].is_zero())
        });
        if all_zero {
            continue;
        }
        let duplicate = kept.iter().any(|&previous| {
            deltas.iter().enumerate().all(|(stat, values)| {
                !active[stat]
                    || values
                        .iter()
                        .take(slots)
                        .all(|value| value[component] == value[previous])
            })
        });
        if !duplicate {
            kept.push(component);
        }
    }
    let mut out: [Vec<Vec<BigInt>>; COMBAT_STAT_COUNT] = std::array::from_fn(|_| Vec::new());
    for stat in 0..COMBAT_STAT_COUNT {
        if !active[stat] {
            continue;
        }
        let len = deltas[stat].len().min(slots);
        let mut stat_out = Vec::with_capacity(len);
        for row in deltas[stat].iter().take(len) {
            stat_out.push(
                kept.iter()
                    .map(|&component| row[component].clone())
                    .collect(),
            );
        }
        out[stat] = stat_out;
    }
    Ok((kept, out))
}

#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
fn run_big_normalized_from_i128<const N: usize>(
    deltas: &SmallDeltas<N>,
    mins: Combat,
    active: [bool; COMBAT_STAT_COUNT],
    budget: usize,
    primary_only: bool,
    track_additions: bool,
    allowed: Option<&DpAdditions>,
    need_ranks: bool,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<CompactDpResult, SearchError> {
    let slots = budget + 1;
    let used_components = if primary_only { N.min(2) } else { N };
    let mut kept = Vec::with_capacity(used_components);
    for component in 0..used_components {
        let all_zero = deltas.iter().enumerate().all(|(stat, values)| {
            !active[stat] || values.iter().take(slots).all(|v| v[component] == 0)
        });
        if all_zero {
            continue;
        }
        let dup = kept.iter().any(|&prev| {
            deltas.iter().enumerate().all(|(stat, values)| {
                !active[stat] || values.iter().take(slots).all(|v| v[component] == v[prev])
            })
        });
        if !dup {
            kept.push(component);
        }
    }
    if kept.is_empty() {
        let stat_lens = std::array::from_fn(|i| deltas[i].len());
        return run_copy_dp_zero(
            mins,
            active,
            stat_lens,
            budget,
            primary_only,
            track_additions,
            allowed,
            need_ranks,
            should_continue,
        );
    }
    let stat_lens: [usize; COMBAT_STAT_COUNT] = std::array::from_fn(|stat| {
        if active[stat] {
            deltas[stat].len().min(slots)
        } else {
            0
        }
    });
    let mut packed = FlatSmallDeltas::new(stat_lens, kept.len());
    let mut max_bound = 0_i128;
    let mut fits_i128 = true;
    for (k_idx, &component) in kept.iter().enumerate() {
        let col = packed.col_mut(k_idx);
        let mut write_idx = 0_usize;
        let mut bound = 0_i128;
        for (stat, &len) in stat_lens.iter().enumerate() {
            if len == 0 {
                continue;
            }
            let mut max_mag = 0_i128;
            for row in deltas[stat].iter().take(len) {
                let value = row[component];
                col[write_idx] = value;
                write_idx += 1;
                let Some(mag) = value.checked_abs() else {
                    fits_i128 = false;
                    continue;
                };
                max_mag = max_mag.max(mag);
            }
            if fits_i128 {
                match bound.checked_add(max_mag) {
                    Some(next) => bound = next,
                    None => fits_i128 = false,
                }
            }
        }
        debug_assert_eq!(write_idx, packed.total_values);
        max_bound = max_bound.max(bound);
    }
    if fits_i128 && kept.len() <= COMBAT_STAT_COUNT {
        if max_bound <= i128::from(i64::MAX) {
            return dispatch_copy_dp_i64(
                &packed,
                kept.len(),
                mins,
                active,
                budget,
                primary_only,
                track_additions,
                allowed,
                need_ranks,
                should_continue,
            );
        }
        return dispatch_copy_dp_i128(
            &packed,
            kept.len(),
            mins,
            active,
            budget,
            primary_only,
            track_additions,
            allowed,
            need_ranks,
            should_continue,
        );
    }
    let big: [Vec<Vec<BigInt>>; COMBAT_STAT_COUNT] = std::array::from_fn(|stat| {
        let len = stat_lens[stat];
        (0..len)
            .map(|add| {
                (0..kept.len())
                    .map(|k| BigInt::from(packed.stat_slice(k, stat)[add]))
                    .collect()
            })
            .collect()
    });
    run_big_dp_compact(
        big,
        mins,
        active,
        budget,
        primary_only,
        track_additions,
        allowed,
        need_ranks,
        should_continue,
    )
}

#[cfg_attr(not(test), allow(dead_code))]
fn normalize<const N: usize>(
    base: &[BigRational; N],
    deltas: &[Vec<[BigRational; N]>; COMBAT_STAT_COUNT],
    active: [bool; COMBAT_STAT_COUNT],
    slots: usize,
    should_continue: &mut dyn FnMut() -> bool,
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

fn normalize_kept_big<const N: usize>(
    deltas: &[Vec<[ExactRational; N]>; COMBAT_STAT_COUNT],
    active: [bool; COMBAT_STAT_COUNT],
    slots: usize,
    kept_components: &[usize],
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<[Vec<Vec<BigInt>>; COMBAT_STAT_COUNT], SearchError> {
    let mut out: [Vec<Vec<BigInt>>; COMBAT_STAT_COUNT] = std::array::from_fn(|_| Vec::new());
    let stat_lens: [usize; COMBAT_STAT_COUNT] = std::array::from_fn(|stat| {
        if active[stat] {
            deltas[stat].len().min(slots)
        } else {
            0
        }
    });
    for stat in 0..COMBAT_STAT_COUNT {
        if active[stat] {
            out[stat] = vec![vec![BigInt::zero(); kept_components.len()]; stat_lens[stat]];
        }
    }
    let total_values: usize = stat_lens.iter().sum();
    let mut values = Vec::with_capacity(total_values);
    for (k_idx, &component) in kept_components.iter().enumerate() {
        check_continue(should_continue)?;
        let mut denominator_exponent = Some(0usize);
        let mut denominator = None;
        for (stat, stat_deltas) in deltas.iter().enumerate() {
            if !active[stat] {
                continue;
            }
            for delta in stat_deltas.iter().take(slots) {
                check_continue(should_continue)?;
                let big = delta[component].to_big();
                collect_denominator(&mut denominator_exponent, &mut denominator, big.denom());
            }
        }
        values.clear();
        let denominator = denominator.as_ref();
        for (stat, stat_deltas) in deltas.iter().enumerate() {
            if !active[stat] {
                continue;
            }
            for delta in stat_deltas.iter().take(slots) {
                check_continue(should_continue)?;
                let big = delta[component].to_big();
                values.push(match denominator_exponent {
                    Some(exponent) => scale_rational_dyadic(&big, exponent),
                    None => scale_rational(&big, denominator.expect("generic denominator")),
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
        if !divisor.is_zero() && !divisor.is_one() {
            for value in &mut values {
                check_continue(should_continue)?;
                *value /= &divisor;
            }
        }
        let mut idx = 0;
        for (stat, &len) in stat_lens.iter().enumerate() {
            if !active[stat] {
                continue;
            }
            for row in out[stat].iter_mut().take(len) {
                row[k_idx] = std::mem::take(&mut values[idx]);
                idx += 1;
            }
        }
    }
    Ok(out)
}

/// Computes the checked sum of per-active-stat max absolute values for a flat slice of
/// normalized integer delta values laid out sequentially by active stat.
#[inline]
fn checked_max_bound_flat(values: &[i128], stat_lens: &[usize; COMBAT_STAT_COUNT]) -> Option<i128> {
    let mut offset = 0usize;
    let mut bound = 0_i128;
    for &len in stat_lens {
        if len == 0 {
            continue;
        }
        let mut max_mag = 0_i128;
        for &val in &values[offset..offset + len] {
            let mag = val.checked_abs()?;
            if mag > max_mag {
                max_mag = mag;
            }
        }
        bound = bound.checked_add(max_mag)?;
        offset += len;
    }
    Some(bound)
}

/// Normalizes kept components into `i128` using:
/// 1. Dyadic bit-shift fast path when all denominators are powers of 2 (zero divisions).
/// 2. Immediate common power-of-2 stripping (`min_tz` right shift).
/// 3. Early overflow-bound check: if `max_bound <= i64::MAX`, skip odd GCD entirely.
/// 4. Stein's binary GCD (switching to native `u64` once both operands fit in `u64`)
///    with immediate exit when `divisor == 1`.
fn normalize_kept_small<const N: usize>(
    deltas: &[Vec<[ExactRational; N]>; COMBAT_STAT_COUNT],
    active: [bool; COMBAT_STAT_COUNT],
    slots: usize,
    kept_components: &[usize],
    ticker: &mut PollTicker,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<Option<(FlatSmallDeltas, i128)>, SearchError> {
    let stat_lens: [usize; COMBAT_STAT_COUNT] = std::array::from_fn(|stat| {
        if active[stat] {
            deltas[stat].len().min(slots)
        } else {
            0
        }
    });
    let k_count = kept_components.len();

    // Verify all active kept values have small i128 representations.
    for &component in kept_components {
        check_continue(should_continue)?;
        for (stat, stat_deltas) in deltas.iter().enumerate() {
            if !active[stat] {
                continue;
            }
            for delta in stat_deltas.iter().take(stat_lens[stat]) {
                ticker.tick(should_continue)?;
                if delta[component].small().is_none() {
                    return Ok(None);
                }
            }
        }
    }

    let mut out = FlatSmallDeltas::new(stat_lens, k_count);
    let total_values = out.total_values;
    let mut overall_max_bound = 0_i128;

    for (k_idx, &component) in kept_components.iter().enumerate() {
        check_continue(should_continue)?;
        let mut all_dyadic = true;
        let mut max_tz = 0_u32;
        let mut denominator = 1_i128;

        for (stat, stat_deltas) in deltas.iter().enumerate() {
            if !active[stat] {
                continue;
            }
            for delta in stat_deltas.iter().take(stat_lens[stat]) {
                ticker.tick(should_continue)?;
                let value = delta[component]
                    .small()
                    .expect("small representation checked");
                let denom = *value.denom();
                if all_dyadic {
                    if is_power_of_two(denom) {
                        max_tz = max_tz.max(denom.trailing_zeros());
                        continue;
                    }
                    all_dyadic = false;
                    denominator = if max_tz >= 127 {
                        return Ok(None);
                    } else {
                        1_i128 << max_tz
                    };
                }
                let Some(next_denom) = checked_lcm_i128(denominator, denom) else {
                    return Ok(None);
                };
                denominator = next_denom;
            }
        }

        let col = out.col_mut(k_idx);
        let mut min_tz = 128_u32;
        let mut write_idx = 0_usize;
        if all_dyadic {
            for (stat, stat_deltas) in deltas.iter().enumerate() {
                if !active[stat] {
                    continue;
                }
                for delta in stat_deltas.iter().take(stat_lens[stat]) {
                    ticker.tick(should_continue)?;
                    let value = delta[component]
                        .small()
                        .expect("small representation checked");
                    let shift = max_tz - value.denom().trailing_zeros();
                    let Some(scaled) = checked_mul_pow2_i128(*value.numer(), shift) else {
                        return Ok(None);
                    };
                    if scaled != 0 {
                        min_tz = min_tz.min(scaled.trailing_zeros());
                    }
                    col[write_idx] = scaled;
                    write_idx += 1;
                }
            }
        } else {
            for (stat, stat_deltas) in deltas.iter().enumerate() {
                if !active[stat] {
                    continue;
                }
                for delta in stat_deltas.iter().take(stat_lens[stat]) {
                    ticker.tick(should_continue)?;
                    let value = delta[component]
                        .small()
                        .expect("small representation checked");
                    let Some(scaled) = checked_scale_ratio(value, denominator) else {
                        return Ok(None);
                    };
                    if scaled != 0 {
                        min_tz = min_tz.min(scaled.trailing_zeros());
                    }
                    col[write_idx] = scaled;
                    write_idx += 1;
                }
            }
        }
        debug_assert_eq!(write_idx, total_values);

        // Step (a): Strip common power-of-2 factor via pure bit-shift (zero divisions).
        if min_tz > 0 && min_tz < 128 {
            for value in &mut *col {
                ticker.tick(should_continue)?;
                // Every non-zero value is divisible by 2^min_tz, so arithmetic shift is exact.
                *value >>= min_tz;
            }
        }

        // Step (b): If max_bound already fits in i64::MAX, skip odd GCD completely!
        let mut bound_opt = checked_max_bound_flat(col, &stat_lens);
        let skip_odd_gcd = bound_opt.is_some_and(|b| b <= i128::from(i64::MAX));

        if !skip_odd_gcd {
            // Step (c): Odd GCD via Stein's binary GCD (zero u128 divisions).
            let mut divisor = 0_u128;
            for &value in col.iter() {
                ticker.tick(should_continue)?;
                let Some(abs_val) = value.checked_abs() else {
                    return Ok(None);
                };
                if abs_val == 0 {
                    continue;
                }
                let mut odd_mag = abs_val as u128;
                odd_mag >>= odd_mag.trailing_zeros();
                if divisor == 0 {
                    divisor = odd_mag;
                } else if odd_mag != divisor {
                    divisor = binary_gcd_odd_u128(divisor, odd_mag);
                }
                if divisor == 1 {
                    break;
                }
            }
            if divisor > 1 {
                let mut offset = 0usize;
                let mut new_bound = 0_i128;
                for &len in &stat_lens {
                    if len == 0 {
                        continue;
                    }
                    let mut max_mag = 0_i128;
                    for value in &mut col[offset..offset + len] {
                        ticker.tick(should_continue)?;
                        let divided = div_i128_by_u128(*value, divisor);
                        *value = divided;
                        let mag = divided.abs();
                        if mag > max_mag {
                            max_mag = mag;
                        }
                    }
                    let Some(next) = new_bound.checked_add(max_mag) else {
                        return Ok(None);
                    };
                    new_bound = next;
                    offset += len;
                }
                bound_opt = Some(new_bound);
            }
        }

        let Some(component_bound) = bound_opt else {
            return Ok(None);
        };
        if component_bound > overall_max_bound {
            overall_max_bound = component_bound;
        }
    }

    Ok(Some((out, overall_max_bound)))
}

#[cfg_attr(not(test), allow(dead_code))]
fn normalize_small<const N: usize>(
    base: &[ExactRational; N],
    deltas: &[Vec<[ExactRational; N]>; COMBAT_STAT_COUNT],
    active: [bool; COMBAT_STAT_COUNT],
    slots: usize,
    should_continue: &mut dyn FnMut() -> bool,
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

        let mut all_dyadic = is_power_of_two(*base_value.denom());
        let mut max_tz = if all_dyadic {
            base_value.denom().trailing_zeros()
        } else {
            0
        };
        let mut denominator = if all_dyadic {
            1_i128
        } else {
            *base_value.denom()
        };

        for (stat, stat_deltas) in deltas.iter().enumerate() {
            if !active[stat] {
                continue;
            }
            for delta in stat_deltas.iter().take(slots) {
                ticker.tick(should_continue)?;
                let value = delta[component]
                    .small()
                    .expect("small normalization checked delta values");
                let denom = *value.denom();
                if all_dyadic {
                    if is_power_of_two(denom) {
                        max_tz = max_tz.max(denom.trailing_zeros());
                        continue;
                    }
                    all_dyadic = false;
                    denominator = if max_tz >= 127 {
                        return Ok(None);
                    } else {
                        1_i128 << max_tz
                    };
                }
                let Some(next_denom) = checked_lcm_i128(denominator, denom) else {
                    return Ok(None);
                };
                denominator = next_denom;
            }
        }

        let mut values = Vec::with_capacity(
            1 + (0..COMBAT_STAT_COUNT)
                .filter(|&stat| active[stat])
                .map(|stat| normalized_deltas[stat].len())
                .sum::<usize>(),
        );
        let mut min_tz = 128_u32;
        if all_dyadic {
            let shift = max_tz - base_value.denom().trailing_zeros();
            let Some(value) = checked_mul_pow2_i128(*base_value.numer(), shift) else {
                return Ok(None);
            };
            if value != 0 {
                min_tz = min_tz.min(value.trailing_zeros());
            }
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
                    let shift = max_tz - value.denom().trailing_zeros();
                    let Some(value) = checked_mul_pow2_i128(*value.numer(), shift) else {
                        return Ok(None);
                    };
                    if value != 0 {
                        min_tz = min_tz.min(value.trailing_zeros());
                    }
                    values.push(value);
                }
            }
        } else {
            let Some(value) = checked_scale_ratio(base_value, denominator) else {
                return Ok(None);
            };
            if value != 0 {
                min_tz = min_tz.min(value.trailing_zeros());
            }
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
                    if value != 0 {
                        min_tz = min_tz.min(value.trailing_zeros());
                    }
                    values.push(value);
                }
            }
        }

        if min_tz > 0 && min_tz < 128 {
            for value in &mut values {
                ticker.tick(should_continue)?;
                *value >>= min_tz;
            }
        }

        // Compute bound after power-of-2 stripping; skip odd GCD if already <= i64::MAX.
        let mut bound_check = values[0].checked_abs();
        if let Some(mut bound) = bound_check {
            let mut idx = 1usize;
            for stat in 0..COMBAT_STAT_COUNT {
                if !active[stat] {
                    continue;
                }
                let len = normalized_deltas[stat].len();
                let mut max_delta = 0_i128;
                for &v in &values[idx..idx + len] {
                    let Some(mag) = v.checked_abs() else {
                        bound_check = None;
                        break;
                    };
                    max_delta = max_delta.max(mag);
                }
                bound_check = bound_check.and_then(|_| bound.checked_add(max_delta));
                let Some(next) = bound_check else {
                    break;
                };
                bound = next;
                idx += len;
            }
        }

        let skip_odd_gcd = bound_check.is_some_and(|b| b <= i128::from(i64::MAX));
        if !skip_odd_gcd {
            let mut divisor = 0_u128;
            for &value in &values {
                ticker.tick(should_continue)?;
                let Some(magnitude) = value.checked_abs() else {
                    return Ok(None);
                };
                if magnitude == 0 {
                    continue;
                }
                let mut odd_mag = magnitude as u128;
                odd_mag >>= odd_mag.trailing_zeros();
                if divisor == 0 {
                    divisor = odd_mag;
                } else if odd_mag != divisor {
                    divisor = binary_gcd_odd_u128(divisor, odd_mag);
                }
                if divisor == 1 {
                    break;
                }
            }
            if divisor > 1 {
                for value in &mut values {
                    ticker.tick(should_continue)?;
                    *value = div_i128_by_u128(*value, divisor);
                }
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

#[inline(always)]
fn is_power_of_two(value: i128) -> bool {
    value > 0 && value & (value - 1) == 0
}

#[inline(always)]
fn binary_gcd_u64(mut a: u64, mut b: u64) -> u64 {
    if a == 0 {
        return b;
    }
    if b == 0 {
        return a;
    }
    let shift = (a | b).trailing_zeros();
    a >>= a.trailing_zeros();
    if a == 1 {
        return 1_u64 << shift;
    }
    loop {
        b >>= b.trailing_zeros();
        if b == 1 {
            return 1_u64 << shift;
        }
        if a > b {
            std::mem::swap(&mut a, &mut b);
        }
        b -= a;
        if b == 0 {
            return a << shift;
        }
    }
}

/// Stein's binary GCD for `u128`, switching to native `u64` as soon as both operands fit in
/// `u64` (zero software `u128` divisions).
#[inline]
fn binary_gcd_u128(mut a: u128, mut b: u128) -> u128 {
    if a <= u64::MAX as u128 && b <= u64::MAX as u128 {
        return u128::from(binary_gcd_u64(a as u64, b as u64));
    }
    if a == 0 {
        return b;
    }
    if b == 0 {
        return a;
    }
    let shift = (a | b).trailing_zeros();
    a >>= a.trailing_zeros();
    if a == 1 {
        return 1_u128 << shift;
    }
    loop {
        b >>= b.trailing_zeros();
        if b == 1 {
            return 1_u128 << shift;
        }
        if a <= u64::MAX as u128 && b <= u64::MAX as u128 {
            return u128::from(binary_gcd_u64(a as u64, b as u64)) << shift;
        }
        if a > b {
            std::mem::swap(&mut a, &mut b);
        }
        b -= a;
        if b == 0 {
            return a << shift;
        }
    }
}

/// Stein's binary GCD specialized for two nonzero odd `u128` operands.
#[inline]
fn binary_gcd_odd_u128(mut a: u128, mut b: u128) -> u128 {
    debug_assert!(a & 1 == 1 && b & 1 == 1);
    if a == 1 || b == 1 {
        return 1;
    }
    loop {
        if a <= u64::MAX as u128 && b <= u64::MAX as u128 {
            return u128::from(binary_gcd_u64(a as u64, b as u64));
        }
        if a > b {
            std::mem::swap(&mut a, &mut b);
        }
        b -= a;
        if b == 0 {
            return a;
        }
        b >>= b.trailing_zeros();
        if b == 1 {
            return 1;
        }
    }
}

#[inline]
fn div_i128_by_u128(value: i128, divisor: u128) -> i128 {
    debug_assert!(divisor > 0 && value != i128::MIN);
    let mag = value.unsigned_abs();
    let q = if mag <= u64::MAX as u128 && divisor <= u64::MAX as u128 {
        u128::from((mag as u64) / (divisor as u64))
    } else {
        mag / divisor
    };
    if value < 0 { -(q as i128) } else { q as i128 }
}

#[inline]
fn checked_mul_pow2_i128(value: i128, shift: u32) -> Option<i128> {
    if value == i128::MIN {
        return None;
    }
    if value == 0 || shift == 0 {
        return Some(value);
    }
    if shift >= 127 {
        return None;
    }
    let mag = value.unsigned_abs();
    if mag > (i128::MAX as u128) >> shift {
        return None;
    }
    Some(value << shift)
}

fn checked_lcm_i128(left: i128, right: i128) -> Option<i128> {
    if left <= 0 || right <= 0 {
        return None;
    }
    if left == right || left >> left.trailing_zeros() == right >> right.trailing_zeros() {
        return Some(left.max(right));
    }
    let divisor = binary_gcd_u128(left as u128, right as u128) as i128;
    let reduced = div_i128_by_u128(left, divisor as u128);
    reduced.checked_mul(right)
}

fn checked_scale_ratio(value: &Ratio<i128>, denominator: i128) -> Option<i128> {
    let numer = *value.numer();
    let denom = *value.denom();
    if numer == i128::MIN || denom <= 0 || denominator <= 0 {
        return None;
    }
    if denominator == denom {
        return Some(numer);
    }
    let source_shift = denom.trailing_zeros();
    let target_shift = denominator.trailing_zeros();
    if target_shift >= source_shift && (denominator >> target_shift) == (denom >> source_shift) {
        return checked_mul_pow2_i128(numer, target_shift - source_shift);
    }
    if denominator % denom != 0 {
        return None;
    }
    let multiplier = denominator.checked_div(denom)?;
    let scaled = numer.checked_mul(multiplier)?;
    if scaled == i128::MIN {
        None
    } else {
        Some(scaled)
    }
}

#[cfg_attr(not(test), allow(dead_code))]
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

#[inline(always)]
fn add_key<I: DpInt, const M: usize>(prev: &[I; M], delta: &[I; M]) -> [I; M] {
    let mut out = [I::zero(); M];
    for c in 0..M {
        out[c] = prev[c] + delta[c];
    }
    out
}

#[inline(always)]
fn cmp_add_key<I: DpInt, const M: usize>(prev: &[I; M], delta: &[I; M], best: &[I; M]) -> Ordering {
    for c in 0..M {
        let ord = (prev[c] + delta[c]).cmp(&best[c]);
        if ord != Ordering::Equal {
            return ord;
        }
    }
    Ordering::Equal
}

fn convert_deltas_i64<const M: usize>(
    source: &FlatSmallDeltas,
) -> [Vec<[i64; M]>; COMBAT_STAT_COUNT] {
    debug_assert!(source.k_count >= M);
    let cols: [&[i128]; M] = std::array::from_fn(|c| source.col(c));
    std::array::from_fn(|stat| {
        let offset = source.stat_offsets[stat];
        let len = source.stat_lens[stat];
        let slices: [&[i128]; M] = std::array::from_fn(|c| &cols[c][offset..offset + len]);
        (0..len)
            .map(|add| std::array::from_fn(|c| slices[c][add] as i64))
            .collect()
    })
}

fn convert_deltas_i128<const M: usize>(
    source: &FlatSmallDeltas,
) -> [Vec<[i128; M]>; COMBAT_STAT_COUNT] {
    debug_assert!(source.k_count >= M);
    let cols: [&[i128]; M] = std::array::from_fn(|c| source.col(c));
    std::array::from_fn(|stat| {
        let offset = source.stat_offsets[stat];
        let len = source.stat_lens[stat];
        let slices: [&[i128]; M] = std::array::from_fn(|c| &cols[c][offset..offset + len]);
        (0..len)
            .map(|add| std::array::from_fn(|c| slices[c][add]))
            .collect()
    })
}

#[allow(clippy::too_many_arguments)]
fn dispatch_copy_dp_i64(
    source: &FlatSmallDeltas,
    kept_len: usize,
    mins: Combat,
    active: [bool; COMBAT_STAT_COUNT],
    budget: usize,
    primary_only: bool,
    track_additions: bool,
    allowed: Option<&DpAdditions>,
    need_ranks: bool,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<CompactDpResult, SearchError> {
    match kept_len {
        0 => run_copy_dp_zero(
            mins,
            active,
            source.stat_lens(),
            budget,
            primary_only,
            track_additions,
            allowed,
            need_ranks,
            should_continue,
        ),
        1 => run_copy_dp::<i64, 1>(
            convert_deltas_i64(source),
            mins,
            active,
            budget,
            primary_only,
            track_additions,
            allowed,
            need_ranks,
            should_continue,
        ),
        2 => run_copy_dp::<i64, 2>(
            convert_deltas_i64(source),
            mins,
            active,
            budget,
            primary_only,
            track_additions,
            allowed,
            need_ranks,
            should_continue,
        ),
        3 => run_copy_dp::<i64, 3>(
            convert_deltas_i64(source),
            mins,
            active,
            budget,
            primary_only,
            track_additions,
            allowed,
            need_ranks,
            should_continue,
        ),
        4 => run_copy_dp::<i64, 4>(
            convert_deltas_i64(source),
            mins,
            active,
            budget,
            primary_only,
            track_additions,
            allowed,
            need_ranks,
            should_continue,
        ),
        5 => run_copy_dp::<i64, 5>(
            convert_deltas_i64(source),
            mins,
            active,
            budget,
            primary_only,
            track_additions,
            allowed,
            need_ranks,
            should_continue,
        ),
        _ => unreachable!("kept_len checked <= 5"),
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_copy_dp_i128(
    source: &FlatSmallDeltas,
    kept_len: usize,
    mins: Combat,
    active: [bool; COMBAT_STAT_COUNT],
    budget: usize,
    primary_only: bool,
    track_additions: bool,
    allowed: Option<&DpAdditions>,
    need_ranks: bool,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<CompactDpResult, SearchError> {
    match kept_len {
        0 => run_copy_dp_zero(
            mins,
            active,
            source.stat_lens(),
            budget,
            primary_only,
            track_additions,
            allowed,
            need_ranks,
            should_continue,
        ),
        1 => run_copy_dp::<i128, 1>(
            convert_deltas_i128(source),
            mins,
            active,
            budget,
            primary_only,
            track_additions,
            allowed,
            need_ranks,
            should_continue,
        ),
        2 => run_copy_dp::<i128, 2>(
            convert_deltas_i128(source),
            mins,
            active,
            budget,
            primary_only,
            track_additions,
            allowed,
            need_ranks,
            should_continue,
        ),
        3 => run_copy_dp::<i128, 3>(
            convert_deltas_i128(source),
            mins,
            active,
            budget,
            primary_only,
            track_additions,
            allowed,
            need_ranks,
            should_continue,
        ),
        4 => run_copy_dp::<i128, 4>(
            convert_deltas_i128(source),
            mins,
            active,
            budget,
            primary_only,
            track_additions,
            allowed,
            need_ranks,
            should_continue,
        ),
        5 => run_copy_dp::<i128, 5>(
            convert_deltas_i128(source),
            mins,
            active,
            budget,
            primary_only,
            track_additions,
            allowed,
            need_ranks,
            should_continue,
        ),
        _ => unreachable!("kept_len checked <= 5"),
    }
}

#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
fn dispatch_copy_dp_best_i64(
    source: &FlatSmallDeltas,
    kept_len: usize,
    mins: Combat,
    active: [bool; COMBAT_STAT_COUNT],
    budget: usize,
    p_min: usize,
    p_max: usize,
    primary_only: bool,
    allowed: Option<&DpAdditions>,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<Option<(usize, Combat)>, SearchError> {
    match kept_len {
        0 => run_copy_dp_zero_best(
            mins,
            active,
            source.stat_lens(),
            budget,
            p_min,
            p_max,
            allowed,
            should_continue,
        ),
        1 => run_copy_dp_best::<i64, 1>(
            convert_deltas_i64(source),
            mins,
            active,
            budget,
            p_min,
            p_max,
            primary_only,
            allowed,
            should_continue,
        ),
        2 => run_copy_dp_best::<i64, 2>(
            convert_deltas_i64(source),
            mins,
            active,
            budget,
            p_min,
            p_max,
            primary_only,
            allowed,
            should_continue,
        ),
        3 => run_copy_dp_best::<i64, 3>(
            convert_deltas_i64(source),
            mins,
            active,
            budget,
            p_min,
            p_max,
            primary_only,
            allowed,
            should_continue,
        ),
        4 => run_copy_dp_best::<i64, 4>(
            convert_deltas_i64(source),
            mins,
            active,
            budget,
            p_min,
            p_max,
            primary_only,
            allowed,
            should_continue,
        ),
        5 => run_copy_dp_best::<i64, 5>(
            convert_deltas_i64(source),
            mins,
            active,
            budget,
            p_min,
            p_max,
            primary_only,
            allowed,
            should_continue,
        ),
        _ => unreachable!("kept_len checked <= 5"),
    }
}

#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
fn dispatch_copy_dp_best_i128(
    source: &FlatSmallDeltas,
    kept_len: usize,
    mins: Combat,
    active: [bool; COMBAT_STAT_COUNT],
    budget: usize,
    p_min: usize,
    p_max: usize,
    primary_only: bool,
    allowed: Option<&DpAdditions>,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<Option<(usize, Combat)>, SearchError> {
    match kept_len {
        0 => run_copy_dp_zero_best(
            mins,
            active,
            source.stat_lens(),
            budget,
            p_min,
            p_max,
            allowed,
            should_continue,
        ),
        1 => run_copy_dp_best::<i128, 1>(
            convert_deltas_i128(source),
            mins,
            active,
            budget,
            p_min,
            p_max,
            primary_only,
            allowed,
            should_continue,
        ),
        2 => run_copy_dp_best::<i128, 2>(
            convert_deltas_i128(source),
            mins,
            active,
            budget,
            p_min,
            p_max,
            primary_only,
            allowed,
            should_continue,
        ),
        3 => run_copy_dp_best::<i128, 3>(
            convert_deltas_i128(source),
            mins,
            active,
            budget,
            p_min,
            p_max,
            primary_only,
            allowed,
            should_continue,
        ),
        4 => run_copy_dp_best::<i128, 4>(
            convert_deltas_i128(source),
            mins,
            active,
            budget,
            p_min,
            p_max,
            primary_only,
            allowed,
            should_continue,
        ),
        5 => run_copy_dp_best::<i128, 5>(
            convert_deltas_i128(source),
            mins,
            active,
            budget,
            p_min,
            p_max,
            primary_only,
            allowed,
            should_continue,
        ),
        _ => unreachable!("kept_len checked <= 5"),
    }
}

fn active_stats_list(active: [bool; COMBAT_STAT_COUNT]) -> ([usize; COMBAT_STAT_COUNT], usize) {
    let mut list = [0usize; COMBAT_STAT_COUNT];
    let mut count = 0usize;
    for (stat, &is_active) in active.iter().enumerate() {
        if is_active {
            list[count] = stat;
            count += 1;
        }
    }
    (list, count)
}

#[inline]
fn singleton_additions(max_spend: usize, slots: usize) -> StatAdditions {
    if max_spend < 128 {
        let mut masks = vec![0_u128; slots];
        for (d, slot) in masks.iter_mut().enumerate().take(max_spend + 1) {
            *slot = 1_u128 << d;
        }
        StatAdditions::Mask(masks)
    } else {
        let mut sparse = vec![Vec::new(); slots];
        for (d, slot) in sparse.iter_mut().enumerate().take(max_spend + 1) {
            slot.push(d as u8);
        }
        StatAdditions::Sparse(sparse)
    }
}

#[allow(clippy::too_many_arguments)]
fn run_copy_dp_zero(
    mins: Combat,
    active: [bool; COMBAT_STAT_COUNT],
    stat_lens: [usize; COMBAT_STAT_COUNT],
    budget: usize,
    primary_only: bool,
    track_additions: bool,
    allowed: Option<&DpAdditions>,
    need_ranks: bool,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<CompactDpResult, SearchError> {
    let dummy_deltas: [Vec<[i64; 0]>; COMBAT_STAT_COUNT] = std::array::from_fn(|stat| {
        if active[stat] {
            vec![[]; stat_lens[stat].min(budget + 1)]
        } else {
            Vec::new()
        }
    });
    run_copy_dp::<i64, 0>(
        dummy_deltas,
        mins,
        active,
        budget,
        primary_only,
        track_additions,
        allowed,
        need_ranks,
        should_continue,
    )
}

#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
fn run_copy_dp_zero_best(
    mins: Combat,
    active: [bool; COMBAT_STAT_COUNT],
    stat_lens: [usize; COMBAT_STAT_COUNT],
    budget: usize,
    p_min: usize,
    p_max: usize,
    allowed: Option<&DpAdditions>,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<Option<(usize, Combat)>, SearchError> {
    let dummy_deltas: [Vec<[i64; 0]>; COMBAT_STAT_COUNT] = std::array::from_fn(|stat| {
        if active[stat] {
            vec![[]; stat_lens[stat].min(budget + 1)]
        } else {
            Vec::new()
        }
    });
    run_copy_dp_best::<i64, 0>(
        dummy_deltas,
        mins,
        active,
        budget,
        p_min,
        p_max,
        false,
        allowed,
        should_continue,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_copy_dp<I: DpInt, const M: usize>(
    deltas: [Vec<[I; M]>; COMBAT_STAT_COUNT],
    mins: Combat,
    active: [bool; COMBAT_STAT_COUNT],
    budget: usize,
    primary_only: bool,
    track_additions: bool,
    allowed: Option<&DpAdditions>,
    need_ranks: bool,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<CompactDpResult, SearchError> {
    let slots = budget + 1;
    let mins_packed = pack_combat(mins);
    let (active_list, active_count) = active_stats_list(active);

    if active_count == 0 {
        let mut combat = vec![None; slots];
        combat[0] = Some(mins);
        let ranks = if need_ranks {
            let mut r = vec![None; slots];
            r[0] = Some(0);
            r
        } else {
            Vec::new()
        };
        return Ok(CompactDpResult {
            combat,
            additions: empty_dp_additions(),
            ranks,
        });
    }

    if allowed.is_none() && active_count == 1 {
        return run_copy_dp_one(
            &deltas,
            mins,
            mins_packed,
            active_list[0],
            budget,
            track_additions,
            need_ranks,
            should_continue,
        );
    }

    if allowed.is_none() && active_count == 2 {
        return run_copy_dp_two(
            &deltas,
            mins,
            mins_packed,
            active_list[0],
            active_list[1],
            budget,
            primary_only,
            track_additions,
            need_ranks,
            should_continue,
        );
    }

    if let Some(allowed) = allowed {
        run_copy_dp_masked(
            &deltas,
            mins,
            mins_packed,
            &active_list[..active_count],
            budget,
            primary_only,
            track_additions,
            allowed,
            need_ranks,
            should_continue,
        )
    } else {
        run_copy_dp_dense(
            &deltas,
            mins,
            mins_packed,
            &active_list[..active_count],
            budget,
            primary_only,
            track_additions,
            need_ranks,
            should_continue,
        )
    }
}

#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
fn run_copy_dp_best<I: DpInt, const M: usize>(
    deltas: [Vec<[I; M]>; COMBAT_STAT_COUNT],
    mins: Combat,
    active: [bool; COMBAT_STAT_COUNT],
    budget: usize,
    p_min: usize,
    p_max: usize,
    primary_only: bool,
    allowed: Option<&DpAdditions>,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<Option<(usize, Combat)>, SearchError> {
    let mins_packed = pack_combat(mins);
    let (active_list, active_count) = active_stats_list(active);

    if active_count == 0 {
        return if p_min == 0 {
            Ok(Some((0, mins)))
        } else {
            Ok(None)
        };
    }

    if allowed.is_none() && active_count == 1 {
        let s0 = active_list[0];
        let cap0 = deltas[s0].len() - 1;
        let max_spend = budget.min(cap0);
        validate_stat_add_range(mins[s0], max_spend)?;
        let d_end = p_max.min(max_spend);
        if p_min > d_end {
            return Ok(None);
        }
        let mut ticker = PollTicker::default();
        let d0 = &deltas[s0];
        let mut best_key = d0[p_min];
        let mut best_d = p_min;
        let mut best_combat = set_combat_stat(mins_packed, s0, mins[s0] + p_min as u8);
        for (d, &key) in d0.iter().enumerate().take(d_end + 1).skip(p_min + 1) {
            ticker.tick(should_continue)?;
            if key > best_key {
                best_key = key;
                best_d = d;
                best_combat = set_combat_stat(mins_packed, s0, mins[s0] + d as u8);
            }
        }
        return Ok(Some((best_d, unpack_combat(best_combat))));
    }

    if allowed.is_none() && active_count == 2 {
        let s0 = active_list[0];
        let s1 = active_list[1];
        let cap0 = deltas[s0].len() - 1;
        let cap1 = deltas[s1].len() - 1;
        validate_stat_add_range(mins[s0], budget.min(cap0))?;
        validate_stat_add_range(mins[s1], budget.min(cap1))?;
        let max_reachable = budget.min(cap0 + cap1);
        let d_end = p_max.min(max_reachable);
        if p_min > d_end {
            return Ok(None);
        }
        let mut ticker = PollTicker::default();
        let d0 = &deltas[s0];
        let d1 = &deltas[s1];
        let min0 = mins[s0];
        let min1 = mins[s1];
        let mut global: Option<([I; M], usize, u64)> = None;
        for d in p_min..=d_end {
            ticker.tick(should_continue)?;
            let v1_max = d.min(cap1);
            let v1_min = d.saturating_sub(cap0);
            let mut best_key = add_key(&d0[d - v1_max], &d1[v1_max]);
            let mut best_v1 = v1_max;
            for v1 in (v1_min..v1_max).rev() {
                if cmp_add_key(&d0[d - v1], &d1[v1], &best_key) == Ordering::Greater {
                    best_key = add_key(&d0[d - v1], &d1[v1]);
                    best_v1 = v1;
                }
            }
            let packed = set_combat_stat(
                set_combat_stat(mins_packed, s0, min0 + (d - best_v1) as u8),
                s1,
                min1 + best_v1 as u8,
            );
            let better = match global {
                None => true,
                Some((gk, _, gc)) => best_key > gk || (best_key == gk && packed < gc),
            };
            if better {
                global = Some((best_key, d, packed));
            }
        }
        return Ok(global.map(|(_, d, packed)| (d, unpack_combat(packed))));
    }

    let compact = if let Some(allowed) = allowed {
        run_copy_dp_masked_internal(
            &deltas,
            mins,
            mins_packed,
            &active_list[..active_count],
            budget,
            primary_only,
            false,
            allowed,
            false,
            Some((p_min, p_max)),
            should_continue,
        )?
    } else {
        run_copy_dp_dense_internal(
            &deltas,
            mins,
            mins_packed,
            &active_list[..active_count],
            budget,
            primary_only,
            false,
            false,
            Some((p_min, p_max)),
            should_continue,
        )?
    };
    Ok(compact.best)
}

#[allow(clippy::too_many_arguments)]
fn run_copy_dp_one<I: DpInt, const M: usize>(
    deltas: &[Vec<[I; M]>; COMBAT_STAT_COUNT],
    mins: Combat,
    mins_packed: u64,
    s0: usize,
    budget: usize,
    track_additions: bool,
    need_ranks: bool,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<CompactDpResult, SearchError> {
    let slots = budget + 1;
    let cap0 = deltas[s0].len() - 1;
    let max_spend = budget.min(cap0);
    validate_stat_add_range(mins[s0], max_spend)?;
    check_continue(should_continue)?;

    let mut ticker = PollTicker::default();
    let mut combat = vec![None; slots];
    let min0 = mins[s0];
    for (d, slot) in combat.iter_mut().enumerate().take(max_spend + 1) {
        ticker.tick(should_continue)?;
        *slot = Some(unpack_combat(set_combat_stat(
            mins_packed,
            s0,
            min0 + d as u8,
        )));
    }
    let mut additions = empty_dp_additions();
    if track_additions {
        additions[s0] = singleton_additions(max_spend, slots);
    }
    let ranks = if need_ranks {
        rank_copy_keys_dense(&deltas[s0][..=max_spend], slots)
    } else {
        Vec::new()
    };
    Ok(CompactDpResult {
        combat,
        additions,
        ranks,
    })
}

#[allow(clippy::too_many_arguments)]
fn run_copy_dp_two<I: DpInt, const M: usize>(
    deltas: &[Vec<[I; M]>; COMBAT_STAT_COUNT],
    mins: Combat,
    mins_packed: u64,
    s0: usize,
    s1: usize,
    budget: usize,
    primary_only: bool,
    track_additions: bool,
    need_ranks: bool,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<CompactDpResult, SearchError> {
    let slots = budget + 1;
    let cap0 = deltas[s0].len() - 1;
    let cap1 = deltas[s1].len() - 1;
    let max0 = budget.min(cap0);
    let max1 = budget.min(cap1);
    validate_stat_add_range(mins[s0], max0)?;
    validate_stat_add_range(mins[s1], max1)?;
    check_continue(should_continue)?;

    let max_reachable = budget.min(cap0 + cap1);
    let use_mask = track_additions && max1 < 128;
    let mut masks = if use_mask {
        vec![0_u128; slots]
    } else {
        Vec::new()
    };
    let mut sparse = if track_additions && !use_mask {
        vec![Vec::new(); slots]
    } else {
        Vec::new()
    };
    let mut combat = vec![None; slots];
    let mut final_keys = if need_ranks && M > 0 {
        vec![[I::zero(); M]; max_reachable + 1]
    } else {
        Vec::new()
    };

    let mut ticker = PollTicker::default();
    let d0 = &deltas[s0];
    let d1 = &deltas[s1];
    let min0 = mins[s0];
    let min1 = mins[s1];
    let mut tie_vec = Vec::new();

    for d in 0..=max_reachable {
        ticker.tick(should_continue)?;
        let v1_max = d.min(cap1);
        let v1_min = d.saturating_sub(cap0);
        let mut best_key = add_key(&d0[d - v1_max], &d1[v1_max]);
        let mut best_v1 = v1_max;
        let mut best_mask = if use_mask { 1_u128 << v1_max } else { 0 };
        if track_additions && !use_mask {
            tie_vec.clear();
            tie_vec.push(v1_max as u8);
        }
        // Iterate v1 descending so v0 = d - v1 is strictly ascending (strictly ascending combat order).
        for v1 in (v1_min..v1_max).rev() {
            let ord = cmp_add_key(&d0[d - v1], &d1[v1], &best_key);
            if ord == Ordering::Greater {
                best_key = add_key(&d0[d - v1], &d1[v1]);
                best_v1 = v1;
                if use_mask {
                    best_mask = 1_u128 << v1;
                } else if track_additions {
                    tie_vec.clear();
                    tie_vec.push(v1 as u8);
                }
            } else if primary_only && track_additions && ord == Ordering::Equal {
                if use_mask {
                    best_mask |= 1_u128 << v1;
                } else {
                    tie_vec.push(v1 as u8);
                }
            }
        }
        combat[d] = Some(unpack_combat(set_combat_stat(
            set_combat_stat(mins_packed, s0, min0 + (d - best_v1) as u8),
            s1,
            min1 + best_v1 as u8,
        )));
        if use_mask {
            masks[d] = best_mask;
        } else if track_additions {
            tie_vec.reverse();
            sparse[d] = std::mem::take(&mut tie_vec);
        }
        if need_ranks && M > 0 {
            final_keys[d] = best_key;
        }
    }

    let mut additions = empty_dp_additions();
    if track_additions {
        additions[s0] = singleton_additions(max0, slots);
        additions[s1] = if use_mask {
            StatAdditions::Mask(masks)
        } else {
            StatAdditions::Sparse(sparse)
        };
    }
    let ranks = if !need_ranks {
        Vec::new()
    } else if M == 0 {
        let mut r = vec![None; slots];
        r[..=max_reachable].fill(Some(0));
        r
    } else {
        rank_copy_keys_dense(&final_keys, slots)
    };
    Ok(CompactDpResult {
        combat,
        additions,
        ranks,
    })
}

struct CopyDpInternal {
    combat: Vec<Option<Combat>>,
    additions: DpAdditions,
    ranks: Vec<Option<usize>>,
    best: Option<(usize, Combat)>,
}

#[allow(clippy::too_many_arguments)]
fn run_copy_dp_dense<I: DpInt, const M: usize>(
    deltas: &[Vec<[I; M]>; COMBAT_STAT_COUNT],
    mins: Combat,
    mins_packed: u64,
    active_stats: &[usize],
    budget: usize,
    primary_only: bool,
    track_additions: bool,
    need_ranks: bool,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<CompactDpResult, SearchError> {
    let internal = run_copy_dp_dense_internal(
        deltas,
        mins,
        mins_packed,
        active_stats,
        budget,
        primary_only,
        track_additions,
        need_ranks,
        None,
        should_continue,
    )?;
    Ok(CompactDpResult {
        combat: internal.combat,
        additions: internal.additions,
        ranks: internal.ranks,
    })
}

#[allow(clippy::too_many_arguments)]
fn run_copy_dp_dense_internal<I: DpInt, const M: usize>(
    deltas: &[Vec<[I; M]>; COMBAT_STAT_COUNT],
    mins: Combat,
    mins_packed: u64,
    active_stats: &[usize],
    budget: usize,
    primary_only: bool,
    track_additions: bool,
    need_ranks: bool,
    best_range: Option<(usize, usize)>,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<CopyDpInternal, SearchError> {
    let slots = budget + 1;
    let mut keys = vec![[I::zero(); M]; slots];
    let mut next_keys = vec![[I::zero(); M]; slots];
    let mut combats = vec![0_u64; slots];
    let mut next_combats = vec![0_u64; slots];
    combats[0] = mins_packed;

    let mut additions = empty_dp_additions();
    let mut max_reachable = 0usize;
    let mut ticker = PollTicker::default();
    let mut tie_vec = Vec::new();
    let last_layer_idx = active_stats.len() - 1;

    for (layer_idx, &stat) in active_stats.iter().enumerate() {
        check_continue(should_continue)?;
        let stat_deltas = &deltas[stat];
        let cap = stat_deltas.len() - 1;
        let max_stat_add = budget.min(cap);
        let min_val = mins[stat];
        validate_stat_add_range(min_val, max_stat_add)?;
        let next_max = budget.min(max_reachable + cap);

        let is_final = layer_idx == last_layer_idx;
        let (d_start, d_end) = if is_final {
            if let Some((p_min, p_max)) = best_range {
                let end = next_max.min(p_max);
                if p_min > end {
                    return Ok(CopyDpInternal {
                        combat: Vec::new(),
                        additions: empty_dp_additions(),
                        ranks: Vec::new(),
                        best: None,
                    });
                }
                (p_min, end)
            } else {
                (0, next_max)
            }
        } else {
            (0, next_max)
        };

        let use_mask = track_additions && max_stat_add < 128;
        let mut masks = if use_mask {
            vec![0_u128; slots]
        } else {
            Vec::new()
        };
        let mut sparse = if track_additions && !use_mask {
            vec![Vec::new(); slots]
        } else {
            Vec::new()
        };

        for destination in d_start..=d_end {
            ticker.tick(should_continue)?;
            let min_add = destination.saturating_sub(max_reachable);
            let max_add = destination.min(cap);

            let mut best_key = add_key(&keys[destination - min_add], &stat_deltas[min_add]);
            let mut best_combat = set_combat_stat(
                combats[destination - min_add],
                stat,
                min_val + min_add as u8,
            );
            let mut best_mask = if use_mask { 1_u128 << min_add } else { 0 };
            if track_additions && !use_mask {
                tie_vec.clear();
                tie_vec.push(min_add as u8);
            }

            for add in (min_add + 1)..=max_add {
                let ord = cmp_add_key(&keys[destination - add], &stat_deltas[add], &best_key);
                if ord == Ordering::Greater {
                    best_key = add_key(&keys[destination - add], &stat_deltas[add]);
                    best_combat =
                        set_combat_stat(combats[destination - add], stat, min_val + add as u8);
                    if use_mask {
                        best_mask = 1_u128 << add;
                    } else if track_additions {
                        tie_vec.clear();
                        tie_vec.push(add as u8);
                    }
                } else if ord == Ordering::Equal {
                    let cand_combat =
                        set_combat_stat(combats[destination - add], stat, min_val + add as u8);
                    if cand_combat < best_combat {
                        best_combat = cand_combat;
                    }
                    if primary_only && track_additions {
                        if use_mask {
                            best_mask |= 1_u128 << add;
                        } else {
                            tie_vec.push(add as u8);
                        }
                    }
                }
            }

            next_keys[destination] = best_key;
            next_combats[destination] = best_combat;
            if use_mask {
                masks[destination] = best_mask;
            } else if track_additions {
                sparse[destination] = std::mem::take(&mut tie_vec);
            }
        }

        if track_additions {
            additions[stat] = if use_mask {
                StatAdditions::Mask(masks)
            } else {
                StatAdditions::Sparse(sparse)
            };
        }
        std::mem::swap(&mut keys, &mut next_keys);
        std::mem::swap(&mut combats, &mut next_combats);
        max_reachable = next_max;
    }

    if let Some((p_min, p_max)) = best_range {
        let d_end = max_reachable.min(p_max);
        let mut best: Option<([I; M], usize, u64)> = None;
        for d in p_min..=d_end {
            let k = keys[d];
            let c = combats[d];
            let better = match best {
                None => true,
                Some((bk, _, bc)) => k > bk || (k == bk && c < bc),
            };
            if better {
                best = Some((k, d, c));
            }
        }
        return Ok(CopyDpInternal {
            combat: Vec::new(),
            additions: empty_dp_additions(),
            ranks: Vec::new(),
            best: best.map(|(_, d, c)| (d, unpack_combat(c))),
        });
    }

    let mut combat = vec![None; slots];
    for (d, slot) in combat.iter_mut().enumerate().take(max_reachable + 1) {
        *slot = Some(unpack_combat(combats[d]));
    }
    let ranks = if !need_ranks {
        Vec::new()
    } else if M == 0 {
        let mut r = vec![None; slots];
        r[..=max_reachable].fill(Some(0));
        r
    } else {
        rank_copy_keys_dense(&keys[..=max_reachable], slots)
    };
    Ok(CopyDpInternal {
        combat,
        additions,
        ranks,
        best: None,
    })
}

#[allow(clippy::too_many_arguments)]
fn run_copy_dp_masked<I: DpInt, const M: usize>(
    deltas: &[Vec<[I; M]>; COMBAT_STAT_COUNT],
    mins: Combat,
    mins_packed: u64,
    active_stats: &[usize],
    budget: usize,
    primary_only: bool,
    track_additions: bool,
    allowed: &DpAdditions,
    need_ranks: bool,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<CompactDpResult, SearchError> {
    let internal = run_copy_dp_masked_internal(
        deltas,
        mins,
        mins_packed,
        active_stats,
        budget,
        primary_only,
        track_additions,
        allowed,
        need_ranks,
        None,
        should_continue,
    )?;
    Ok(CompactDpResult {
        combat: internal.combat,
        additions: internal.additions,
        ranks: internal.ranks,
    })
}

#[allow(clippy::too_many_arguments)]
fn run_copy_dp_masked_internal<I: DpInt, const M: usize>(
    deltas: &[Vec<[I; M]>; COMBAT_STAT_COUNT],
    mins: Combat,
    mins_packed: u64,
    active_stats: &[usize],
    budget: usize,
    primary_only: bool,
    track_additions: bool,
    allowed: &DpAdditions,
    need_ranks: bool,
    best_range: Option<(usize, usize)>,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<CopyDpInternal, SearchError> {
    let slots = budget + 1;
    let mut keys = vec![[I::zero(); M]; slots];
    let mut next_keys = vec![[I::zero(); M]; slots];
    let mut combats = vec![UNREACHABLE; slots];
    let mut next_combats = vec![UNREACHABLE; slots];
    combats[0] = mins_packed;

    let mut additions = empty_dp_additions();
    let mut max_reachable = 0usize;
    let mut ticker = PollTicker::default();
    let mut tie_vec = Vec::new();

    for &stat in active_stats {
        check_continue(should_continue)?;
        let stat_deltas = &deltas[stat];
        let cap = stat_deltas.len() - 1;
        let max_stat_add = budget.min(cap);
        let min_val = mins[stat];
        let next_max = budget.min(max_reachable + cap);
        next_combats[..=max_reachable].fill(UNREACHABLE);

        let use_mask = track_additions && max_stat_add < 128;
        let mut masks = if use_mask {
            vec![0_u128; slots]
        } else {
            Vec::new()
        };
        let mut sparse = if track_additions && !use_mask {
            vec![Vec::new(); slots]
        } else {
            Vec::new()
        };

        let allowed_stat = &allowed[stat];
        match allowed_stat {
            StatAdditions::Empty => {
                // No allowed additions for this stat; everything becomes unreachable.
                next_combats[..=next_max].fill(UNREACHABLE);
            }
            StatAdditions::Mask(allowed_masks) => {
                for destination in 0..=next_max {
                    ticker.tick(should_continue)?;
                    let Some(&raw_mask) = allowed_masks.get(destination) else {
                        next_combats[destination] = UNREACHABLE;
                        continue;
                    };
                    let mut mask = raw_mask;
                    let mut best_key = [I::zero(); M];
                    let mut best_combat = UNREACHABLE;
                    let mut best_mask = 0_u128;
                    if track_additions && !use_mask {
                        tie_vec.clear();
                    }
                    while mask != 0 {
                        let add = mask.trailing_zeros() as usize;
                        mask &= mask - 1;
                        if add > destination || add >= stat_deltas.len() {
                            continue;
                        }
                        let add_u8 = u8::try_from(add)
                            .map_err(|_| "exact DP addition exceeds u8".to_string())?;
                        let value = min_val
                            .checked_add(add_u8)
                            .ok_or_else(|| "exact DP combat stat exceeds u8".to_string())?;
                        let prev_combat = combats[destination - add];
                        if prev_combat == UNREACHABLE {
                            continue;
                        }
                        if best_combat == UNREACHABLE {
                            best_key = add_key(&keys[destination - add], &stat_deltas[add]);
                            best_combat = set_combat_stat(prev_combat, stat, value);
                            if use_mask {
                                best_mask = 1_u128 << add;
                            } else if track_additions {
                                tie_vec.clear();
                                tie_vec.push(add_u8);
                            }
                        } else {
                            let ord =
                                cmp_add_key(&keys[destination - add], &stat_deltas[add], &best_key);
                            if ord == Ordering::Greater {
                                best_key = add_key(&keys[destination - add], &stat_deltas[add]);
                                best_combat = set_combat_stat(prev_combat, stat, value);
                                if use_mask {
                                    best_mask = 1_u128 << add;
                                } else if track_additions {
                                    tie_vec.clear();
                                    tie_vec.push(add_u8);
                                }
                            } else if ord == Ordering::Equal {
                                let cand_combat = set_combat_stat(prev_combat, stat, value);
                                if cand_combat < best_combat {
                                    best_combat = cand_combat;
                                }
                                if primary_only && track_additions {
                                    if use_mask {
                                        best_mask |= 1_u128 << add;
                                    } else {
                                        tie_vec.push(add_u8);
                                    }
                                }
                            }
                        }
                    }
                    next_combats[destination] = best_combat;
                    if best_combat != UNREACHABLE {
                        next_keys[destination] = best_key;
                        if use_mask {
                            masks[destination] = best_mask;
                        } else if track_additions {
                            sparse[destination] = std::mem::take(&mut tie_vec);
                        }
                    }
                }
            }
            StatAdditions::Sparse(allowed_sparse) => {
                for destination in 0..=next_max {
                    ticker.tick(should_continue)?;
                    let Some(adds) = allowed_sparse.get(destination) else {
                        next_combats[destination] = UNREACHABLE;
                        continue;
                    };
                    let mut best_key = [I::zero(); M];
                    let mut best_combat = UNREACHABLE;
                    let mut best_mask = 0_u128;
                    if track_additions && !use_mask {
                        tie_vec.clear();
                    }
                    for &add_u8 in adds {
                        let add = usize::from(add_u8);
                        if add > destination || add >= stat_deltas.len() {
                            continue;
                        }
                        let value = min_val
                            .checked_add(add_u8)
                            .ok_or_else(|| "exact DP combat stat exceeds u8".to_string())?;
                        let prev_combat = combats[destination - add];
                        if prev_combat == UNREACHABLE {
                            continue;
                        }
                        if best_combat == UNREACHABLE {
                            best_key = add_key(&keys[destination - add], &stat_deltas[add]);
                            best_combat = set_combat_stat(prev_combat, stat, value);
                            if use_mask {
                                best_mask = 1_u128 << add;
                            } else if track_additions {
                                tie_vec.clear();
                                tie_vec.push(add_u8);
                            }
                        } else {
                            let ord =
                                cmp_add_key(&keys[destination - add], &stat_deltas[add], &best_key);
                            if ord == Ordering::Greater {
                                best_key = add_key(&keys[destination - add], &stat_deltas[add]);
                                best_combat = set_combat_stat(prev_combat, stat, value);
                                if use_mask {
                                    best_mask = 1_u128 << add;
                                } else if track_additions {
                                    tie_vec.clear();
                                    tie_vec.push(add_u8);
                                }
                            } else if ord == Ordering::Equal {
                                let cand_combat = set_combat_stat(prev_combat, stat, value);
                                if cand_combat < best_combat {
                                    best_combat = cand_combat;
                                }
                                if primary_only && track_additions {
                                    if use_mask {
                                        best_mask |= 1_u128 << add;
                                    } else {
                                        tie_vec.push(add_u8);
                                    }
                                }
                            }
                        }
                    }
                    next_combats[destination] = best_combat;
                    if best_combat != UNREACHABLE {
                        next_keys[destination] = best_key;
                        if use_mask {
                            masks[destination] = best_mask;
                        } else if track_additions {
                            sparse[destination] = std::mem::take(&mut tie_vec);
                        }
                    }
                }
            }
        }

        if track_additions {
            additions[stat] = if use_mask {
                StatAdditions::Mask(masks)
            } else {
                StatAdditions::Sparse(sparse)
            };
        }
        std::mem::swap(&mut keys, &mut next_keys);
        std::mem::swap(&mut combats, &mut next_combats);
        max_reachable = next_max;
    }

    if let Some((p_min, p_max)) = best_range {
        let d_end = max_reachable.min(p_max);
        let mut best: Option<([I; M], usize, u64)> = None;
        for d in p_min..=d_end {
            let c = combats[d];
            if c == UNREACHABLE {
                continue;
            }
            let k = keys[d];
            let better = match best {
                None => true,
                Some((bk, _, bc)) => k > bk || (k == bk && c < bc),
            };
            if better {
                best = Some((k, d, c));
            }
        }
        return Ok(CopyDpInternal {
            combat: Vec::new(),
            additions: empty_dp_additions(),
            ranks: Vec::new(),
            best: best.map(|(_, d, c)| (d, unpack_combat(c))),
        });
    }

    let mut combat = vec![None; slots];
    for (d, slot) in combat.iter_mut().enumerate().take(max_reachable + 1) {
        if combats[d] != UNREACHABLE {
            *slot = Some(unpack_combat(combats[d]));
        }
    }
    let ranks = if !need_ranks {
        Vec::new()
    } else if M == 0 {
        combat.iter().map(|c| c.map(|_| 0)).collect()
    } else {
        rank_copy_keys_sparse(&keys, &combats, max_reachable + 1, slots)
    };
    Ok(CopyDpInternal {
        combat,
        additions,
        ranks,
        best: None,
    })
}

fn rank_copy_keys_dense<I: DpInt, const M: usize>(
    keys: &[[I; M]],
    slots: usize,
) -> Vec<Option<usize>> {
    let count = keys.len();
    let mut ranks = vec![None; slots];
    if count == 0 {
        return ranks;
    }
    if M == 0 {
        ranks[..count].fill(Some(0));
        return ranks;
    }
    let mut indices: Vec<usize> = (0..count).collect();
    indices.sort_unstable_by(|&a, &b| keys[a].cmp(&keys[b]));
    let mut rank = 0usize;
    ranks[indices[0]] = Some(0);
    for pos in 1..indices.len() {
        let cur = indices[pos];
        let prev = indices[pos - 1];
        if keys[cur] != keys[prev] {
            rank += 1;
        }
        ranks[cur] = Some(rank);
    }
    ranks
}

fn rank_copy_keys_sparse<I: DpInt, const M: usize>(
    keys: &[[I; M]],
    combats: &[u64],
    limit: usize,
    slots: usize,
) -> Vec<Option<usize>> {
    let mut indices: Vec<usize> = (0..limit).filter(|&d| combats[d] != UNREACHABLE).collect();
    let mut ranks = vec![None; slots];
    if indices.is_empty() {
        return ranks;
    }
    indices.sort_unstable_by(|&a, &b| keys[a].cmp(&keys[b]));
    let mut rank = 0usize;
    ranks[indices[0]] = Some(0);
    for pos in 1..indices.len() {
        let cur = indices[pos];
        let prev = indices[pos - 1];
        if keys[cur] != keys[prev] {
            rank += 1;
        }
        ranks[cur] = Some(rank);
    }
    ranks
}

#[allow(clippy::too_many_arguments)]
fn run_big_dp_compact(
    deltas: [Vec<Vec<BigInt>>; COMBAT_STAT_COUNT],
    mins: Combat,
    active: [bool; COMBAT_STAT_COUNT],
    budget: usize,
    primary_only: bool,
    track_additions: bool,
    allowed: Option<&DpAdditions>,
    need_ranks: bool,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<CompactDpResult, SearchError> {
    let (keys, combats, max_reachable, additions) = run_big_dp_core(
        &deltas,
        mins,
        active,
        budget,
        primary_only,
        track_additions,
        allowed,
        should_continue,
    )?;
    let slots = budget + 1;
    let mut combat = vec![None; slots];
    for (d, slot) in combat.iter_mut().enumerate().take(max_reachable + 1) {
        if combats[d] != UNREACHABLE {
            *slot = Some(unpack_combat(combats[d]));
        }
    }
    let ranks = if !need_ranks {
        Vec::new()
    } else {
        rank_big_keys(&keys, &combats, max_reachable + 1, slots)
    };
    Ok(CompactDpResult {
        combat,
        additions,
        ranks,
    })
}

#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
fn run_big_dp_best(
    deltas: [Vec<Vec<BigInt>>; COMBAT_STAT_COUNT],
    mins: Combat,
    active: [bool; COMBAT_STAT_COUNT],
    budget: usize,
    p_min: usize,
    p_max: usize,
    primary_only: bool,
    allowed: Option<&DpAdditions>,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<Option<(usize, Combat)>, SearchError> {
    let (keys, combats, max_reachable, _additions) = run_big_dp_core(
        &deltas,
        mins,
        active,
        budget,
        primary_only,
        false,
        allowed,
        should_continue,
    )?;
    let d_end = max_reachable.min(p_max);
    let mut best: Option<(&[BigInt], usize, u64)> = None;
    for d in p_min..=d_end {
        let c = combats[d];
        if c == UNREACHABLE {
            continue;
        }
        let k = keys[d].as_slice();
        let better = match best {
            None => true,
            Some((bk, _, bc)) => k > bk || (k == bk && c < bc),
        };
        if better {
            best = Some((k, d, c));
        }
    }
    Ok(best.map(|(_, d, c)| (d, unpack_combat(c))))
}

#[allow(clippy::too_many_arguments)]
fn run_big_dp_core(
    deltas: &[Vec<Vec<BigInt>>; COMBAT_STAT_COUNT],
    mins: Combat,
    active: [bool; COMBAT_STAT_COUNT],
    budget: usize,
    primary_only: bool,
    track_additions: bool,
    allowed: Option<&DpAdditions>,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<BigCoreResult, SearchError> {
    let slots = budget + 1;
    let (active_list, active_count) = active_stats_list(active);
    let k_count = active_list
        .first()
        .filter(|_| active_count > 0)
        .and_then(|&s| deltas[s].first())
        .map_or(0, Vec::len);

    let mut keys: Vec<Vec<BigInt>> = vec![vec![BigInt::zero(); k_count]; slots];
    let mut next_keys: Vec<Vec<BigInt>> = vec![vec![BigInt::zero(); k_count]; slots];
    let mut combats = vec![UNREACHABLE; slots];
    let mut next_combats = vec![UNREACHABLE; slots];
    combats[0] = pack_combat(mins);

    let mut additions = empty_dp_additions();
    let mut max_reachable = 0usize;
    let mut ticker = PollTicker::default();
    let mut tie_vec = Vec::new();
    let mut cand_buf = vec![BigInt::zero(); k_count];

    for &stat in &active_list[..active_count] {
        check_continue(should_continue)?;
        let stat_deltas = &deltas[stat];
        let cap = stat_deltas.len() - 1;
        let max_stat_add = budget.min(cap);
        let min_val = mins[stat];
        let next_max = budget.min(max_reachable + cap);
        next_combats[..=max_reachable].fill(UNREACHABLE);

        let use_mask = track_additions && max_stat_add < 128;
        let mut masks = if use_mask {
            vec![0_u128; slots]
        } else {
            Vec::new()
        };
        let mut sparse = if track_additions && !use_mask {
            vec![Vec::new(); slots]
        } else {
            Vec::new()
        };

        for destination in 0..=next_max {
            ticker.tick(should_continue)?;
            let mut best_combat = UNREACHABLE;
            let mut best_mask = 0_u128;
            if track_additions && !use_mask {
                tie_vec.clear();
            }

            let mut consider_big = |add: usize, add_u8: u8| -> Result<(), SearchError> {
                if add > destination || add >= stat_deltas.len() {
                    return Ok(());
                }
                let value = min_val
                    .checked_add(add_u8)
                    .ok_or_else(|| "exact DP combat stat exceeds u8".to_string())?;
                let prev_combat = combats[destination - add];
                if prev_combat == UNREACHABLE {
                    return Ok(());
                }
                let prev_key = &keys[destination - add];
                let delta = &stat_deltas[add];
                let mut ord = if best_combat == UNREACHABLE {
                    Ordering::Greater
                } else {
                    Ordering::Equal
                };
                for c in 0..k_count {
                    cand_buf[c] = &prev_key[c] + &delta[c];
                    if ord == Ordering::Equal {
                        ord = cand_buf[c].cmp(&next_keys[destination][c]);
                        if ord == Ordering::Less {
                            return Ok(());
                        }
                    }
                }
                if ord == Ordering::Greater {
                    std::mem::swap(&mut next_keys[destination], &mut cand_buf);
                    best_combat = set_combat_stat(prev_combat, stat, value);
                    if use_mask {
                        best_mask = 1_u128 << add;
                    } else if track_additions {
                        tie_vec.clear();
                        tie_vec.push(add_u8);
                    }
                } else if ord == Ordering::Equal {
                    let cand_combat = set_combat_stat(prev_combat, stat, value);
                    if cand_combat < best_combat {
                        best_combat = cand_combat;
                    }
                    if primary_only && track_additions {
                        if use_mask {
                            best_mask |= 1_u128 << add;
                        } else {
                            tie_vec.push(add_u8);
                        }
                    }
                }
                Ok(())
            };

            match allowed.map(|a| &a[stat]) {
                None => {
                    let min_add = destination.saturating_sub(max_reachable);
                    let max_add = destination.min(cap);
                    for add in min_add..=max_add {
                        let add_u8 = u8::try_from(add)
                            .map_err(|_| "exact DP addition exceeds u8".to_string())?;
                        consider_big(add, add_u8)?;
                    }
                }
                Some(StatAdditions::Empty) => {}
                Some(StatAdditions::Mask(allowed_masks)) => {
                    if let Some(&raw_mask) = allowed_masks.get(destination) {
                        let mut mask = raw_mask;
                        while mask != 0 {
                            let add = mask.trailing_zeros() as usize;
                            mask &= mask - 1;
                            let add_u8 = u8::try_from(add)
                                .map_err(|_| "exact DP addition exceeds u8".to_string())?;
                            consider_big(add, add_u8)?;
                        }
                    }
                }
                Some(StatAdditions::Sparse(allowed_sparse)) => {
                    if let Some(adds) = allowed_sparse.get(destination) {
                        for &add_u8 in adds {
                            consider_big(usize::from(add_u8), add_u8)?;
                        }
                    }
                }
            }

            next_combats[destination] = best_combat;
            if best_combat != UNREACHABLE {
                if use_mask {
                    masks[destination] = best_mask;
                } else if track_additions {
                    sparse[destination] = std::mem::take(&mut tie_vec);
                }
            }
        }

        if track_additions {
            additions[stat] = if use_mask {
                StatAdditions::Mask(masks)
            } else {
                StatAdditions::Sparse(sparse)
            };
        }
        std::mem::swap(&mut keys, &mut next_keys);
        std::mem::swap(&mut combats, &mut next_combats);
        max_reachable = next_max;
    }

    Ok((keys, combats, max_reachable, additions))
}

fn rank_big_keys(
    keys: &[Vec<BigInt>],
    combats: &[u64],
    limit: usize,
    slots: usize,
) -> Vec<Option<usize>> {
    let mut indices: Vec<usize> = (0..limit).filter(|&d| combats[d] != UNREACHABLE).collect();
    let mut ranks = vec![None; slots];
    if indices.is_empty() {
        return ranks;
    }
    indices.sort_unstable_by(|&a, &b| keys[a].cmp(&keys[b]));
    let mut rank = 0usize;
    ranks[indices[0]] = Some(0);
    for pos in 1..indices.len() {
        let cur = indices[pos];
        let prev = indices[pos - 1];
        if keys[cur] != keys[prev] {
            rank += 1;
        }
        ranks[cur] = Some(rank);
    }
    ranks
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

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    fn euclid_gcd_u8(mut a: u8, mut b: u8) -> u8 {
        while b != 0 {
            let r = a % b;
            a = b;
            b = r;
        }
        a
    }

    #[kani::proof]
    fn proof_is_power_of_two() {
        let v: i128 = kani::any();
        let actual = is_power_of_two(v);
        let expected = v > 0 && (v as u128).is_power_of_two();
        assert_eq!(actual, expected);
        if actual {
            assert_eq!(v, 1_i128 << v.trailing_zeros());
        }
    }

    #[kani::proof]
    #[kani::unwind(11)]
    fn proof_binary_gcd_u128_bounded() {
        // For a, b <= 63: max Stein iterations = 5, max Euclid iterations = 9.
        let a: u8 = kani::any();
        let b: u8 = kani::any();
        kani::assume(a <= 63 && b <= 63);
        let g = binary_gcd_u128(u128::from(a), u128::from(b));
        let expected = euclid_gcd_u8(a, b);
        assert_eq!(g, u128::from(expected));
        if a > 0 || b > 0 {
            let g8 = g as u8;
            assert!(g8 > 0);
            assert_eq!(a % g8, 0);
            assert_eq!(b % g8, 0);
        }

        // Concrete > u64::MAX checks exercising the u128 loop and u128 -> u64 handoff.
        assert_eq!(binary_gcd_u128((1_u128 << 70) + 3, (1_u128 << 70) + 1), 1);
        assert_eq!(binary_gcd_u128(3_u128 << 80, 5_u128 << 80), 1_u128 << 80);
        assert_eq!(binary_gcd_u128(6_u128 << 70, 9_u128 << 70), 3_u128 << 70);
    }

    #[kani::proof]
    #[kani::unwind(9)]
    fn proof_checked_lcm_i128_fast_and_bounds() {
        // For left, right <= 31: max Stein iterations = 4, max Euclid iterations = 7.
        let left_raw: i8 = kani::any();
        let right_raw: i8 = kani::any();
        kani::assume((-2..=31).contains(&left_raw));
        kani::assume((-2..=31).contains(&right_raw));
        let out = checked_lcm_i128(i128::from(left_raw), i128::from(right_raw));
        if left_raw <= 0 || right_raw <= 0 {
            assert_eq!(out, None);
        } else {
            let val = out.expect("small positive lcm fits");
            let lu = left_raw as u8;
            let ru = right_raw as u8;
            let g = euclid_gcd_u8(lu, ru);
            let expected = u16::from(lu / g) * u16::from(ru);
            assert_eq!(val, i128::from(expected));
            assert_eq!(expected % u16::from(lu), 0);
            assert_eq!(expected % u16::from(ru), 0);
        }
    }

    #[kani::proof]
    fn proof_checked_scale_ratio() {
        let numer_raw: i8 = kani::any();
        let denom_raw: u8 = kani::any();
        let target_raw: u8 = kani::any();
        kani::assume((-63..=63).contains(&numer_raw));
        kani::assume((1..=32).contains(&denom_raw));
        kani::assume((1..=64).contains(&target_raw));
        let ratio = Ratio::new_raw(i128::from(numer_raw), i128::from(denom_raw));
        let out = checked_scale_ratio(&ratio, i128::from(target_raw));
        if target_raw % denom_raw == 0 {
            let expected = i16::from(numer_raw) * i16::from(target_raw / denom_raw);
            assert_eq!(out, Some(i128::from(expected)));
        } else {
            assert_eq!(out, None);
        }
        assert_eq!(checked_scale_ratio(&Ratio::new_raw(i128::MAX, 1), 2), None);
        assert_eq!(checked_scale_ratio(&Ratio::new_raw(i128::MIN, 1), 1), None);

        let v: i128 = kani::any();
        let shift: u32 = kani::any();
        match checked_mul_pow2_i128(v, shift) {
            Some(res) => {
                assert_ne!(v, i128::MIN);
                assert_ne!(res, i128::MIN);
                if v == 0 || shift == 0 {
                    assert_eq!(res, v);
                } else {
                    assert!(shift < 127);
                    assert_eq!(res >> shift, v);
                    assert_eq!(res.unsigned_abs() >> shift, v.unsigned_abs());
                    assert_eq!(res.unsigned_abs() & ((1_u128 << shift) - 1), 0);
                }
            }
            None => {
                assert!(
                    v == i128::MIN
                        || (v != 0
                            && shift != 0
                            && (shift >= 127 || v.unsigned_abs() > (i128::MAX as u128) >> shift))
                );
            }
        }
    }

    #[kani::proof]
    fn proof_overflow_bound_kernel_i64() {
        let d0: i64 = kani::any();
        let d1: i64 = kani::any();
        let a0: i64 = kani::any();
        let a1: i64 = kani::any();
        kani::assume(d0 >= 0 && d1 >= 0);
        kani::assume(d0.checked_add(d1).is_some());
        kani::assume(a0 != i64::MIN && a1 != i64::MIN);
        kani::assume(a0.abs() <= d0 && a1.abs() <= d1);
        let sum = a0.checked_add(a1).expect("bounded i64 sum cannot overflow");
        assert!(sum != i64::MIN);
        assert!(sum.abs() <= i64::MAX);
    }

    #[kani::proof]
    fn proof_overflow_bound_kernel_i128() {
        let d0: i128 = kani::any();
        let d1: i128 = kani::any();
        let d2: i128 = kani::any();
        let a0: i128 = kani::any();
        let a1: i128 = kani::any();
        let a2: i128 = kani::any();
        kani::assume(d0 >= 0 && d1 >= 0 && d2 >= 0);
        kani::assume(d0.checked_add(d1).and_then(|s| s.checked_add(d2)).is_some());
        kani::assume(a0 != i128::MIN && a1 != i128::MIN && a2 != i128::MIN);
        kani::assume(a0.abs() <= d0 && a1.abs() <= d1 && a2.abs() <= d2);
        let s01 = a0
            .checked_add(a1)
            .expect("bounded i128 partial sum cannot overflow");
        let s012 = s01
            .checked_add(a2)
            .expect("bounded i128 total sum cannot overflow");
        assert!(s012 != i128::MIN);
        assert!(s012.abs() <= i128::MAX);
    }

    #[kani::proof]
    fn proof_pack_combat_order() {
        let a: Combat = kani::any();
        let b: Combat = kani::any();
        let stat: usize = kani::any();
        let val: u8 = kani::any();
        kani::assume(stat < COMBAT_STAT_COUNT);

        let pa = pack_combat(a);
        let pb = pack_combat(b);
        assert_eq!(unpack_combat(pa), a);
        assert_eq!(pa.cmp(&pb), a.cmp(&b));
        assert_ne!(pa, UNREACHABLE);

        let mut expected = a;
        expected[stat] = val;
        assert_eq!(unpack_combat(set_combat_stat(pa, stat, val)), expected);
    }

    #[kani::proof]
    fn proof_add_sink_mask_shift() {
        let a: u8 = kani::any();
        let b: u8 = kani::any();
        kani::assume(a < 128 && b < 128);
        let mut mask = 1_u128 << a;
        assert_eq!(mask.count_ones(), 1);
        assert_eq!(mask.trailing_zeros(), u32::from(a));
        mask |= 1_u128 << b;
        assert_eq!((mask >> a) & 1, 1);
        assert_eq!((mask >> b) & 1, 1);
    }

    #[kani::proof]
    #[kani::unwind(24)]
    fn proof_flat_small_deltas_index() {
        let stat_lens: [usize; COMBAT_STAT_COUNT] = [
            kani::any::<u8>() as usize,
            kani::any::<u8>() as usize,
            kani::any::<u8>() as usize,
            kani::any::<u8>() as usize,
            kani::any::<u8>() as usize,
        ];
        kani::assume(
            stat_lens[0] <= 2
                && stat_lens[1] <= 2
                && stat_lens[2] <= 2
                && stat_lens[3] <= 2
                && stat_lens[4] <= 2,
        );
        let k_count = kani::any::<u8>() as usize;
        kani::assume((1..=2).contains(&k_count));

        let k_idx = kani::any::<u8>() as usize;
        let stat = kani::any::<u8>() as usize;
        kani::assume(k_idx < k_count && stat < COMBAT_STAT_COUNT);
        let len = stat_lens[stat];
        kani::assume(len > 0);
        let add = kani::any::<u8>() as usize;
        kani::assume(add < len);
        let val: i128 = kani::any();

        let mut flat = FlatSmallDeltas::new(stat_lens, k_count);
        let stat_offset = flat.stat_offsets[stat];
        let flat_idx = k_idx * flat.total_values + stat_offset + add;
        assert!(flat_idx < flat.data.len());
        let got_lens = flat.stat_lens();
        assert_eq!(got_lens[0], stat_lens[0]);
        assert_eq!(got_lens[1], stat_lens[1]);
        assert_eq!(got_lens[2], stat_lens[2]);
        assert_eq!(got_lens[3], stat_lens[3]);
        assert_eq!(got_lens[4], stat_lens[4]);
        assert_eq!(flat.col(k_idx).len(), flat.total_values);
        assert_eq!(flat.stat_slice(k_idx, stat).len(), len);

        flat.col_mut(k_idx)[stat_offset + add] = val;
        assert_eq!(flat.stat_slice(k_idx, stat)[add], val);
        assert_eq!(flat.data[flat_idx], val);
    }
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

    #[allow(clippy::too_many_arguments)]
    fn run_dp<I, const N: usize>(
        _base: Key<I, N>,
        deltas: [Vec<Key<I, N>>; COMBAT_STAT_COUNT],
        mins: Combat,
        active: [bool; COMBAT_STAT_COUNT],
        budget: usize,
        primary_only: bool,
        track_additions: bool,
        allowed: Option<&Additions>,
        should_continue: &mut dyn FnMut() -> bool,
    ) -> Result<DpResult, SearchError>
    where
        I: Into<BigInt> + Clone + Ord + Add<Output = I>,
    {
        let slots = budget + 1;
        let dp_allowed = allowed.map(additions_to_dp);
        let big: [Vec<Vec<BigInt>>; COMBAT_STAT_COUNT] = std::array::from_fn(|stat| {
            if !active[stat] {
                return Vec::new();
            }
            deltas[stat]
                .iter()
                .take(slots)
                .map(|row| {
                    let used = if primary_only { N.min(2) } else { N };
                    row[..used].iter().cloned().map(Into::into).collect()
                })
                .collect()
        });
        let compact = run_big_dp_compact(
            big,
            mins,
            active,
            budget,
            primary_only,
            track_additions,
            dp_allowed.as_ref(),
            true,
            should_continue,
        )?;
        Ok(compact_to_dp_result(
            compact,
            active,
            track_additions,
            slots,
        ))
    }

    /// Independent BigInt oracle that bypasses all compact/i64/i128/fast-path optimizations.
    #[allow(clippy::too_many_arguments)]
    fn oracle_solve_exact<const N: usize>(
        base: &[ExactRational; N],
        deltas: &[Vec<[ExactRational; N]>; COMBAT_STAT_COUNT],
        mins: Combat,
        active: [bool; COMBAT_STAT_COUNT],
        budget: usize,
        primary_only: bool,
        allowed: Option<&DpAdditions>,
    ) -> DpResult {
        let slots = budget + 1;
        let big_base: [BigRational; N] = std::array::from_fn(|c| base[c].to_big());
        let big_deltas: [Vec<[BigRational; N]>; COMBAT_STAT_COUNT] = std::array::from_fn(|s| {
            deltas[s]
                .iter()
                .map(|row| std::array::from_fn(|c| row[c].to_big()))
                .collect()
        });
        let used = if primary_only { N.min(2) } else { N };
        let mut states: Vec<Option<([BigRational; N], Combat)>> = vec![None; slots];
        states[0] = Some((big_base, mins));
        let mut additions: Additions = std::array::from_fn(|_| Vec::new());

        for stat in 0..COMBAT_STAT_COUNT {
            if !active[stat] {
                continue;
            }
            let mut next: Vec<Option<([BigRational; N], Combat)>> = vec![None; slots];
            let mut stat_adds = if primary_only {
                vec![Vec::new(); slots]
            } else {
                Vec::new()
            };
            let cap = big_deltas[stat].len() - 1;
            for dest in 0..slots {
                let candidate_adds: Vec<u8> = match allowed.map(|a| &a[stat]) {
                    None => (0..=dest.min(cap)).map(|a| a as u8).collect(),
                    Some(StatAdditions::Empty) => Vec::new(),
                    Some(StatAdditions::Mask(masks)) => {
                        let mut m = masks.get(dest).copied().unwrap_or(0);
                        let mut v = Vec::new();
                        while m != 0 {
                            let a = m.trailing_zeros() as u8;
                            m &= m - 1;
                            v.push(a);
                        }
                        v
                    }
                    Some(StatAdditions::Sparse(vecs)) => {
                        vecs.get(dest).cloned().unwrap_or_default()
                    }
                };
                for add_u8 in candidate_adds {
                    let add = usize::from(add_u8);
                    if add > dest || add >= big_deltas[stat].len() {
                        continue;
                    }
                    let Some((prev_key, prev_combat)) = states[dest - add].as_ref() else {
                        continue;
                    };
                    let mut cand_key = prev_key.clone();
                    for c in 0..used {
                        cand_key[c] += &big_deltas[stat][add][c];
                    }
                    let mut cand_combat = *prev_combat;
                    cand_combat[stat] += add_u8;
                    match next[dest].as_ref() {
                        None => {
                            next[dest] = Some((cand_key, cand_combat));
                            if primary_only {
                                stat_adds[dest] = vec![add_u8];
                            }
                        }
                        Some((best_key, best_combat)) => {
                            let ord = cand_key[..used].cmp(&best_key[..used]);
                            if ord == Ordering::Greater {
                                next[dest] = Some((cand_key, cand_combat));
                                if primary_only {
                                    stat_adds[dest] = vec![add_u8];
                                }
                            } else if ord == Ordering::Equal {
                                if cand_combat < *best_combat {
                                    next[dest] = Some((cand_key, cand_combat));
                                }
                                if primary_only {
                                    stat_adds[dest].push(add_u8);
                                }
                            }
                        }
                    }
                }
            }
            if primary_only {
                additions[stat] = stat_adds;
            }
            states = next;
        }

        let mut indices: Vec<usize> = states
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.as_ref().map(|_| i))
            .collect();
        indices.sort_by(|&a, &b| {
            let ka = &states[a].as_ref().unwrap().0[..used];
            let kb = &states[b].as_ref().unwrap().0[..used];
            ka.cmp(kb)
        });
        let mut ranks = vec![None; slots];
        let mut rank = 0;
        for (pos, &idx) in indices.iter().enumerate() {
            if pos > 0 {
                let prev = indices[pos - 1];
                if states[idx].as_ref().unwrap().0[..used]
                    != states[prev].as_ref().unwrap().0[..used]
                {
                    rank += 1;
                }
            }
            ranks[idx] = Some(rank);
        }
        DpResult {
            combat: states.into_iter().map(|s| s.map(|(_, c)| c)).collect(),
            additions,
            ranks,
        }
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

    #[test]
    fn parity_across_all_active_masks_and_kept_dimensions() {
        let mins = [10, 15, 20, 25, 30];
        // Build scenarios exercising M = 0, 1, 2, 3, 4, 5 including duplicate components & negative deltas.
        for kept_pattern in 0..=5 {
            let base: [ExactRational; 5] = [
                exact_ratio(1, 3),
                exact_ratio(-5, 8),
                exact_ratio(7, 100),
                exact_integer(42),
                exact_ratio(1, 2),
            ];
            let deltas: [Vec<[ExactRational; 5]>; 5] = std::array::from_fn(|stat| {
                (0..3)
                    .map(|add| {
                        let mut row = [
                            exact_integer(0),
                            exact_integer(0),
                            exact_integer(0),
                            exact_integer(0),
                            exact_integer(0),
                        ];
                        if add == 0 {
                            return row;
                        }
                        match kept_pattern {
                            0 => {} // All zero -> M = 0
                            1 => {
                                // All equal -> collapses to M = 1
                                let v = exact_ratio(((stat + 1) * add) as i128, 8);
                                row = [v.clone(), v.clone(), v.clone(), v.clone(), v];
                            }
                            2 => {
                                // 2 distinct components (0, 2 dup 0; 1, 3, 4 dup 1)
                                let v0 = exact_ratio(((stat as i128) - 2) * (add as i128), 3);
                                let v1 = exact_ratio(((stat + 1) * add) as i128, 4);
                                row = [v0.clone(), v1.clone(), v0, v1.clone(), v1];
                            }
                            3 => {
                                row[0] = exact_ratio(((stat + 1) * add) as i128, 100);
                                row[1] = row[0].clone(); // dup
                                row[2] = exact_ratio(-((stat as i128) * (add as i128)), 3);
                                row[3] = exact_ratio(add as i128, 8);
                                row[4] = exact_integer(0); // zero
                            }
                            4 => {
                                row[0] = exact_ratio(((stat + 1) * add) as i128, 8);
                                row[1] = exact_ratio(((stat as i128) - 1) * (add as i128), 3);
                                row[2] = exact_ratio(((stat + 2) * add) as i128, 100);
                                row[3] = exact_ratio(-((add as i128) * (stat as i128 + 1)), 16);
                                row[4] = row[1].clone(); // dup
                            }
                            _ => {
                                for c in 0..5 {
                                    let sign = if (stat + c + add) % 2 == 0 { 1 } else { -1 };
                                    row[c] = exact_ratio(
                                        sign * ((stat + 1) * (c + 1) * add) as i128,
                                        [8, 3, 100, 16, 7][c],
                                    );
                                }
                            }
                        }
                        row
                    })
                    .collect()
            });
            for primary_only in [false, true] {
                for mask in 0_u8..32 {
                    let active = std::array::from_fn(|s| mask & (1 << s) != 0);
                    let budget = usize::from(mask % 6);
                    let expected = oracle_solve_exact(
                        &base,
                        &deltas,
                        mins,
                        active,
                        budget,
                        primary_only,
                        None,
                    );
                    let actual = solve_exact(
                        &base,
                        &deltas,
                        mins,
                        active,
                        budget,
                        primary_only,
                        None,
                        &mut || true,
                    )
                    .unwrap();
                    assert_eq!(
                        actual, expected,
                        "kept_pattern={kept_pattern} mask={mask} primary={primary_only}"
                    );
                    let compact_no_ranks = solve_exact_compact(
                        &base,
                        &deltas,
                        mins,
                        active,
                        budget,
                        primary_only,
                        None,
                        false,
                        &mut || true,
                    )
                    .unwrap();
                    assert_eq!(compact_no_ranks.combat, expected.combat);
                    assert!(compact_no_ranks.ranks.is_empty());

                    // Verify solve_exact_best on a sub-interval [p_min, p_max].
                    let p_min = usize::from(mask % (budget as u8 + 1));
                    let p_max = budget;
                    let best = solve_exact_best(
                        &base,
                        &deltas,
                        mins,
                        active,
                        budget,
                        p_min,
                        p_max,
                        primary_only,
                        None,
                        &mut || true,
                    )
                    .unwrap();
                    let expected_best = (p_min..=p_max)
                        .filter_map(|p| {
                            let c = expected.combat[p]?;
                            let r = expected.ranks[p]?;
                            Some((r, p, c))
                        })
                        .max_by(|a, b| a.0.cmp(&b.0).then_with(|| b.2.cmp(&a.2)))
                        .map(|(_, p, c)| (p, c));
                    assert_eq!(
                        best, expected_best,
                        "best kept_pattern={kept_pattern} mask={mask} primary={primary_only} p={p_min}..={p_max}"
                    );
                }
            }
        }
    }

    #[test]
    fn i64_and_i128_boundaries_and_odd_gcd_shrinking() {
        let mins = [0; 5];
        let active = [true, true, false, false, false];
        let base: [ExactRational; 5] = std::array::from_fn(|_| exact_integer(0));

        // 1. Exactly i64::MAX stays in i64; i64::MAX + 1 promotes to i128.
        let mut deltas_i64: [Vec<[ExactRational; 5]>; 5] =
            std::array::from_fn(|_| vec![exact_zero_row()]);
        deltas_i64[0].push(exact_row(
            exact_integer(i128::from(i64::MAX) - 1),
            exact_integer(0),
            exact_integer(0),
        ));
        deltas_i64[1].push(exact_row(
            exact_integer(1),
            exact_integer(0),
            exact_integer(0),
        ));
        let mut ticker = PollTicker::default();
        let (_, bound_i64) =
            normalize_kept_small(&deltas_i64, active, 2, &[0], &mut ticker, &mut || true)
                .unwrap()
                .unwrap();
        assert_eq!(bound_i64, i128::from(i64::MAX));
        assert_eq!(
            solve_exact(
                &base,
                &deltas_i64,
                mins,
                active,
                2,
                false,
                None,
                &mut || true
            )
            .unwrap(),
            oracle_solve_exact(&base, &deltas_i64, mins, active, 2, false, None)
        );

        let mut deltas_i128 = deltas_i64.clone();
        deltas_i128[0][1][0] = exact_integer(i128::from(i64::MAX));
        deltas_i128[1][1][0] = exact_integer(1);
        let (_, bound_i128) =
            normalize_kept_small(&deltas_i128, active, 2, &[0], &mut ticker, &mut || true)
                .unwrap()
                .unwrap();
        assert_eq!(bound_i128, i128::from(i64::MAX) + 1);
        assert_eq!(
            solve_exact(
                &base,
                &deltas_i128,
                mins,
                active,
                2,
                false,
                None,
                &mut || true
            )
            .unwrap(),
            oracle_solve_exact(&base, &deltas_i128, mins, active, 2, false, None)
        );

        // Even values summing to i64::MAX + 1 are halved via min_tz shift and stay in i64.
        let mut deltas_halved = deltas_i64.clone();
        deltas_halved[1][1][0] = exact_integer(2);
        let (_, bound_halved) =
            normalize_kept_small(&deltas_halved, active, 2, &[0], &mut ticker, &mut || true)
                .unwrap()
                .unwrap();
        assert_eq!(bound_halved, (i128::from(i64::MAX) + 1) / 2);

        // 2. Odd GCD shrinking >64-bit dyadic rationals down into i64 (mimicking Convergence!).
        let odd_factor: i128 = (1_i128 << 51) - 3; // large odd prime-like factor
        let mut deltas_gcd: [Vec<[ExactRational; 5]>; 5] =
            std::array::from_fn(|_| vec![exact_zero_row()]);
        deltas_gcd[0].push(exact_row(
            exact_ratio(odd_factor * 17, 1_i128 << 20),
            exact_integer(0),
            exact_integer(0),
        ));
        deltas_gcd[0].push(exact_row(
            exact_ratio(odd_factor * 31, 1_i128 << 19),
            exact_integer(0),
            exact_integer(0),
        ));
        deltas_gcd[1].push(exact_row(
            exact_ratio(-odd_factor * 13, 1_i128 << 18),
            exact_integer(0),
            exact_integer(0),
        ));
        let (_, bound_shrunk) =
            normalize_kept_small(&deltas_gcd, active, 3, &[0], &mut ticker, &mut || true)
                .unwrap()
                .unwrap();
        assert!(bound_shrunk <= i128::from(i64::MAX), "got {bound_shrunk}");
        assert_eq!(
            solve_exact(
                &base,
                &deltas_gcd,
                mins,
                active,
                3,
                false,
                None,
                &mut || true
            )
            .unwrap(),
            oracle_solve_exact(&base, &deltas_gcd, mins, active, 3, false, None)
        );

        // 3. i128 boundary: i128::MAX stays in i128; i128::MAX + 1 promotes to BigInt.
        let mut deltas_max128: [Vec<[ExactRational; 5]>; 5] =
            std::array::from_fn(|_| vec![exact_zero_row()]);
        deltas_max128[0].push(exact_row(
            exact_integer(i128::MAX - 1),
            exact_integer(0),
            exact_integer(0),
        ));
        deltas_max128[1].push(exact_row(
            exact_integer(1),
            exact_integer(0),
            exact_integer(0),
        ));
        let (_, b_max128) =
            normalize_kept_small(&deltas_max128, active, 2, &[0], &mut ticker, &mut || true)
                .unwrap()
                .unwrap();
        assert_eq!(b_max128, i128::MAX);
        assert_eq!(
            solve_exact(
                &base,
                &deltas_max128,
                mins,
                active,
                2,
                false,
                None,
                &mut || true
            )
            .unwrap(),
            oracle_solve_exact(&base, &deltas_max128, mins, active, 2, false, None)
        );
        deltas_max128[0][1][0] = exact_integer(i128::MAX);
        assert!(
            normalize_kept_small(&deltas_max128, active, 2, &[0], &mut ticker, &mut || true)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            solve_exact(
                &base,
                &deltas_max128,
                mins,
                active,
                2,
                false,
                None,
                &mut || true
            )
            .unwrap(),
            oracle_solve_exact(&base, &deltas_max128, mins, active, 2, false, None)
        );
    }

    #[test]
    fn allowed_holes_mask_and_sparse_and_cap_127_128_135() {
        let base: [ExactRational; 5] = std::array::from_fn(|_| exact_integer(0));
        // Holes with both Mask and Sparse variants and negative deltas / ties.
        let mut deltas: [Vec<[ExactRational; 5]>; 5] =
            std::array::from_fn(|_| vec![exact_zero_row()]);
        for (stat, slot) in deltas.iter_mut().enumerate().take(3) {
            *slot = (0..4)
                .map(|add| {
                    exact_row(
                        exact_ratio(((add as i128) - 1) * (stat as i128 + 1), 3),
                        exact_integer((add % 2) as i128),
                        exact_integer(add as i128),
                    )
                })
                .collect();
        }
        let active = [true, true, true, false, false];
        let mut allowed_mask = empty_dp_additions();
        let mut m0 = vec![0_u128; 10];
        m0[0] = 1;
        m0[2] = 1 << 2;
        allowed_mask[0] = StatAdditions::Mask(m0);
        let mut m1 = vec![0_u128; 10];
        m1[1] = 1 << 1;
        m1[3] = (1 << 1) | (1 << 3);
        m1[4] = 1 << 2;
        allowed_mask[1] = StatAdditions::Mask(m1);
        let mut m2 = vec![0_u128; 10];
        m2[1] = 1;
        m2[3] = 1 | (1 << 2);
        m2[5] = (1 << 1) | (1 << 2);
        allowed_mask[2] = StatAdditions::Mask(m2);

        let allowed_sparse: DpAdditions = std::array::from_fn(|s| match &allowed_mask[s] {
            StatAdditions::Empty => StatAdditions::Empty,
            StatAdditions::Mask(ms) => StatAdditions::Sparse(
                ms.iter()
                    .map(|&(mut m)| {
                        let mut v = Vec::new();
                        while m != 0 {
                            v.push(m.trailing_zeros() as u8);
                            m &= m - 1;
                        }
                        v
                    })
                    .collect(),
            ),
            StatAdditions::Sparse(v) => StatAdditions::Sparse(v.clone()),
        });

        for primary_only in [false, true] {
            let expected = oracle_solve_exact(
                &base,
                &deltas,
                [5; 5],
                active,
                9,
                primary_only,
                Some(&allowed_mask),
            );
            let actual_mask = solve_exact_compact(
                &base,
                &deltas,
                [5; 5],
                active,
                9,
                primary_only,
                Some(&allowed_mask),
                true,
                &mut || true,
            )
            .unwrap();
            let actual_sparse = solve_exact_compact(
                &base,
                &deltas,
                [5; 5],
                active,
                9,
                primary_only,
                Some(&allowed_sparse),
                true,
                &mut || true,
            )
            .unwrap();
            let dp_mask = compact_to_dp_result(actual_mask, active, primary_only, 10);
            let dp_sparse = compact_to_dp_result(actual_sparse, active, primary_only, 10);
            assert_eq!(dp_mask, expected, "mask primary={primary_only}");
            assert_eq!(dp_sparse, expected, "sparse primary={primary_only}");
        }

        // Test Empty allowed stat short-circuits cleanly.
        let mut allowed_empty = empty_dp_additions();
        allowed_empty[0] = StatAdditions::Empty;
        let res_empty = solve_exact_compact(
            &base,
            &deltas,
            [5; 5],
            active,
            9,
            true,
            Some(&allowed_empty),
            true,
            &mut || true,
        )
        .unwrap();
        assert!(res_empty.combat.iter().all(Option::is_none));
        assert!(res_empty.ranks.iter().all(Option::is_none));

        // Test cap = 127 (Mask boundary), cap = 128 (Sparse boundary), cap = 135 (Sparse).
        for cap in [127_usize, 128, 135] {
            let mut large_deltas: [Vec<[ExactRational; 5]>; 5] =
                std::array::from_fn(|_| vec![exact_zero_row()]);
            large_deltas[0] = (0..=cap)
                .map(|a| {
                    exact_row(
                        exact_integer((a % 13) as i128),
                        exact_integer(0),
                        exact_integer(0),
                    )
                })
                .collect();
            large_deltas[1] = (0..=cap)
                .map(|a| {
                    exact_row(
                        exact_integer((a % 13) as i128),
                        exact_integer(0),
                        exact_integer(0),
                    )
                })
                .collect();
            let two_active = [true, true, false, false, false];
            let compact = solve_exact_compact(
                &base,
                &large_deltas,
                [0; 5],
                two_active,
                cap,
                true,
                None,
                true,
                &mut || true,
            )
            .unwrap();
            if cap < 128 {
                assert!(
                    matches!(compact.additions[0], StatAdditions::Mask(_)),
                    "cap={cap}"
                );
                assert!(
                    matches!(compact.additions[1], StatAdditions::Mask(_)),
                    "cap={cap}"
                );
            } else {
                assert!(
                    matches!(compact.additions[0], StatAdditions::Sparse(_)),
                    "cap={cap}"
                );
                assert!(
                    matches!(compact.additions[1], StatAdditions::Sparse(_)),
                    "cap={cap}"
                );
            }
            let dp = compact_to_dp_result(compact, two_active, true, cap + 1);
            let oracle =
                oracle_solve_exact(&base, &large_deltas, [0; 5], two_active, cap, true, None);
            assert_eq!(dp, oracle, "cap={cap}");
        }
    }

    #[test]
    fn binary_gcd_matches_euclid_on_small_and_large_values() {
        let euclid = |mut a: u128, mut b: u128| {
            while b != 0 {
                let r = a % b;
                a = b;
                b = r;
            }
            a
        };
        let samples: &[u128] = &[
            0,
            1,
            2,
            3,
            6,
            12,
            17,
            64,
            u64::MAX as u128,
            (u64::MAX as u128) + 1,
            (1_u128 << 51) - 3,
            ((1_u128 << 51) - 3) * 19,
            ((1_u128 << 51) - 3) * (1_u128 << 40),
            i128::MAX as u128,
        ];
        for &a in samples {
            for &b in samples {
                assert_eq!(binary_gcd_u128(a, b), euclid(a, b), "a={a} b={b}");
                if a > 0 && b > 0 {
                    let oa = a >> a.trailing_zeros();
                    let ob = b >> b.trailing_zeros();
                    assert_eq!(
                        binary_gcd_odd_u128(oa, ob),
                        euclid(oa, ob),
                        "oa={oa} ob={ob}"
                    );
                }
            }
        }
    }

    #[test]
    fn checked_scale_ratio_rejects_non_multiples_and_scales_exact_multiples() {
        assert_eq!(checked_scale_ratio(&Ratio::new_raw(1, 3), 4), None);
        assert_eq!(checked_scale_ratio(&Ratio::new_raw(1, 2), 3), None);
        assert_eq!(checked_scale_ratio(&Ratio::new_raw(-1, 3), 5), None);
        assert_eq!(checked_scale_ratio(&Ratio::new_raw(1, 3), 6), Some(2));
        assert_eq!(checked_scale_ratio(&Ratio::new_raw(-5, 3), 12), Some(-20));
        assert_eq!(checked_scale_ratio(&Ratio::new_raw(3, 4), 16), Some(12));
        assert_eq!(checked_scale_ratio(&Ratio::new_raw(7, 6), 6), Some(7));
    }

    #[test]
    fn flat_small_deltas_layout_round_trip_and_normalization_equivalence() {
        // Empty k_count == 0 and all-zero stat_lens.
        let empty_k = FlatSmallDeltas::new([2, 0, 3, 0, 1], 0);
        assert_eq!(empty_k.stat_lens(), [2, 0, 3, 0, 1]);
        assert_eq!(empty_k.total_values, 6);
        assert!(empty_k.data.is_empty());

        let empty_stats = FlatSmallDeltas::new([0; COMBAT_STAT_COUNT], 3);
        assert_eq!(empty_stats.total_values, 0);
        assert!(empty_stats.data.is_empty());
        for k in 0..3 {
            assert!(empty_stats.col(k).is_empty());
            for stat in 0..COMBAT_STAT_COUNT {
                assert!(empty_stats.stat_slice(k, stat).is_empty());
            }
        }

        // Column-major indexing and round-trip.
        let lens = [2, 0, 3, 1, 2];
        let mut flat = FlatSmallDeltas::new(lens, 3);
        assert_eq!(flat.stat_offsets, [0, 2, 2, 5, 6]);
        assert_eq!(flat.total_values, 8);
        assert_eq!(flat.data.len(), 24);
        for k in 0..3 {
            let col = flat.col_mut(k);
            let mut off = 0;
            for (stat, &len) in lens.iter().enumerate() {
                for add in 0..len {
                    col[off + add] = ((k as i128) + 1) * 1000 + (stat as i128) * 10 + (add as i128);
                }
                off += len;
            }
        }
        for k in 0..3 {
            for (stat, &len) in lens.iter().enumerate() {
                let slice = flat.stat_slice(k, stat);
                assert_eq!(slice.len(), len);
                for (add, &actual) in slice.iter().enumerate() {
                    let expected = ((k as i128) + 1) * 1000 + (stat as i128) * 10 + (add as i128);
                    assert_eq!(actual, expected);
                    let raw_idx = k * flat.total_values + flat.stat_offsets[stat] + add;
                    assert_eq!(flat.data[raw_idx], expected);
                }
            }
        }

        // Equivalence of normalize_kept_small multi-component output against per-component runs
        // and convert_deltas_{i64,i128}.
        let active = [true, false, true, true, false];
        let deltas: [Vec<[ExactRational; 5]>; 5] = [
            vec![
                exact_zero_row(),
                exact_row(exact_ratio(1, 8), exact_ratio(-2, 3), exact_ratio(5, 6)),
                exact_row(exact_ratio(3, 4), exact_ratio(1, 6), exact_ratio(-1, 2)),
            ],
            vec![],
            vec![
                exact_zero_row(),
                exact_row(exact_ratio(-5, 16), exact_ratio(4, 9), exact_ratio(7, 12)),
            ],
            vec![
                exact_zero_row(),
                exact_row(exact_ratio(1, 2), exact_ratio(0, 1), exact_ratio(1, 3)),
                exact_row(exact_ratio(1, 4), exact_ratio(5, 3), exact_ratio(2, 3)),
                exact_row(exact_ratio(-3, 8), exact_ratio(-1, 3), exact_ratio(-5, 6)),
            ],
            vec![],
        ];
        let slots = 3;
        let kept = [0, 1, 2];
        let mut ticker = PollTicker::default();
        let (multi, multi_bound) =
            normalize_kept_small(&deltas, active, slots, &kept, &mut ticker, &mut || true)
                .unwrap()
                .unwrap();
        assert_eq!(multi.stat_lens(), [3, 0, 2, 3, 0]);
        assert_eq!(multi.total_values, 8);
        assert_eq!(multi.k_count, 3);
        assert_eq!(multi.data.len(), 24);

        let mut expected_max_bound = 0_i128;
        for (k_idx, &comp) in kept.iter().enumerate() {
            let (single, single_bound) =
                normalize_kept_small(&deltas, active, slots, &[comp], &mut ticker, &mut || true)
                    .unwrap()
                    .unwrap();
            expected_max_bound = expected_max_bound.max(single_bound);
            assert_eq!(multi.col(k_idx), single.col(0));
            for stat in 0..COMBAT_STAT_COUNT {
                assert_eq!(multi.stat_slice(k_idx, stat), single.stat_slice(0, stat));
            }
        }
        assert_eq!(multi_bound, expected_max_bound);

        let conv64: [Vec<[i64; 3]>; COMBAT_STAT_COUNT] = convert_deltas_i64(&multi);
        let conv128: [Vec<[i128; 3]>; COMBAT_STAT_COUNT] = convert_deltas_i128(&multi);
        for stat in 0..COMBAT_STAT_COUNT {
            assert_eq!(conv64[stat].len(), multi.stat_lens()[stat]);
            assert_eq!(conv128[stat].len(), multi.stat_lens()[stat]);
            for add in 0..multi.stat_lens()[stat] {
                for c in 0..3 {
                    let expected = multi.stat_slice(c, stat)[add];
                    assert_eq!(conv128[stat][add][c], expected);
                    assert_eq!(i128::from(conv64[stat][add][c]), expected);
                }
            }
        }
    }
}
