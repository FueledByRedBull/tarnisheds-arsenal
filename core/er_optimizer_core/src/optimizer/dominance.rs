//! Exact AR upper bounds, bleed arc tables and bucket dominance, flat-AR Ash
//! dominance filtering, and dominance invariant tests.

use super::*;

pub(super) fn compute_unit_max_buff(
    prepared: &PreparedWeapon<'_>,
    aow_indices: &[u32],
    physical_only: bool,
) -> Result<ExactRational, String> {
    let mut maximum = ExactRational::zero();
    for &aow_idx in aow_indices {
        if let Some(ash) = prepared.aow_choices[aow_idx as usize].aow {
            let exact = ash.buff_exact();
            let buff = if physical_only {
                exact.physical.clone()?
            } else {
                exact.total.clone()?
            };
            if buff > maximum {
                maximum = buff;
            }
        }
    }
    Ok(maximum)
}

pub(super) fn choice_ar_buff(
    choice: &AowChoice<'_>,
    physical_only: bool,
) -> Result<ExactRational, String> {
    match choice.aow {
        Some(ash) => {
            let exact = ash.buff_exact();
            if physical_only {
                exact.physical.clone()
            } else {
                exact.total.clone()
            }
        }
        None => Ok(ExactRational::zero()),
    }
}

fn compute_ar_box_base(
    search: &RelevantStatSearch,
    request: &OptimizeRequest,
    prepared: &PreparedWeapon<'_>,
    upgrade: u8,
    data: &GameData,
    physical_only: bool,
    curve_maxima: &mut crate::math::exact::CurveMaxima,
) -> Result<ExactRational, String> {
    let mut mins = search.mins.map(u16::from);
    let maxima = formula_max_stats(search, request, prepared.weapon);
    mins[0] = effective_str_for_weapon(request, prepared.weapon, search.mins[0]);
    let upper = crate::math::exact::exact_ar_upper_bound(
        prepared.weapon,
        upgrade,
        data,
        mins,
        maxima,
        curve_maxima,
    )?;
    Ok(if physical_only {
        upper[0].clone()
    } else {
        sum_components(&upper)
    })
}

fn compute_ar_uch_base(
    search: &RelevantStatSearch,
    prepared: &PreparedWeapon<'_>,
    upgrade: u8,
    data: &GameData,
    two_handing: bool,
    physical_only: bool,
) -> Option<ScaledBound> {
    let caps: [u8; COMBAT_STAT_COUNT] = std::array::from_fn(|i| search.maxs[i] - search.mins[i]);
    uch_ar_base_bound(
        prepared.weapon,
        upgrade,
        data,
        search.mins,
        caps,
        search.active,
        usize::from(search.min_active_spend()),
        usize::from(search.max_active_spend()),
        two_handing,
        physical_only,
    )
}

#[derive(Clone, Default)]
pub(super) struct LocalArBound {
    pub(super) box_base: Option<ExactRational>,
    pub(super) uch_base: Option<Option<ScaledBound>>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn ar_upgrade_pruned_two_stage(
    search: &RelevantStatSearch,
    request: &OptimizeRequest,
    prepared: &PreparedWeapon<'_>,
    upgrade: u8,
    data: &GameData,
    two_handing: bool,
    physical_only: bool,
    buff: &ExactRational,
    world_multiplier: &ExactRational,
    cutoff_score: &ExactRational,
    curve_maxima: &mut crate::math::exact::CurveMaxima,
    local: &mut LocalArBound,
    shared_slot: Option<&CachedArBound>,
) -> Result<bool, String> {
    // If UCH was already computed for this upgrade, test it directly.
    if let Some(uch) = local.uch_base {
        return Ok(uch.is_some_and(|base| {
            scaled_ar_with_buff_lt_cutoff(base, buff, world_multiplier, cutoff_score)
        }));
    }
    if let Some(slot) = shared_slot
        && let Some(&uch) = slot.uch_base.get()
    {
        local.uch_base = Some(uch);
        return Ok(uch.is_some_and(|base| {
            scaled_ar_with_buff_lt_cutoff(base, buff, world_multiplier, cutoff_score)
        }));
    }

    // Stage 1: box upper bound (reuse cached value when available).
    let box_base = match &local.box_base {
        Some(base) => base.clone(),
        None => {
            let base = match shared_slot {
                Some(slot) => slot
                    .box_base
                    .get_or_init(|| {
                        let mut slot_curve_maxima =
                            std::array::from_fn(|_| std::array::from_fn(|_| None));
                        compute_ar_box_base(
                            search,
                            request,
                            prepared,
                            upgrade,
                            data,
                            physical_only,
                            &mut slot_curve_maxima,
                        )
                    })
                    .clone()?,
                None => compute_ar_box_base(
                    search,
                    request,
                    prepared,
                    upgrade,
                    data,
                    physical_only,
                    curve_maxima,
                )?,
            };
            local.box_base = Some(base.clone());
            base
        }
    };
    if (box_base + buff) * world_multiplier < *cutoff_score {
        return Ok(true);
    }

    // Stage 2: budget-aware integer UCH bound.
    let uch = match shared_slot {
        Some(slot) => *slot.uch_base.get_or_init(|| {
            compute_ar_uch_base(search, prepared, upgrade, data, two_handing, physical_only)
        }),
        None => compute_ar_uch_base(search, prepared, upgrade, data, two_handing, physical_only),
    };
    local.uch_base = Some(uch);
    Ok(uch.is_some_and(|base| {
        scaled_ar_with_buff_lt_cutoff(base, buff, world_multiplier, cutoff_score)
    }))
}

/// Exact bleed buildup table over reachable ARC values `lo..=hi` for one weapon, upgrade,
/// and 4-field Ash bleed effect. Preserves all gameplay floors and `f32` rounding identically
/// to `exact_bleed`, and remains sound on non-monotone curves.
pub(super) struct BleedArcTable {
    lo: u8,
    values: Vec<ExactRational>,
    max: ExactRational,
}

impl BleedArcTable {
    fn build(
        weapon: &Weapon,
        upgrade: u8,
        base_stats: Stats,
        lo: u8,
        hi: u8,
        data: &GameData,
        aow: Option<&Aow>,
    ) -> Result<Self, String> {
        let mut stats = base_stats;
        let len = usize::from(hi.saturating_sub(lo)) + 1;
        let mut values = Vec::with_capacity(len);
        let mut max = ExactRational::zero();
        for arc in lo..=hi {
            stats.arc = arc;
            let bleed = crate::math::exact::exact_bleed(weapon, upgrade, &stats, data, aow)?;
            if arc == lo || bleed > max {
                max = bleed.clone();
            }
            values.push(bleed);
        }
        Ok(Self { lo, values, max })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn first_qualifying_arc(&self, cutoff: &ExactRational) -> Option<u8> {
        self.values
            .iter()
            .position(|value| value >= cutoff)
            .map(|offset| self.lo + offset as u8)
    }

    /// True iff `self` strictly dominates `other` on every ARC in `lo..=hi` for `BleedThenAr`
    /// with positive `world_multiplier`:
    /// - `self[i] >= other[i]` for all `i`, AND
    /// - either `self[i] > other[i]` for ALL `i`, OR `self_buff > other_buff`.
    fn dominates(
        &self,
        other: &Self,
        self_buff: &ExactRational,
        other_buff: &ExactRational,
    ) -> bool {
        debug_assert!(!self.values.is_empty());
        debug_assert_eq!(self.lo, other.lo);
        debug_assert_eq!(self.values.len(), other.values.len());
        let mut strictly_better_all = true;
        for (a, b) in self.values.iter().zip(&other.values) {
            if a < b {
                return false;
            }
            if a == b {
                strictly_better_all = false;
            }
        }
        strictly_better_all || self_buff > other_buff
    }
}

fn bleed_curve_nondecreasing(
    weapon: &Weapon,
    upgrade: u8,
    lo: u8,
    hi: u8,
    data: &GameData,
) -> bool {
    let Some(reinforce) = data.reinforce_level(weapon.reinforce_type, upgrade) else {
        return false;
    };
    if reinforce.scaling_mult[STAT_ARC] < 0.0 {
        return false;
    }
    let curve = |arc: u8| data.calc_curve_value(weapon.status_curve_ids.blood, u16::from(arc));
    if curve(lo).is_none() {
        return false;
    }
    ((lo + 1)..=hi).all(|arc| match (curve(arc - 1), curve(arc)) {
        (Some(lower), Some(upper)) => lower <= upper,
        _ => false,
    })
}

pub(super) struct BleedEffectBucket<'a> {
    pub(super) effect: [u32; 4],
    sample_aow: Option<&'a Aow>,
    pub(super) max: ExactRational,
    /// Populated eagerly when the bleed curve is not verified non-decreasing, or lazily on
    /// demand when pointwise dominance compares >= 2 surviving buckets.
    table: Option<BleedArcTable>,
    max_buff: ExactRational,
}

impl<'a> BleedEffectBucket<'a> {
    pub(super) fn ensure_table(
        &mut self,
        weapon: &Weapon,
        upgrade: u8,
        base_stats: Stats,
        lo: u8,
        hi: u8,
        data: &GameData,
    ) -> Result<&BleedArcTable, String> {
        if self.table.is_none() {
            self.table = Some(BleedArcTable::build(
                weapon,
                upgrade,
                base_stats,
                lo,
                hi,
                data,
                self.sample_aow,
            )?);
        }
        Ok(self.table.as_ref().expect("table initialized"))
    }

    #[allow(clippy::too_many_arguments)]
    fn first_qualifying_arc(
        &self,
        cutoff: &ExactRational,
        weapon: &Weapon,
        upgrade: u8,
        base_stats: Stats,
        lo: u8,
        hi: u8,
        data: &GameData,
    ) -> Result<Option<u8>, String> {
        if let Some(table) = &self.table {
            return Ok(table.first_qualifying_arc(cutoff));
        }
        // Fast path: bucket was built on a verified non-decreasing bleed curve.
        if self.max < *cutoff {
            return Ok(None);
        }
        let mut stats = base_stats;
        let mut left = lo;
        let mut right = hi;
        while left < right {
            let mid = left + (right - left) / 2;
            stats.arc = mid;
            if crate::math::exact::exact_bleed(weapon, upgrade, &stats, data, self.sample_aow)?
                >= *cutoff
            {
                right = mid;
            } else {
                left = mid + 1;
            }
        }
        Ok(Some(left))
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_bleed_effect_buckets<'a>(
    prepared: &PreparedWeapon<'a>,
    aow_indices: &[usize],
    upgrade: u8,
    base_stats: Stats,
    lo: u8,
    hi: u8,
    data: &GameData,
) -> Result<Vec<BleedEffectBucket<'a>>, String> {
    let monotone = bleed_curve_nondecreasing(prepared.weapon, upgrade, lo, hi, data);
    let mut hi_stats = base_stats;
    hi_stats.arc = hi;
    let mut buckets: Vec<BleedEffectBucket<'a>> = Vec::new();
    for &aow_idx in aow_indices {
        let choice = &prepared.aow_choices[aow_idx];
        let effect = bleed_effect_key(choice);
        let buff = choice_ar_buff(choice, false)?;
        if let Some(bucket) = buckets.iter_mut().find(|bucket| bucket.effect == effect) {
            if buff > bucket.max_buff {
                bucket.max_buff = buff;
            }
        } else if monotone {
            let max = crate::math::exact::exact_bleed(
                prepared.weapon,
                upgrade,
                &hi_stats,
                data,
                choice.aow,
            )?;
            buckets.push(BleedEffectBucket {
                effect,
                sample_aow: choice.aow,
                max,
                table: None,
                max_buff: buff,
            });
        } else {
            let table = BleedArcTable::build(
                prepared.weapon,
                upgrade,
                base_stats,
                lo,
                hi,
                data,
                choice.aow,
            )?;
            let max = table.max.clone();
            buckets.push(BleedEffectBucket {
                effect,
                sample_aow: choice.aow,
                max,
                table: Some(table),
                max_buff: buff,
            });
        }
    }
    Ok(buckets)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn mark_dominated_bleed_buckets(
    buckets: &mut [BleedEffectBucket<'_>],
    drop_mask: &mut [bool],
    weapon: &Weapon,
    upgrade: u8,
    base_stats: Stats,
    lo: u8,
    hi: u8,
    data: &GameData,
) -> Result<(), String> {
    let surviving_indices: Vec<usize> = drop_mask
        .iter()
        .enumerate()
        .filter_map(|(i, &dropped)| (!dropped).then_some(i))
        .collect();
    if surviving_indices.len() < 2 {
        return Ok(());
    }
    for &i in &surviving_indices {
        buckets[i].ensure_table(weapon, upgrade, base_stats, lo, hi, data)?;
    }
    for &i in &surviving_indices {
        let target_table = buckets[i].table.as_ref().expect("ensured table");
        let target_buff = &buckets[i].max_buff;
        for &j in &surviving_indices {
            if i != j {
                let rival_table = buckets[j].table.as_ref().expect("ensured table");
                if rival_table.dominates(target_table, &buckets[j].max_buff, target_buff) {
                    drop_mask[i] = true;
                    break;
                }
            }
        }
    }
    Ok(())
}

pub(super) fn has_multiple_bleed_effects(
    prepared: &PreparedWeapon<'_>,
    aow_indices: &[usize],
) -> bool {
    let Some(&first_idx) = aow_indices.first() else {
        return false;
    };
    let first = bleed_effect_key(&prepared.aow_choices[first_idx]);
    aow_indices[1..]
        .iter()
        .any(|&idx| bleed_effect_key(&prepared.aow_choices[idx]) != first)
}

pub(super) fn bleed_effect_key(choice: &AowChoice<'_>) -> [u32; 4] {
    primary_effect_key(choice)[5..]
        .try_into()
        .expect("four bleed effect fields")
}

pub(super) fn flat_ar_dominance_applies(
    group_mode: ResultGroupMode,
    request: &OptimizeRequest,
) -> bool {
    (matches!(group_mode, ResultGroupMode::WeaponOnly) || request.top_k == 1)
        && request.damage_multiplier() > 0.0
        && request.objective.scores_ar()
}

pub(super) fn retain_undominated_flat_ar_aows(
    prepared: &PreparedWeapon<'_>,
    aow_indices: &[u32],
    request: &OptimizeRequest,
) -> Result<Vec<usize>, String> {
    // With the same bleed effect, flat buffs order the shared primary pair independently of stats.
    // Group by bleed effect for BleedThenAr and (belt-and-suspenders) whenever min_bleed is set.
    let group_by_bleed = matches!(request.objective, OptimizeObjective::BleedThenAr)
        || request.requirements.min_bleed_buildup.is_some();
    let mut best_buffs = HashMap::new();
    let mut keys = Vec::with_capacity(aow_indices.len());
    for &index in aow_indices {
        let choice = &prepared.aow_choices[index as usize];
        let bleed_effect: [u32; 4] = if group_by_bleed {
            bleed_effect_key(choice)
        } else {
            [0; 4]
        };
        let (physical, total) = match choice.aow {
            Some(ash) => {
                let buff = ash.buff_exact();
                let total = buff.total.clone()?;
                (buff.physical.clone()?, total)
            }
            None => (ExactRational::zero(), ExactRational::zero()),
        };
        let score = match request.objective {
            OptimizeObjective::MaxPhysicalAr => physical,
            OptimizeObjective::BleedThenAr => ExactRational::zero(),
            _ => total.clone(),
        };
        let key = (score, total);
        best_buffs
            .entry(bleed_effect)
            .and_modify(|best: &mut (ExactRational, ExactRational)| {
                if key > *best {
                    *best = key.clone();
                }
            })
            .or_insert_with(|| key.clone());
        keys.push((bleed_effect, key));
    }
    Ok(aow_indices
        .iter()
        .zip(keys.iter())
        .filter_map(|(&index, (effect, key))| {
            (best_buffs.get(effect) == Some(key)).then_some(index as usize)
        })
        .collect())
}

pub(super) enum UpgradeFlags {
    Inline([bool; 26]),
    Heap(Vec<bool>),
}

impl UpgradeFlags {
    pub(super) fn new(len: usize) -> Self {
        if len <= 26 {
            Self::Inline([false; 26])
        } else {
            Self::Heap(vec![false; len])
        }
    }

    pub(super) fn get(&self, idx: usize) -> bool {
        match self {
            Self::Inline(arr) => arr[idx],
            Self::Heap(vec) => vec[idx],
        }
    }

    pub(super) fn set(&mut self, idx: usize) {
        match self {
            Self::Inline(arr) => arr[idx] = true,
            Self::Heap(vec) => vec[idx] = true,
        }
    }
}

/// When `max_bleed == cutoff.score`, restricts `mins[STAT_ARC]` to the lowest ARC reaching
/// `cutoff.score` (sound even on non-monotone curves via linear scan of `BleedArcTable`),
/// checks the cheap Stage-1 exact AR box bound first, and only runs `uch_ar_base_bound` if
/// Stage 1 does not prune. Fails closed (`Ok(false)`) whenever UCH cannot apply.
#[allow(clippy::too_many_arguments)]
pub(super) fn bleed_tie_ar_pruned_from_buckets(
    search: &RelevantStatSearch,
    request: &OptimizeRequest,
    weapon: &Weapon,
    buckets: &[&BleedEffectBucket<'_>],
    upgrade: u8,
    base_stats: Stats,
    lo: u8,
    hi: u8,
    data: &GameData,
    two_handing: bool,
    world_multiplier: &ExactRational,
    cutoff: &ObjectiveKey,
) -> Result<bool, String> {
    let mut min_arc_req: Option<u8> = None;
    let mut max_tie_buff: Option<ExactRational> = None;
    for bucket in buckets {
        if let Some(floor) =
            bucket.first_qualifying_arc(&cutoff.score, weapon, upgrade, base_stats, lo, hi, data)?
        {
            min_arc_req = Some(match min_arc_req {
                Some(prev) => prev.min(floor),
                None => floor,
            });
            match &mut max_tie_buff {
                Some(prev) if bucket.max_buff > *prev => *prev = bucket.max_buff.clone(),
                None => max_tie_buff = Some(bucket.max_buff.clone()),
                _ => {}
            }
        }
    }

    let (Some(arc_req), Some(max_tie_buff)) = (min_arc_req, max_tie_buff) else {
        return Ok(true);
    };
    let mut mins = search.mins;
    mins[STAT_ARC] = mins[STAT_ARC].max(arc_req);
    if mins[STAT_ARC] > search.maxs[STAT_ARC] {
        return Ok(true);
    }
    let raise = usize::from(mins[STAT_ARC] - search.mins[STAT_ARC]);
    if raise > usize::from(search.remaining_free) {
        return Ok(true);
    }
    let remaining_free = usize::from(search.remaining_free) - raise;
    let caps: [u8; COMBAT_STAT_COUNT] = std::array::from_fn(|i| search.maxs[i] - mins[i]);
    let inactive_cap: usize = (0..COMBAT_STAT_COUNT)
        .filter(|&i| !search.active[i])
        .map(|i| usize::from(caps[i]))
        .sum();
    let active_cap: usize = (0..COMBAT_STAT_COUNT)
        .filter(|&i| search.active[i])
        .map(|i| usize::from(caps[i]))
        .sum();
    if remaining_free > active_cap + inactive_cap {
        return Ok(true);
    }

    // Stage 1: cheap exact AR box bound over [mins', mins' + min(caps, remaining_free')].
    let mut box_mins = mins.map(u16::from);
    box_mins[0] = effective_str_for_weapon(request, weapon, mins[0]);
    let mut box_maxs: [u16; COMBAT_STAT_COUNT] =
        std::array::from_fn(|i| u16::from(mins[i]) + u16::from(caps[i]).min(remaining_free as u16));
    box_maxs[0] = box_maxs[0].max(effective_str_for_weapon(request, weapon, box_maxs[0] as u8));
    let mut local_curve_maxima = std::array::from_fn(|_| std::array::from_fn(|_| None));
    let upper = crate::math::exact::exact_ar_upper_bound(
        weapon,
        upgrade,
        data,
        box_mins,
        box_maxs,
        &mut local_curve_maxima,
    )?;
    let box_base = sum_components(&upper);
    if (box_base + &max_tie_buff) * world_multiplier < cutoff.ar_total {
        return Ok(true);
    }

    // Stage 2: budget-aware integer UCH AR bound.
    let p_min = remaining_free.saturating_sub(inactive_cap);
    let p_max = remaining_free.min(active_cap);
    let Some(base_uch) = uch_ar_base_bound(
        weapon,
        upgrade,
        data,
        mins,
        caps,
        search.active,
        p_min,
        p_max,
        two_handing,
        false,
    ) else {
        return Ok(false);
    };
    Ok(scaled_ar_with_buff_lt_cutoff(
        base_uch,
        &max_tie_buff,
        world_multiplier,
        &cutoff.ar_total,
    ))
}

pub(super) fn weapon_ar_dominance_inputs_nonnegative(
    weapon: &Weapon,
    data: &GameData,
    mins: [u16; COMBAT_STAT_COUNT],
    maxima: [u16; COMBAT_STAT_COUNT],
    physical_only: bool,
) -> bool {
    let Some(plain) = data.attack_element(weapon.attack_element_correct_id) else {
        return false;
    };
    let ext = data.attack_element_ext(weapon.attack_element_correct_id);
    let max_dmg = if physical_only {
        1
    } else {
        crate::model::DAMAGE_TYPE_COUNT
    };
    (0..max_dmg).all(|damage_idx| {
        let base = weapon.base[damage_idx];
        if base == 0.0 {
            return true;
        }
        if !base.is_finite() || base < 0.0 {
            return false;
        }
        let curve_id = weapon.damage_curve_ids[damage_idx];
        (0..COMBAT_STAT_COUNT).all(|stat_idx| {
            let coeff_nonnegative = match ext {
                Some(record) => {
                    if !record.stat_scales(stat_idx, damage_idx) {
                        true
                    } else if let Some(overwrite) = record.overwrite_rate(stat_idx, damage_idx) {
                        overwrite.is_finite() && overwrite >= 0.0
                    } else {
                        let scaling = weapon.scaling[stat_idx];
                        let influence = record.influence_rate(stat_idx, damage_idx);
                        scaling.is_finite()
                            && scaling >= 0.0
                            && influence.is_finite()
                            && influence >= 0.0
                    }
                }
                None => {
                    if !plain.scales[stat_idx][damage_idx] {
                        true
                    } else {
                        let scaling = weapon.scaling[stat_idx];
                        scaling.is_finite() && scaling >= 0.0
                    }
                }
            };
            coeff_nonnegative
                && data
                    .calc_curve_max_ceil_q32(curve_id, mins[stat_idx], maxima[stat_idx])
                    .is_some()
        })
    })
}

#[cfg(test)]
mod dominance_tests {
    use super::super::*;
    use super::BleedArcTable;
    use crate::data::{VANILLA_PROFILE_ID, load_embedded_game_profile};

    #[test]
    fn negative_scaling_disables_ar_dominance_chain_skip() {
        let data = load_embedded_game_profile(VANILLA_PROFILE_ID).expect("vanilla");
        let mut weapon = data
            .weapons
            .iter()
            .find(|w| w.name == "Claymore" && w.affinity == "Standard")
            .expect("claymore")
            .clone();
        let mins = [16_u16; COMBAT_STAT_COUNT];
        let maxima = [20_u16; COMBAT_STAT_COUNT];
        assert!(weapon_ar_dominance_inputs_nonnegative(
            &weapon, &data, mins, maxima, false
        ));

        // Negative scaling on an active stat (STR -> Physical) must prevent chain-skipping
        // even when reinforce multipliers increase with upgrade level.
        weapon.scaling[0] = -0.5;
        assert!(!weapon_ar_dominance_inputs_nonnegative(
            &weapon, &data, mins, maxima, true
        ));
        assert!(!weapon_ar_dominance_inputs_nonnegative(
            &weapon, &data, mins, maxima, false
        ));
    }

    fn samurai_request(objective: OptimizeObjective) -> OptimizeRequest {
        OptimizeRequest {
            class_name: "Samurai".to_string(),
            character_level: 14,
            current_stats: Stats {
                vig: 12,
                mnd: 11,
                end: 13,
                str: 12,
                dex: 15,
                int: 9,
                fai: 8,
                arc: 8,
            },
            min_combat_stats: [0, 0, 0, 0, 0],
            locked_combat_stats: [None, None, None, None, None],
            standard_max_upgrade: 0,
            somber_max_upgrade: 0,
            exact_upgrade: true,
            two_handing: false,
            dlc_scaling: false,
            scadutree_level: 0,
            weapon_name: Some("Uchigatana".to_string()),
            affinity: Some("Blood".to_string()),
            aow_name: None,
            weapon_type_key: None,
            somber_filter: SomberFilter::All,
            filters: Vec::new(),
            result_grouping: ResultGrouping::Loadout,
            objective,
            top_k: 1,
            requirements: SearchRequirements::default(),
        }
    }

    #[test]
    fn loadout_top_k_one_dominance_matches_exhaustive() {
        let data = load_embedded_game_profile(VANILLA_PROFILE_ID).expect("vanilla");
        let cases = [
            (OptimizeObjective::MaxAr, None, 14),
            (OptimizeObjective::MaxPhysicalAr, None, 14),
            (OptimizeObjective::BleedThenAr, None, 16),
            (OptimizeObjective::MaxAr, Some(50), 16),
        ];
        for (objective, min_bleed_buildup, level) in cases {
            let mut request = samurai_request(objective);
            request.character_level = level;
            request.requirements.min_bleed_buildup = min_bleed_buildup;
            let plan = prepare_search(&request, &data).expect("prepare");
            let group_mode = result_group_mode(&request);
            assert_eq!(group_mode, ResultGroupMode::Loadout);

            let total = plan.estimate().combinations;
            let mut dp_progress = SerialSearchProgress::new(total, 0, |_| {}, || true);
            let dp = score_serial(
                &plan,
                &plan.serial_work_units,
                group_mode,
                &mut dp_progress,
                None,
                None,
            )
            .expect("dp search");

            let mut ex_progress = SerialSearchProgress::new(total, 0, |_| {}, || true);
            let mut exhaustive = Vec::new();
            for &unit in &plan.serial_work_units {
                let rows = search_work_unit_exhaustive(&plan, unit, group_mode, &mut ex_progress)
                    .expect("exhaustive search");
                for row in rows {
                    if could_enter_scored_top_k(&exhaustive, &row, request.top_k) {
                        push_scored_top_k(
                            &mut exhaustive,
                            row,
                            &plan.weapons,
                            group_mode,
                            request.top_k,
                        );
                    }
                }
            }
            assert_eq!(
                dp.len(),
                exhaustive.len(),
                "objective={objective:?} min_bleed={min_bleed_buildup:?}"
            );
            for (got, want) in dp.iter().zip(&exhaustive) {
                assert_eq!(got.key, want.key);
                assert_eq!(got.stats, want.stats);
                assert_eq!(got.upgrade, want.upgrade);
                assert_eq!(got.aow_idx, want.aow_idx);
                assert_eq!(got.route_id, want.route_id);
            }
        }
    }

    #[test]
    fn bleed_arc_table_handles_non_monotone_curve_and_strict_dominance() {
        let rat = |n: i64| ExactRational::from_integer(BigInt::from(n));
        // Synthetic non-monotone bleed curve: dips from 80 down to 40, then rises to 90.
        let non_mono = BleedArcTable {
            lo: 10,
            values: vec![rat(50), rat(80), rat(40), rat(60), rat(90)],
            max: rat(90),
        };
        assert_eq!(non_mono.max, rat(90));
        // First ARC reaching 60 is 11 (value 80), even though ARC 12 dips below 60.
        assert_eq!(non_mono.first_qualifying_arc(&rat(60)), Some(11));
        assert_eq!(non_mono.first_qualifying_arc(&rat(85)), Some(14));
        assert_eq!(non_mono.first_qualifying_arc(&rat(91)), None);

        // Rival ties at index 0 (50 == 50) and is strictly greater elsewhere, with smaller buff:
        // must NOT dominate because index 0 ties on bleed and loses on AR buff.
        let tied_low_buff = BleedArcTable {
            lo: 10,
            values: vec![rat(50), rat(85), rat(45), rat(65), rat(95)],
            max: rat(95),
        };
        assert!(!tied_low_buff.dominates(&non_mono, &rat(0), &rat(5)));
        // Same table WITH strictly greater buff DOES dominate.
        assert!(tied_low_buff.dominates(&non_mono, &rat(6), &rat(5)));
        // Same table WITH equal buff does NOT strictly dominate (preserves tie-breaking).
        assert!(!tied_low_buff.dominates(&non_mono, &rat(5), &rat(5)));

        // Strictly greater at EVERY ARC index dominates regardless of buff.
        let strictly_higher_all = BleedArcTable {
            lo: 10,
            values: vec![rat(51), rat(81), rat(41), rat(61), rat(91)],
            max: rat(91),
        };
        assert!(strictly_higher_all.dominates(&non_mono, &rat(0), &rat(100)));
    }

    #[test]
    fn fused_prepare_primary_allocations_detects_unique_vs_tied_rank_and_spend() {
        let data = load_embedded_game_profile(VANILLA_PROFILE_ID).expect("vanilla");
        // Unique winner: locked to single stat spend on Uchigatana with 1 free point into DEX.
        let mut unique_req = samurai_request(OptimizeObjective::MaxAr);
        unique_req.character_level = 10;
        unique_req.affinity = Some("Keen".to_string());
        let unique_plan = prepare_search(&unique_req, &data).expect("unique plan");
        let unique_group = &unique_plan.groups[0];
        let unique_prepared = &unique_plan.weapons[unique_group.prepared_idx];
        let unique_aow_idx = unique_plan.group_aow_indices(unique_group)[0] as usize;
        let mut progress = SerialSearchProgress::new(1, 0, |_| {}, || true);
        let primary = prepare_primary_allocations(
            &unique_group.search,
            &unique_group.search,
            &unique_req,
            unique_prepared,
            &unique_prepared.aow_choices[unique_aow_idx],
            unique_prepared.upgrades[0],
            &data,
            &mut progress,
            unique_group.prepared_idx,
            primary_effect_key(&unique_prepared.aow_choices[unique_aow_idx]),
            None,
        )
        .expect("unique primary");
        assert!(primary.exact_unique_combat.is_some());

        // Tied rank across spends: zero-scaling-gain BleedThenAr where multiple spends tie.
        let mut tied_req = samurai_request(OptimizeObjective::BleedThenAr);
        tied_req.character_level = 10;
        tied_req.affinity = Some("Standard".to_string());
        let tied_plan = prepare_search(&tied_req, &data).expect("tied plan");
        let tied_group = &tied_plan.groups[0];
        let tied_prepared = &tied_plan.weapons[tied_group.prepared_idx];
        let tied_aow_idx = tied_plan.group_aow_indices(tied_group)[0] as usize;
        let mut progress = SerialSearchProgress::new(1, 0, |_| {}, || true);
        let tied_primary = prepare_primary_allocations(
            &tied_group.search,
            &tied_group.search,
            &tied_req,
            tied_prepared,
            &tied_prepared.aow_choices[tied_aow_idx],
            tied_prepared.upgrades[0],
            &data,
            &mut progress,
            tied_group.prepared_idx,
            primary_effect_key(&tied_prepared.aow_choices[tied_aow_idx]),
            None,
        )
        .expect("tied primary");
        // Verify `exact_unique_combat` matches exact uniqueness semantics via brute check.
        let mut best_key = None;
        let mut best_count = 0_usize;
        let mut combat = tied_group.search.mins;
        tied_group.search.visit(&mut combat, |c| {
            let eval = evaluate_objective_allocation(
                *c,
                &tied_req,
                tied_prepared,
                &tied_prepared.aow_choices[tied_aow_idx],
                tied_prepared.upgrades[0],
                None,
                &data,
            )
            .expect("eval");
            let pair = (eval.key.score, eval.key.ar_total);
            match &best_key {
                None => {
                    best_key = Some(pair);
                    best_count = 1;
                }
                Some(best) if pair > *best => {
                    best_key = Some(pair);
                    best_count = 1;
                }
                Some(best) if pair == *best => best_count += 1,
                _ => {}
            }
            true
        });
        assert_eq!(tied_primary.exact_unique_combat.is_some(), best_count == 1);

        // Synthetic tied-rank vs tied-spend check on `exact_unique_primary_allocation`.
        let mut search = tied_group.search;
        search.active = [true, true, false, false, false];
        search.mins = [10, 10, 10, 10, 10];
        search.maxs = [12, 12, 12, 12, 12];
        search.remaining_free = 2;
        let unique_additions = DpAdditions::from(std::array::from_fn(|i| {
            if i == 0 || i == 1 {
                StatAdditions::Mask(vec![0b001, 0b010, 0b100])
            } else {
                StatAdditions::Empty
            }
        }));
        let tied_spend_ranks = vec![Some(5), Some(5), Some(3)];
        let mut progress = SerialSearchProgress::new(1, 0, |_| {}, || true);
        assert_eq!(
            exact_unique_primary_allocation(
                &search,
                &mut progress,
                &tied_spend_ranks,
                &unique_additions
            )
            .expect("tied spend"),
            None
        );
    }

    #[test]
    fn single_schedule_plan_matches_dual_schedule() {
        let data = load_embedded_game_profile(VANILLA_PROFILE_ID).expect("vanilla");
        let request = samurai_request(OptimizeObjective::MaxAr);
        let baseline_plan = prepare_search(&request, &data).expect("prepare");
        let baseline = score_prepared_erased(&baseline_plan, 0, &|| true, &mut |_| {}, None, None)
            .expect("baseline score");

        let mut serial_only = prepare_search(&request, &data).expect("prepare serial-only");
        serial_only.fine_work_units.clear();
        let serial_out = score_prepared_erased(&serial_only, 0, &|| true, &mut |_| {}, None, None)
            .expect("serial-only score");
        assert_eq!(serial_out.len(), baseline.len());
        for (got, want) in serial_out.iter().zip(&baseline) {
            assert_eq!(got.key, want.key);
            assert_eq!(got.stats, want.stats);
            assert_eq!(got.aow_idx, want.aow_idx);
        }

        let mut fine_only = prepare_search(&request, &data).expect("prepare fine-only");
        fine_only.serial_work_units.clear();
        let fine_out = score_prepared_erased(&fine_only, 0, &|| true, &mut |_| {}, None, None)
            .expect("fine-only score");
        assert_eq!(fine_out.len(), baseline.len());
        for (got, want) in fine_out.iter().zip(&baseline) {
            assert_eq!(got.key, want.key);
            assert_eq!(got.stats, want.stats);
            assert_eq!(got.aow_idx, want.aow_idx);
        }
    }
}
