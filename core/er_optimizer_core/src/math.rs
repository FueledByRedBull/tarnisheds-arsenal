use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use num_traits::Zero;

use crate::error::SearchError;
use crate::model::{
    Aow, AowActionResult, AowAttackRow, AowEffect, AowEffectRole, AowHitResult, AowRouteAssignment,
    AowRouteResult, AttackElementCorrectExt, COMBAT_STAT_COUNT, DAMAGE_TYPE_COUNT, DamageBreakdown,
    DamageType, GameData, STAT_ARC, STAT_DEX, STAT_FAI, STAT_INT, STAT_STR, StaminaCostMode, Stats,
    StatusBuildup, StatusCorrectionFlags, Weapon,
};

pub(crate) mod correction;
pub(crate) mod exact;
pub(crate) mod exact_value;
use correction::{Correction, Record};
use exact_value::ExactRational;

/// f32 scheduling estimate only (see `estimate_ar`); never rank or prune with it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScalingContribution {
    pub scaling: f32,
    pub scaling_mult: f32,
    pub curve_mult: f32,
    pub contributes: bool,
}

pub fn effective_str(str_stat: u8, two_handing: bool, disable_two_hand_bonus: bool) -> u16 {
    if two_handing && !disable_two_hand_bonus {
        (u16::from(str_stat) * 3) / 2
    } else {
        u16::from(str_stat)
    }
}

pub const SCADUTREE_MAX_LEVEL: u8 = 20;
pub const SCADUTREE_ATTACK_MULTIPLIERS: [f32; 21] = [
    1.00, 1.10, 1.20, 1.25, 1.30, 1.35, 1.425, 1.50, 1.55, 1.60, 1.65, 1.75, 1.85, 1.875, 1.90,
    1.925, 1.95, 1.975, 2.00, 2.025, 2.05,
];

/// Callers validate the level first (`validate_profile_capabilities`, the request DTO).
pub fn scadutree_attack_multiplier(dlc_scaling: bool, scadutree_level: u8) -> f32 {
    debug_assert!(scadutree_level <= SCADUTREE_MAX_LEVEL);
    if !dlc_scaling {
        return 1.0;
    }
    SCADUTREE_ATTACK_MULTIPLIERS[usize::from(scadutree_level.min(SCADUTREE_MAX_LEVEL))]
}

pub fn meets_requirements(weapon: &Weapon, effective_str: u16, stats: &Stats) -> bool {
    effective_str >= u16::from(weapon.requirements[STAT_STR])
        && stats.dex >= weapon.requirements[STAT_DEX]
        && stats.int >= weapon.requirements[STAT_INT]
        && stats.fai >= weapon.requirements[STAT_FAI]
        && stats.arc >= weapon.requirements[STAT_ARC]
}

fn build_contributions(
    correction: &Correction<'_>,
    curve_mults: &[f32; COMBAT_STAT_COUNT],
    damage_idx: usize,
) -> [ScalingContribution; COMBAT_STAT_COUNT] {
    std::array::from_fn(|stat_idx| {
        let scaling = correction.ar_scaling_f32(stat_idx, damage_idx);
        ScalingContribution {
            scaling: scaling.unwrap_or(0.0),
            scaling_mult: correction.reinforce.scaling_mult[stat_idx],
            curve_mult: curve_mults[stat_idx],
            contributes: scaling.is_some(),
        }
    })
}

pub(crate) fn calculate_ar_for_type(
    actual_base: f32,
    contributions: &[ScalingContribution; COMBAT_STAT_COUNT],
) -> f32 {
    let bonus: f32 = contributions
        .iter()
        .filter(|contribution| contribution.contributes)
        .map(|contribution| {
            contribution.scaling * contribution.scaling_mult * contribution.curve_mult
        })
        .sum();
    actual_base * (1.0 + bonus)
}

pub(crate) fn stat_values_for_scaling(
    stats: &Stats,
    effective_str_value: u16,
    two_hand_disabled: bool,
) -> [u16; COMBAT_STAT_COUNT] {
    [
        if two_hand_disabled {
            u16::from(stats.str)
        } else {
            effective_str_value
        },
        u16::from(stats.dex),
        u16::from(stats.int),
        u16::from(stats.fai),
        u16::from(stats.arc),
    ]
}

pub fn calculate_ar(
    weapon: &Weapon,
    upgrade: u8,
    stats: &Stats,
    effective_str_value: u16,
    data: &GameData,
) -> Result<DamageBreakdown, String> {
    use num_traits::ToPrimitive;
    let values = exact::exact_ar(weapon, upgrade, stats, effective_str_value, data)?;
    let values = values.map(|value| value.to_f32().filter(|value| value.is_finite()));
    let [
        Some(physical),
        Some(magic),
        Some(fire),
        Some(lightning),
        Some(holy),
    ] = values
    else {
        return Err("AR is outside the display range".to_string());
    };
    Ok(DamageBreakdown {
        physical,
        magic,
        fire,
        lightning,
        holy,
    })
}

// Approximation used only to schedule work; never rank or prune results with it.
pub(crate) fn estimate_ar(
    weapon: &Weapon,
    upgrade: u8,
    stats: &Stats,
    effective_str_value: u16,
    data: &GameData,
) -> Result<DamageBreakdown, String> {
    let correction = Correction::resolve(weapon, upgrade, data)?;
    let reinforce = correction.reinforce;

    let stat_values =
        stat_values_for_scaling(stats, effective_str_value, weapon.disable_two_hand_bonus);
    let mut breakdown = DamageBreakdown::default();
    for damage_type in DamageType::ALL {
        let damage_idx = damage_type.as_index();
        let actual_base = weapon.base[damage_idx] * reinforce.damage_mult[damage_idx];
        if actual_base <= 0.0 {
            continue;
        }

        let curve_id = weapon.damage_curve_ids[damage_idx];
        let curve_mults = [
            data.calc_curve_value(curve_id, stat_values[STAT_STR])
                .ok_or_else(|| format!("missing curve_id={curve_id} for {damage_type}"))?,
            data.calc_curve_value(curve_id, stat_values[STAT_DEX])
                .ok_or_else(|| format!("missing curve_id={curve_id} for {damage_type}"))?,
            data.calc_curve_value(curve_id, stat_values[STAT_INT])
                .ok_or_else(|| format!("missing curve_id={curve_id} for {damage_type}"))?,
            data.calc_curve_value(curve_id, stat_values[STAT_FAI])
                .ok_or_else(|| format!("missing curve_id={curve_id} for {damage_type}"))?,
            data.calc_curve_value(curve_id, stat_values[STAT_ARC])
                .ok_or_else(|| format!("missing curve_id={curve_id} for {damage_type}"))?,
        ];
        let contributions = build_contributions(&correction, &curve_mults, damage_idx);
        let value = calculate_ar_for_type(actual_base, &contributions);
        match damage_type {
            DamageType::Physical => breakdown.physical = value,
            DamageType::Magic => breakdown.magic = value,
            DamageType::Fire => breakdown.fire = value,
            DamageType::Lightning => breakdown.lightning = value,
            DamageType::Holy => breakdown.holy = value,
        }
    }
    Ok(breakdown)
}

/// Fast incremental 5-probe best AR estimator for work-unit scheduling.
/// Uses precomputed `aec_idx` / `has_aec_ext` and `CalcCurveMeta::dense_f32` when available,
/// falling back cleanly to `estimate_ar` otherwise.
#[allow(clippy::too_many_arguments)]
pub(crate) fn estimate_ar_best_probe(
    weapon: &Weapon,
    upgrade: u8,
    mins: [u8; COMBAT_STAT_COUNT],
    maxs: [u8; COMBAT_STAT_COUNT],
    remaining_free: u16,
    two_handing: bool,
    physical_only: bool,
    aec_idx: usize,
    has_aec_ext: bool,
    data: &GameData,
) -> Result<f32, String> {
    if !has_aec_ext
        && let Some(reinforce) = data.reinforce_level(weapon.reinforce_type, upgrade)
        && let Some((id, plain)) = data.attack_element_correct.get(aec_idx)
        && *id == weapon.attack_element_correct_id
    {
        let record = correction::Record::Plain(plain);
        let eff_2h = two_handing && !weapon.disable_two_hand_bonus;
        let max_damage_idx = if physical_only { 1 } else { DAMAGE_TYPE_COUNT };
        let mut bases = [0.0_f32; DAMAGE_TYPE_COUNT];
        let mut bonus_at_min = [0.0_f32; DAMAGE_TYPE_COUNT];
        let mut coeffs = [[0.0_f32; COMBAT_STAT_COUNT]; DAMAGE_TYPE_COUNT];
        let mut min_terms = [[0.0_f32; COMBAT_STAT_COUNT]; DAMAGE_TYPE_COUNT];
        let mut dense_curves: [Option<&[f32]>; DAMAGE_TYPE_COUNT] = [None; DAMAGE_TYPE_COUNT];
        let mut fast_ok = true;

        let raw_min_str = u16::from(mins[STAT_STR]);
        let min_str = if eff_2h {
            effective_str(mins[STAT_STR], true, false)
        } else {
            raw_min_str
        };
        let min_vals = [
            min_str,
            u16::from(mins[STAT_DEX]),
            u16::from(mins[STAT_INT]),
            u16::from(mins[STAT_FAI]),
            u16::from(mins[STAT_ARC]),
        ];

        for damage_idx in 0..max_damage_idx {
            let actual_base = weapon.base[damage_idx] * reinforce.damage_mult[damage_idx];
            if actual_base <= 0.0 {
                continue;
            }
            let curve_id = weapon.damage_curve_ids[damage_idx];
            let Some(dense) = data.calc_curve_dense_f32(curve_id) else {
                fast_ok = false;
                break;
            };
            let mut sum = 0.0_f32;
            for stat_idx in 0..COMBAT_STAT_COUNT {
                if !record.scales(stat_idx, damage_idx) {
                    continue;
                }
                let Some(&curve_val) = dense.get(usize::from(min_vals[stat_idx])) else {
                    fast_ok = false;
                    break;
                };
                let c = record.ar_scaling(weapon.scaling[stat_idx], stat_idx, damage_idx)
                    * reinforce.scaling_mult[stat_idx];
                let t = c * curve_val;
                coeffs[damage_idx][stat_idx] = c;
                min_terms[damage_idx][stat_idx] = t;
                sum += t;
            }
            if !fast_ok {
                break;
            }
            bases[damage_idx] = actual_base;
            bonus_at_min[damage_idx] = sum;
            dense_curves[damage_idx] = Some(dense.as_ref());
        }

        if fast_ok {
            let mut best = 0.0_f32;
            for probe_stat in 0..COMBAT_STAT_COUNT {
                let add = u16::from(maxs[probe_stat] - mins[probe_stat]).min(remaining_free);
                let probed_raw = mins[probe_stat] + add as u8;
                let probed_val = if probe_stat == STAT_STR && eff_2h {
                    effective_str(probed_raw, true, false)
                } else {
                    u16::from(probed_raw)
                };
                let mut total = 0.0_f32;
                for damage_idx in 0..max_damage_idx {
                    let actual_base = bases[damage_idx];
                    if actual_base <= 0.0 {
                        continue;
                    }
                    let bonus = if let Some(dense) = dense_curves[damage_idx] {
                        let c = coeffs[damage_idx][probe_stat];
                        if c == 0.0 || probed_val == min_vals[probe_stat] {
                            bonus_at_min[damage_idx]
                        } else if let Some(&curve_val) = dense.get(usize::from(probed_val)) {
                            bonus_at_min[damage_idx] - min_terms[damage_idx][probe_stat]
                                + c * curve_val
                        } else {
                            fast_ok = false;
                            break;
                        }
                    } else {
                        bonus_at_min[damage_idx]
                    };
                    total += actual_base * (1.0 + bonus);
                }
                if !fast_ok {
                    break;
                }
                best = best.max(total);
            }
            if fast_ok {
                return Ok(best);
            }
        }
    }

    let mut best = 0.0_f32;
    for stat in 0..COMBAT_STAT_COUNT {
        let mut combat = mins;
        combat[stat] += u16::from(maxs[stat] - combat[stat]).min(remaining_free) as u8;
        let stats = Stats {
            vig: 0,
            mnd: 0,
            end: 0,
            str: combat[STAT_STR],
            dex: combat[STAT_DEX],
            int: combat[STAT_INT],
            fai: combat[STAT_FAI],
            arc: combat[STAT_ARC],
        };
        let eff_str = effective_str(stats.str, two_handing, weapon.disable_two_hand_bonus);
        let ar = estimate_ar(weapon, upgrade, &stats, eff_str, data)?;
        let score = if physical_only {
            ar.physical
        } else {
            ar.total()
        };
        best = best.max(score);
    }
    Ok(best)
}

#[cfg(test)]
pub(crate) fn calculate_skill_damage_for_type(
    weapon: &Weapon,
    attack_row: &AowAttackRow,
    upgrade: u8,
    stats: &Stats,
    effective_str_value: u16,
    damage_type: DamageType,
    data: &GameData,
) -> Result<f32, String> {
    use num_traits::ToPrimitive;
    exact::exact_skill_damage_for_type(
        weapon,
        attack_row,
        upgrade,
        stats,
        effective_str_value,
        damage_type,
        data,
    )?
    .to_f32()
    .filter(|value| value.is_finite())
    .ok_or_else(|| "skill damage is outside the display range".to_string())
}

#[derive(Debug)]
struct PendingRoute {
    label: String,
    priority: u16,
    actions: BTreeMap<(u16, String), AowActionResult>,
    total_damage: [ExactRational; DAMAGE_TYPE_COUNT],
    first_hit_damage: ExactRational,
    first_hit_key: Option<(u16, u16, u16)>,
}

#[derive(Clone, Debug)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct ScalarAowRoute<'a> {
    pub route_id: String,
    pub route_priority: u16,
    hits: Vec<ScalarAowHit<'a>>,
}

impl ScalarAowRoute<'_> {
    /// The correction records the route's hits name for themselves.
    fn overrides<'d>(
        &self,
        data: &'d GameData,
    ) -> impl Iterator<Item = &'d AttackElementCorrectExt> {
        self.hits.iter().filter_map(|hit| {
            hit.row
                .overwrite_attack_element_correct_id
                .and_then(|id| data.attack_element_ext(id))
        })
    }

    pub(crate) fn is_additive(&self, data: &GameData) -> bool {
        self.overrides(data).all(correction::is_additive)
    }

    /// Whether every influence-corrected component has positive influence on each stat it
    /// scales with. Each contribution then stays above -1, so `1 + bonus` stays positive.
    /// Additive routes qualify (their influence is 1).
    #[cfg(test)]
    pub(crate) fn has_positive_corrections(&self, data: &GameData) -> bool {
        self.overrides(data).all(correction::has_positive_influence)
    }

    /// Active stats that share an influence-corrected damage type in some hit. That
    /// correction's minimum couples them; every other active stat stays separable.
    pub(crate) fn coupled_stats(
        &self,
        data: &GameData,
        active: [bool; COMBAT_STAT_COUNT],
    ) -> [bool; COMBAT_STAT_COUNT] {
        let mut coupled = [false; COMBAT_STAT_COUNT];
        for ext in self.overrides(data) {
            let record = Record::Ext(ext);
            for damage in 0..DAMAGE_TYPE_COUNT {
                let shared: [bool; COMBAT_STAT_COUNT] =
                    std::array::from_fn(|stat| active[stat] && record.scales(stat, damage));
                if shared.iter().filter(|&&stat| stat).count() > 1 && !record.is_additive(damage) {
                    for (coupled, shared) in coupled.iter_mut().zip(shared) {
                        *coupled |= shared;
                    }
                }
            }
        }
        coupled
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ScalarAowHit<'a> {
    pub(crate) row: &'a AowAttackRow,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) action_order: u16,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) hit_order: u16,
    pub(crate) buff_active: bool,
    pub(crate) buff_attack_power: [f32; DAMAGE_TYPE_COUNT],
}

#[cfg(test)]
impl<'a> ScalarAowRoute<'a> {
    pub(crate) fn test_hits(
        &self,
    ) -> Vec<(&'a AowAttackRow, u16, u16, bool, [f32; DAMAGE_TYPE_COUNT])> {
        self.hits
            .iter()
            .map(|hit| {
                (
                    hit.row,
                    hit.action_order,
                    hit.hit_order,
                    hit.buff_active,
                    hit.buff_attack_power,
                )
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RouteHandling {
    Any,
    OneHanded,
    TwoHanded,
}

impl RouteHandling {
    pub(crate) fn from_route_id(route_id: &str) -> Self {
        match route_id.split('_').next() {
            Some("1h") => Self::OneHanded,
            Some("2h") => Self::TwoHanded,
            _ => Self::Any,
        }
    }

    pub(crate) fn matches(self, two_handing: bool) -> bool {
        match self {
            Self::Any => true,
            Self::OneHanded => !two_handing,
            Self::TwoHanded => two_handing,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct CompiledScalarHit {
    pub(crate) row_idx: u16,
    pub(crate) action_order: u16,
    pub(crate) hit_order: u16,
    pub(crate) buff_active: bool,
    pub(crate) buff_attack_power: [f32; DAMAGE_TYPE_COUNT],
}

#[derive(Clone, Debug)]
pub(crate) struct CompiledScalarRoute {
    pub(crate) route_id: Arc<str>,
    pub(crate) route_priority: u16,
    pub(crate) handling: RouteHandling,
    pub(crate) hits: Box<[CompiledScalarHit]>,
}

impl CompiledScalarRoute {
    fn overrides<'d>(
        &self,
        source_rows: &[AowAttackRow],
        data: &'d GameData,
    ) -> impl Iterator<Item = &'d AttackElementCorrectExt> {
        self.hits.iter().filter_map(|hit| {
            source_rows[usize::from(hit.row_idx)]
                .overwrite_attack_element_correct_id
                .and_then(|id| data.attack_element_ext(id))
        })
    }

    pub(crate) fn is_additive(&self, source_rows: &[AowAttackRow], data: &GameData) -> bool {
        self.overrides(source_rows, data)
            .all(correction::is_additive)
    }

    pub(crate) fn has_positive_corrections(
        &self,
        source_rows: &[AowAttackRow],
        data: &GameData,
    ) -> bool {
        self.overrides(source_rows, data)
            .all(correction::has_positive_influence)
    }

    pub(crate) fn coupled_stats(
        &self,
        source_rows: &[AowAttackRow],
        data: &GameData,
        active: [bool; COMBAT_STAT_COUNT],
    ) -> [bool; COMBAT_STAT_COUNT] {
        let mut coupled = [false; COMBAT_STAT_COUNT];
        for ext in self.overrides(source_rows, data) {
            let record = Record::Ext(ext);
            for damage in 0..DAMAGE_TYPE_COUNT {
                let shared: [bool; COMBAT_STAT_COUNT] =
                    std::array::from_fn(|stat| active[stat] && record.scales(stat, damage));
                if shared.iter().filter(|&&stat| stat).count() > 1 && !record.is_additive(damage) {
                    for (coupled, shared) in coupled.iter_mut().zip(shared) {
                        *coupled |= shared;
                    }
                }
            }
        }
        coupled
    }

    #[inline]
    pub(crate) fn view<'r, 'd>(
        &'r self,
        source_rows: &'d [AowAttackRow],
    ) -> ScalarRouteRef<'r, 'd> {
        ScalarRouteRef::Compiled {
            route: self,
            source_rows,
        }
    }
}

/// Borrowed zero-allocation view over either a `ScalarAowRoute` or a `CompiledScalarRoute`
/// paired with its backing `source_rows` slice.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ScalarRouteRef<'r, 'd> {
    Legacy(&'r ScalarAowRoute<'d>),
    Compiled {
        route: &'r CompiledScalarRoute,
        source_rows: &'d [AowAttackRow],
    },
}

impl<'r, 'd> From<&'r ScalarAowRoute<'d>> for ScalarRouteRef<'r, 'd> {
    #[inline]
    fn from(route: &'r ScalarAowRoute<'d>) -> Self {
        Self::Legacy(route)
    }
}

impl<'r, 'd> ScalarRouteRef<'r, 'd> {
    #[cfg(test)]
    #[inline]
    pub(crate) fn route_id(self) -> &'r str {
        match self {
            Self::Legacy(route) => route.route_id.as_str(),
            Self::Compiled { route, .. } => &route.route_id,
        }
    }

    #[inline]
    pub(crate) fn route_id_arc(self) -> Arc<str> {
        match self {
            Self::Legacy(route) => Arc::from(route.route_id.as_str()),
            Self::Compiled { route, .. } => Arc::clone(&route.route_id),
        }
    }

    #[inline]
    pub(crate) fn len(self) -> usize {
        match self {
            Self::Legacy(route) => route.hits.len(),
            Self::Compiled { route, .. } => route.hits.len(),
        }
    }

    #[inline]
    pub(crate) fn is_empty(self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub(crate) fn iter_hits(self) -> ScalarHitIter<'r, 'd> {
        match self {
            Self::Legacy(route) => ScalarHitIter::Legacy(route.hits.iter()),
            Self::Compiled { route, source_rows } => ScalarHitIter::Compiled {
                hits: route.hits.iter(),
                source_rows,
            },
        }
    }

    pub(crate) fn is_additive(self, data: &GameData) -> bool {
        match self {
            Self::Legacy(route) => route.is_additive(data),
            Self::Compiled { route, source_rows } => route.is_additive(source_rows, data),
        }
    }

    pub(crate) fn coupled_stats(
        self,
        data: &GameData,
        active: [bool; COMBAT_STAT_COUNT],
    ) -> [bool; COMBAT_STAT_COUNT] {
        match self {
            Self::Legacy(route) => route.coupled_stats(data, active),
            Self::Compiled { route, source_rows } => route.coupled_stats(source_rows, data, active),
        }
    }
}

pub(crate) enum ScalarHitIter<'r, 'd> {
    Legacy(std::slice::Iter<'r, ScalarAowHit<'d>>),
    Compiled {
        hits: std::slice::Iter<'r, CompiledScalarHit>,
        source_rows: &'d [AowAttackRow],
    },
}

impl<'d> Iterator for ScalarHitIter<'_, 'd> {
    type Item = ScalarAowHit<'d>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Legacy(iter) => iter.next().copied(),
            Self::Compiled { hits, source_rows } => hits.next().map(|hit| ScalarAowHit {
                row: &source_rows[usize::from(hit.row_idx)],
                action_order: hit.action_order,
                hit_order: hit.hit_order,
                buff_active: hit.buff_active,
                buff_attack_power: hit.buff_attack_power,
            }),
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            Self::Legacy(iter) => iter.size_hint(),
            Self::Compiled { hits, .. } => hits.size_hint(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
#[cfg(test)]
pub(crate) struct ScalarAowRouteMetric {
    pub first_hit_damage: f32,
    pub full_sequence_damage: f32,
}

type BuffActivationOrders = HashMap<(String, u16), u16>;

/// The Ashes these rows name. Rows of a weapon's own skill carry ids outside `data.aows`,
/// have no Ash buffs and get no entry; Ash ids are unique, which the loader checks.
fn aows_by_id<'a>(attack_rows: &[&AowAttackRow], data: &'a GameData) -> HashMap<u16, &'a Aow> {
    attack_rows
        .iter()
        .filter_map(|row| {
            let aow = data.aows.iter().find(|aow| aow.aow_id == row.aow_id)?;
            Some((row.aow_id, aow))
        })
        .collect()
}

/// Earliest buff-activation action per (route, Ash); later actions on that route carry the
/// buff. Scored and displayed routes both use this so their buff timing cannot drift.
fn buff_activation_orders(
    attack_rows: &[&AowAttackRow],
    data: &GameData,
    aows_by_id: &HashMap<u16, &Aow>,
    should_continue: &mut impl FnMut() -> bool,
) -> Result<BuffActivationOrders, SearchError> {
    let mut activation_orders = BuffActivationOrders::new();
    for row in attack_rows.iter().filter(|row| !row.is_lacking_fp) {
        if !should_continue() {
            return Err(SearchError::Cancelled);
        }
        let Some(activation_action_id) = aows_by_id
            .get(&row.aow_id)
            .and_then(|aow| aow.buff_activation_action_id.as_deref())
        else {
            continue;
        };
        for assignment in data.aow_route_assignments(row.aow_id, row.sheet_row) {
            if !should_continue() {
                return Err(SearchError::Cancelled);
            }
            if assignment.action_id == activation_action_id {
                activation_orders
                    .entry((assignment.route_id.clone(), row.aow_id))
                    .and_modify(|order| *order = (*order).min(assignment.action_order))
                    .or_insert(assignment.action_order);
            }
        }
    }
    Ok(activation_orders)
}

fn buff_active(
    activation_orders: &BuffActivationOrders,
    row: &AowAttackRow,
    assignment: &AowRouteAssignment,
) -> bool {
    activation_orders
        .get(&(assignment.route_id.clone(), row.aow_id))
        .is_some_and(|activation_order| assignment.action_order > *activation_order)
}

/// A row may lack route assignments only when it neither deals damage nor carries a
/// supported per-hit route effect.
fn route_assignments<'a>(
    row: &AowAttackRow,
    effects: &[AowEffect],
    data: &'a GameData,
) -> Result<&'a [AowRouteAssignment], String> {
    let assignments = data.aow_route_assignments(row.aow_id, row.sheet_row);
    let has_route_effect = effects.iter().any(|effect| {
        effect.is_supported
            && matches!(
                effect.role,
                AowEffectRole::PerHitStatus
                    | AowEffectRole::PerHitAttackPower
                    | AowEffectRole::ReplacementOrChained
            )
    });
    if assignments.is_empty() && (row.is_damaging() || has_route_effect) {
        return Err(format!(
            "missing AoW route assignment for skill={} sheet_row={}",
            row.aow_id, row.sheet_row
        ));
    }
    Ok(assignments)
}

/// Supported per-hit attack-power effects have no scalar route model yet.
pub(crate) fn has_unmodeled_attack_power(row: &AowAttackRow, data: &GameData) -> bool {
    data.aow_effects(row.aow_id, row.sheet_row)
        .iter()
        .any(|effect| {
            effect.is_supported && matches!(effect.role, AowEffectRole::PerHitAttackPower)
        })
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn prepare_scalar_aow_routes<'a>(
    attack_rows: &[&'a AowAttackRow],
    data: &'a GameData,
) -> Result<Option<Vec<ScalarAowRoute<'a>>>, SearchError> {
    let aows_by_id = aows_by_id(attack_rows, data);
    let activation_orders = buff_activation_orders(attack_rows, data, &aows_by_id, &mut || true)?;

    let mut routes = HashMap::<String, ScalarAowRoute<'a>>::new();
    for row in attack_rows.iter().filter(|row| !row.is_lacking_fp) {
        if has_unmodeled_attack_power(row, data) {
            return Ok(None);
        }
        let effects = data.aow_effects(row.aow_id, row.sheet_row);
        let assignments = route_assignments(row, effects, data)?;
        if assignments.is_empty() || !row.is_damaging() {
            continue;
        }
        let buff_attack_power = aows_by_id
            .get(&row.aow_id)
            .map_or([0.0; DAMAGE_TYPE_COUNT], |aow| aow.buff_attack_power);
        for assignment in assignments.iter().flat_map(|assignment| {
            std::iter::repeat_n(assignment, usize::from(assignment.hit_count))
        }) {
            let buff_active = buff_active(&activation_orders, row, assignment);
            routes
                .entry(assignment.route_id.clone())
                .or_insert_with(|| ScalarAowRoute {
                    route_id: assignment.route_id.clone(),
                    route_priority: assignment.route_priority,
                    hits: Vec::new(),
                })
                .hits
                .push(ScalarAowHit {
                    row,
                    action_order: assignment.action_order,
                    hit_order: assignment.hit_order,
                    buff_active,
                    buff_attack_power,
                });
        }
    }

    let mut routes = routes.into_values().collect::<Vec<_>>();
    for route in &mut routes {
        route
            .hits
            .sort_by_key(|hit| (hit.action_order, hit.hit_order, hit.row.sheet_row));
    }
    routes.sort_by(|left, right| {
        left.route_priority
            .cmp(&right.route_priority)
            .then_with(|| left.route_id.cmp(&right.route_id))
    });
    Ok(Some(routes))
}

/// Compiles scalar routes using compact `u16` indices into the caller's source row slice.
/// Produces the exact same route ordering, handling classification, hit ordering, and buff
/// activation state as `prepare_scalar_aow_routes`.
pub(crate) fn compile_scalar_aow_routes(
    data: &GameData,
    rows: &[&AowAttackRow],
    row_indices: &[u16],
) -> Result<Option<Box<[CompiledScalarRoute]>>, SearchError> {
    assert_eq!(rows.len(), row_indices.len());
    let aows_by_id = aows_by_id(rows, data);
    let activation_orders = buff_activation_orders(rows, data, &aows_by_id, &mut || true)?;

    let mut routes = HashMap::<String, (u16, Vec<(CompiledScalarHit, u16)>)>::new();
    for (&row, &row_idx) in rows.iter().zip(row_indices.iter()) {
        if row.is_lacking_fp {
            continue;
        }
        if has_unmodeled_attack_power(row, data) {
            return Ok(None);
        }
        let effects = data.aow_effects(row.aow_id, row.sheet_row);
        let assignments = route_assignments(row, effects, data)?;
        if assignments.is_empty() || !row.is_damaging() {
            continue;
        }
        let buff_attack_power = aows_by_id
            .get(&row.aow_id)
            .map_or([0.0; DAMAGE_TYPE_COUNT], |aow| aow.buff_attack_power);
        for assignment in assignments.iter().flat_map(|assignment| {
            std::iter::repeat_n(assignment, usize::from(assignment.hit_count))
        }) {
            let buff_active = buff_active(&activation_orders, row, assignment);
            routes
                .entry(assignment.route_id.clone())
                .or_insert_with(|| (assignment.route_priority, Vec::new()))
                .1
                .push((
                    CompiledScalarHit {
                        row_idx,
                        action_order: assignment.action_order,
                        hit_order: assignment.hit_order,
                        buff_active,
                        buff_attack_power,
                    },
                    row.sheet_row,
                ));
        }
    }

    let mut compiled: Vec<CompiledScalarRoute> = routes
        .into_iter()
        .map(|(route_id, (route_priority, mut hits))| {
            hits.sort_by_key(|&(hit, sheet_row)| (hit.action_order, hit.hit_order, sheet_row));
            let handling = RouteHandling::from_route_id(&route_id);
            CompiledScalarRoute {
                route_id: Arc::from(route_id),
                route_priority,
                handling,
                hits: hits.into_iter().map(|(hit, _)| hit).collect(),
            }
        })
        .collect();
    compiled.sort_by(|left, right| {
        left.route_priority
            .cmp(&right.route_priority)
            .then_with(|| left.route_id.cmp(&right.route_id))
    });
    Ok(Some(compiled.into_boxed_slice()))
}

#[cfg(test)]
pub(crate) fn evaluate_scalar_aow_route(
    route: &ScalarAowRoute<'_>,
    weapon: &Weapon,
    upgrade: u8,
    stats: &Stats,
    effective_str_value: u16,
    damage_multiplier: f32,
    data: &GameData,
) -> Result<ScalarAowRouteMetric, String> {
    let mut metric = ScalarAowRouteMetric::default();
    for hit in &route.hits {
        let mut damage = 0.0;
        for damage_type in DamageType::ALL {
            damage += calculate_skill_damage_for_type(
                weapon,
                hit.row,
                upgrade,
                stats,
                effective_str_value,
                damage_type,
                data,
            )?;
            if hit.buff_active {
                damage += hit.buff_attack_power[damage_type.as_index()]
                    * (hit.row.weapon_buff_mv / 100.0);
            }
        }
        damage *= damage_multiplier;
        if metric.first_hit_damage <= 0.0 && damage > 0.0 {
            metric.first_hit_damage = damage;
        }
        metric.full_sequence_damage += damage;
    }
    Ok(metric)
}

#[cfg(test)]
pub(crate) fn calculate_aow_routes(
    weapon: &Weapon,
    attack_rows: &[&AowAttackRow],
    upgrade: u8,
    stats: &Stats,
    effective_str_value: u16,
    data: &GameData,
) -> Result<Vec<AowRouteResult>, SearchError> {
    calculate_aow_routes_scaled_with_cancel(
        weapon,
        attack_rows,
        upgrade,
        stats,
        effective_str_value,
        1.0,
        data,
        None,
        &mut || true,
    )
}

fn format_unmodeled_effect_warning(effect: &AowEffect) -> String {
    let name = effect.effect_name.trim();
    if name.is_empty() {
        format!(
            "effect {} is not modeled: {}",
            effect.effect_id, effect.reason
        )
    } else {
        format!(
            "effect {} ({name}) is not modeled: {}",
            effect.effect_id, effect.reason
        )
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn calculate_aow_routes_scaled_with_cancel(
    weapon: &Weapon,
    attack_rows: &[&AowAttackRow],
    upgrade: u8,
    stats: &Stats,
    effective_str_value: u16,
    damage_multiplier: f32,
    data: &GameData,
    selected_route: Option<&str>,
    should_continue: &mut impl FnMut() -> bool,
) -> Result<Vec<AowRouteResult>, SearchError> {
    if !should_continue() {
        return Err(SearchError::Cancelled);
    }
    let damage_multiplier = exact::rational(damage_multiplier, "damage multiplier")?;
    let weapon_status = calculate_status_buildup(weapon, upgrade, stats, data)?;
    let aows_by_id = aows_by_id(attack_rows, data);
    let activation_orders =
        buff_activation_orders(attack_rows, data, &aows_by_id, should_continue)?;
    // Ordered so the first failing route (if any) is reported deterministically.
    let mut pending: BTreeMap<String, PendingRoute> = BTreeMap::new();

    for row in attack_rows.iter().filter(|row| !row.is_lacking_fp) {
        if !should_continue() {
            return Err(SearchError::Cancelled);
        }
        let effects = data.aow_effects(row.aow_id, row.sheet_row).to_vec();
        let assignments = route_assignments(row, &effects, data)?;
        if assignments.is_empty() {
            continue;
        }

        let mut damage = std::array::from_fn(|_| ExactRational::zero());
        if row.is_damaging() {
            for damage_type in DamageType::ALL {
                damage[damage_type.as_index()] = exact::exact_skill_damage_for_type(
                    weapon,
                    row,
                    upgrade,
                    stats,
                    effective_str_value,
                    damage_type,
                    data,
                )?;
            }
        }
        let mut per_hit_status = StatusBuildup::default();
        let mut warnings = data
            .aow_effects(row.aow_id, 0)
            .iter()
            .filter(|effect| !effect.is_supported && effect.is_canonical == Some(true))
            .map(|effect| effect.reason.clone())
            .collect::<Vec<_>>();
        warnings.sort();
        warnings.dedup();
        for effect in &effects {
            if !should_continue() {
                return Err(SearchError::Cancelled);
            }
            if !effect.is_supported {
                warnings.push(format_unmodeled_effect_warning(effect));
                continue;
            }
            match effect.role {
                AowEffectRole::PerHitStatus => {
                    let use_correction = effect.uses_status_correction;
                    let flags = StatusCorrectionFlags {
                        bleed: (effect.status_buildup.bleed > 0.0).then_some(use_correction),
                        frost: (effect.status_buildup.frost > 0.0).then_some(use_correction),
                        poison: (effect.status_buildup.poison > 0.0).then_some(use_correction),
                        scarlet_rot: (effect.status_buildup.scarlet_rot > 0.0)
                            .then_some(use_correction),
                        sleep: (effect.status_buildup.sleep > 0.0).then_some(use_correction),
                        madness: (effect.status_buildup.madness > 0.0).then_some(use_correction),
                        death: (effect.status_buildup.death > 0.0).then_some(use_correction),
                    };
                    per_hit_status = per_hit_status.combined_with(truncate_status_buildup(
                        scale_status_additions(
                            effect.status_buildup,
                            flags,
                            weapon,
                            upgrade,
                            stats,
                            data,
                        )?,
                    ));
                }
                AowEffectRole::PerHitAttackPower => {
                    return Err(format!(
                        "supported per-hit attack-power effect is not implemented: skill={} sheet_row={} effect={}",
                        row.aow_id, row.sheet_row, effect.effect_id
                    )
                    .into());
                }
                _ => {}
            }
        }
        let stamina_cost = match row.stamina_cost_mode {
            StaminaCostMode::WeaponScaled => row.stamina_cost * weapon.stamina_consumption_rate,
            StaminaCostMode::Precalculated => row.stamina_cost,
        };

        for assignment in assignments.iter().flat_map(|assignment| {
            std::iter::repeat_n(assignment, usize::from(assignment.hit_count))
        }) {
            if !should_continue() {
                return Err(SearchError::Cancelled);
            }
            let aow = aows_by_id.get(&row.aow_id).copied();
            let buff_active = buff_active(&activation_orders, row, assignment);
            let mut hit_damage = damage.clone();
            let mut hit_status = weapon_status;
            if buff_active && let Some(aow) = aow {
                if row.is_damaging() {
                    for damage_type in DamageType::ALL {
                        hit_damage[damage_type.as_index()] += exact::exact_buff_damage(
                            aow.buff_attack_power[damage_type.as_index()],
                            row.weapon_buff_mv,
                        )?;
                    }
                }
                hit_status =
                    apply_aow_status_buffs(hit_status, weapon, upgrade, stats, data, Some(aow))?;
            }
            for value in &mut hit_damage {
                *value *= &damage_multiplier;
            }
            let projected_damage = exact::project_damage(&hit_damage)?;
            let hit_total = exact::sum_components(&hit_damage);
            hit_status = hit_status
                .scale(row.status_mv / 100.0)
                .combined_with(per_hit_status);
            let route = pending
                .entry(assignment.route_id.clone())
                .or_insert_with(|| PendingRoute {
                    label: assignment.route_label.clone(),
                    priority: assignment.route_priority,
                    actions: BTreeMap::new(),
                    total_damage: std::array::from_fn(|_| ExactRational::zero()),
                    first_hit_damage: ExactRational::zero(),
                    first_hit_key: None,
                });
            for (total, value) in route.total_damage.iter_mut().zip(hit_damage.iter()) {
                *total += value;
            }
            let hit_key = (assignment.action_order, assignment.hit_order, row.sheet_row);
            if hit_total > ExactRational::zero()
                && route
                    .first_hit_key
                    .is_none_or(|first_hit_key| hit_key < first_hit_key)
            {
                route.first_hit_damage = hit_total;
                route.first_hit_key = Some(hit_key);
            }
            // Keep shared validation and exact accumulators for every route,
            // but build detailed records only for the selected route.
            if selected_route.is_some_and(|selected| selected != assignment.route_id) {
                continue;
            }
            let action = route
                .actions
                .entry((assignment.action_order, assignment.action_id.clone()))
                .or_insert_with(|| AowActionResult {
                    action_id: assignment.action_id.clone(),
                    action_order: assignment.action_order,
                    stamina_cost: 0.0,
                    hits: Vec::new(),
                });
            action.stamina_cost = action.stamina_cost.max(stamina_cost);
            action.hits.push(AowHitResult {
                sheet_row: row.sheet_row,
                hit_order: assignment.hit_order,
                raw_name: row.raw_name.clone(),
                damage: projected_damage,
                poise_damage: weapon.base_poise * row.poise_mv / 100.0 + row.poise_base,
                status_buildup: hit_status,
                physical_attack_attribute: row.resolved_physical_attribute(weapon),
                buff_active,
                effects: effects.clone(),
                warnings: warnings.clone(),
            });
        }
    }

    let mut routes = Vec::with_capacity(selected_route.map_or(pending.len(), |_| 1));
    for (route_id, pending) in pending {
        if !should_continue() {
            return Err(SearchError::Cancelled);
        }
        let mut actions = pending.actions.into_values().collect::<Vec<_>>();
        for action in &mut actions {
            if !should_continue() {
                return Err(SearchError::Cancelled);
            }
            action
                .hits
                .sort_by_key(|hit| (hit.hit_order, hit.sheet_row));
            // Repeated source contacts share a motion row; give displayed hits
            // distinct ordered identities without multiplying the action cost.
            for (index, hit) in action.hits.iter_mut().enumerate() {
                hit.hit_order =
                    u16::try_from(index).map_err(|_| "too many hits in AoW action".to_string())?;
            }
        }
        let mut total_poise_damage = 0.0_f32;
        let mut total_status_buildup = StatusBuildup::default();
        let mut total_stamina_cost = 0.0_f32;
        for action in &actions {
            total_stamina_cost += action.stamina_cost;
            for hit in &action.hits {
                if !should_continue() {
                    return Err(SearchError::Cancelled);
                }
                total_poise_damage += hit.poise_damage;
                total_status_buildup = total_status_buildup.combined_with(hit.status_buildup);
            }
        }
        let total_damage = exact::project_damage(&pending.total_damage)?;
        let first_hit_damage = exact::project(&pending.first_hit_damage)?;
        // Unselected route totals still project so filtering cannot hide
        // a failure that the all-routes evaluation would report.
        if selected_route.is_some_and(|selected| selected != route_id) {
            continue;
        }
        routes.push(AowRouteResult {
            route_id,
            route_label: pending.label,
            route_priority: pending.priority,
            buff_activation_action_id: actions.first().and_then(|action| {
                action.hits.first().and_then(|hit| {
                    attack_rows
                        .iter()
                        .find(|row| row.sheet_row == hit.sheet_row)
                        .and_then(|row| aows_by_id.get(&row.aow_id))
                        .and_then(|aow| aow.buff_activation_action_id.clone())
                })
            }),
            actions,
            first_hit_damage,
            total_damage,
            total_poise_damage,
            total_status_buildup,
            total_stamina_cost,
        });
    }
    routes.sort_by(|left, right| {
        left.route_priority
            .cmp(&right.route_priority)
            .then_with(|| left.route_id.cmp(&right.route_id))
    });
    if !should_continue() {
        return Err(SearchError::Cancelled);
    }
    Ok(routes)
}

/// Vanilla's Occult Fingerprint Shield loses Madness despite its passive params. TClark's 1.17
/// reference documents the same game exception in buildData.ts.
const VANILLA_NO_MADNESS_WEAPON_ID: u32 = 32_131_200;

pub fn calculate_status_buildup(
    weapon: &Weapon,
    upgrade: u8,
    stats: &Stats,
    data: &GameData,
) -> Result<StatusBuildup, String> {
    let mut base = data.weapon_passive(weapon.weapon_id);
    if let Some(overlay) = data.weapon_passive_overlay(weapon.weapon_id, upgrade) {
        base = merge_status_effect_source(base, overlay);
    }
    if data.profile_id == crate::data::VANILLA_PROFILE_ID
        && weapon.weapon_id == VANILLA_NO_MADNESS_WEAPON_ID
    {
        base.buildup.madness = 0.0;
    }
    if base.buildup.bleed <= 0.0
        && base.buildup.frost <= 0.0
        && base.buildup.poison <= 0.0
        && base.buildup.scarlet_rot <= 0.0
        && base.buildup.sleep <= 0.0
        && base.buildup.madness <= 0.0
        && base.buildup.death <= 0.0
    {
        return Ok(base.buildup);
    }

    let mut result = truncate_status_buildup(scale_status_additions(
        base.buildup,
        base.correction_flags,
        weapon,
        upgrade,
        stats,
        data,
    )?);
    result.bleed = calculate_bleed_buildup(weapon, upgrade, stats, data)?;
    Ok(result)
}

pub fn calculate_bleed_buildup(
    weapon: &Weapon,
    upgrade: u8,
    stats: &Stats,
    data: &GameData,
) -> Result<f32, String> {
    use num_traits::ToPrimitive;
    exact::exact_bleed(weapon, upgrade, stats, data, None)?
        .to_f32()
        .filter(|value| value.is_finite())
        .ok_or_else(|| "bleed buildup is outside the display range".to_string())
}

pub fn apply_aow_status_buffs(
    mut buildup: StatusBuildup,
    weapon: &Weapon,
    upgrade: u8,
    stats: &Stats,
    data: &GameData,
    aow: Option<&crate::model::Aow>,
) -> Result<StatusBuildup, String> {
    let Some(aow) = aow else {
        return Ok(buildup);
    };
    buildup = buildup.with_aow_additions(Some(aow));

    let scaling = aow.scaling_status_add;
    if scaling.bleed <= 0.0
        && scaling.frost <= 0.0
        && scaling.poison <= 0.0
        && scaling.scarlet_rot <= 0.0
        && scaling.sleep <= 0.0
        && scaling.madness <= 0.0
        && scaling.death <= 0.0
    {
        return Ok(buildup);
    }

    buildup = buildup.combined_with(scale_status_additions(
        scaling,
        aow.scaling_status_flags,
        weapon,
        upgrade,
        stats,
        data,
    )?);
    Ok(truncate_status_buildup(buildup))
}

pub fn apply_aow_bleed_buffs(
    mut bleed: f32,
    weapon: &Weapon,
    upgrade: u8,
    stats: &Stats,
    data: &GameData,
    aow: Option<&crate::model::Aow>,
) -> Result<f32, String> {
    let Some(aow) = aow else {
        return Ok(bleed);
    };
    bleed += aow.bleed_buildup_add;
    let scaling = aow.scaling_status_add;
    let has_scaling = scaling.bleed > 0.0
        || scaling.frost > 0.0
        || scaling.poison > 0.0
        || scaling.scarlet_rot > 0.0
        || scaling.sleep > 0.0
        || scaling.madness > 0.0
        || scaling.death > 0.0;
    if scaling.bleed > 0.0 {
        if !data.rules.status_buildup_scales {
            bleed += scaling.bleed;
        } else {
            let reinforce = exact::reinforce_level(weapon, upgrade, data)?;
            bleed += scale_status_value(
                scaling.bleed,
                STAT_ARC,
                stats.arc,
                weapon.status_curve_ids.blood,
                aow.scaling_status_flags.bleed,
                weapon,
                reinforce,
                data,
            )?;
        }
    }
    Ok(if has_scaling { bleed.floor() } else { bleed })
}

fn scale_status_additions(
    buildup: StatusBuildup,
    flags: StatusCorrectionFlags,
    weapon: &Weapon,
    upgrade: u8,
    stats: &Stats,
    data: &GameData,
) -> Result<StatusBuildup, String> {
    if !data.rules.status_buildup_scales {
        return Ok(buildup);
    }
    let reinforce = exact::reinforce_level(weapon, upgrade, data)?;
    let scale =
        |value: f32, stat_idx: usize, stat_value: u8, curve_id: usize, flag: Option<bool>| {
            scale_status_value(
                value, stat_idx, stat_value, curve_id, flag, weapon, reinforce, data,
            )
        };
    // Only poison, bleed, sleep and madness have attribute-scaling curves.
    Ok(StatusBuildup {
        bleed: scale(
            buildup.bleed,
            STAT_ARC,
            stats.arc,
            weapon.status_curve_ids.blood,
            flags.bleed,
        )?,
        frost: buildup.frost,
        poison: scale(
            buildup.poison,
            STAT_ARC,
            stats.arc,
            weapon.status_curve_ids.poison,
            flags.poison,
        )?,
        scarlet_rot: buildup.scarlet_rot,
        sleep: scale(
            buildup.sleep,
            STAT_ARC,
            stats.arc,
            weapon.status_curve_ids.sleep,
            flags.sleep,
        )?,
        madness: scale(
            buildup.madness,
            STAT_ARC,
            stats.arc,
            weapon.status_curve_ids.madness,
            flags.madness,
        )?,
        death: buildup.death,
    })
}

#[allow(clippy::too_many_arguments)]
fn scale_status_value(
    value: f32,
    stat_idx: usize,
    stat_value: u8,
    curve_id: usize,
    flag: Option<bool>,
    weapon: &Weapon,
    reinforce: &crate::model::ReinforceLevel,
    data: &GameData,
) -> Result<f32, String> {
    if value <= 0.0 || weapon.scaling[stat_idx] <= 0.0 || !uses_status_correction(flag) {
        return Ok(value);
    }
    let curve_mult = data
        .calc_curve_value(curve_id, u16::from(stat_value))
        .ok_or_else(|| format!("missing curve_id={curve_id} for status scaling"))?;
    Ok(value * (1.0 + weapon.scaling[stat_idx] * reinforce.scaling_mult[stat_idx] * curve_mult))
}

fn truncate_status_buildup(buildup: StatusBuildup) -> StatusBuildup {
    StatusBuildup {
        bleed: buildup.bleed.floor(),
        frost: buildup.frost.floor(),
        poison: buildup.poison.floor(),
        scarlet_rot: buildup.scarlet_rot.floor(),
        sleep: buildup.sleep.floor(),
        madness: buildup.madness.floor(),
        death: buildup.death.floor(),
    }
}

/// A status value without an explicit correction flag scales with the stat.
pub(crate) fn uses_status_correction(flag: Option<bool>) -> bool {
    flag.unwrap_or(true)
}

fn merge_status_effect_source(
    mut base: crate::model::StatusEffectSource,
    overlay: crate::model::StatusEffectSource,
) -> crate::model::StatusEffectSource {
    merge_status_value(
        &mut base.buildup.bleed,
        &mut base.correction_flags.bleed,
        overlay.buildup.bleed,
        overlay.correction_flags.bleed,
    );
    merge_status_value(
        &mut base.buildup.frost,
        &mut base.correction_flags.frost,
        overlay.buildup.frost,
        overlay.correction_flags.frost,
    );
    merge_status_value(
        &mut base.buildup.poison,
        &mut base.correction_flags.poison,
        overlay.buildup.poison,
        overlay.correction_flags.poison,
    );
    merge_status_value(
        &mut base.buildup.scarlet_rot,
        &mut base.correction_flags.scarlet_rot,
        overlay.buildup.scarlet_rot,
        overlay.correction_flags.scarlet_rot,
    );
    merge_status_value(
        &mut base.buildup.sleep,
        &mut base.correction_flags.sleep,
        overlay.buildup.sleep,
        overlay.correction_flags.sleep,
    );
    merge_status_value(
        &mut base.buildup.madness,
        &mut base.correction_flags.madness,
        overlay.buildup.madness,
        overlay.correction_flags.madness,
    );
    merge_status_value(
        &mut base.buildup.death,
        &mut base.correction_flags.death,
        overlay.buildup.death,
        overlay.correction_flags.death,
    );
    base
}

/// A positive overlay value replaces the base value and, when present, its correction flag.
pub(crate) fn merge_status_value(
    base_value: &mut f32,
    base_flag: &mut Option<bool>,
    overlay_value: f32,
    overlay_flag: Option<bool>,
) {
    if overlay_value > 0.0 {
        *base_value = overlay_value;
        if overlay_flag.is_some() {
            *base_flag = overlay_flag;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartingClass {
    pub name: Cow<'static, str>,
    pub base_level: u16,
    pub base_total: u16,
    pub base_stats: Stats,
}

pub const CUSTOM_STATS_CLASS_NAME: &str = "Custom stats";

pub fn custom_stats_class() -> StartingClass {
    StartingClass {
        name: Cow::Borrowed(CUSTOM_STATS_CLASS_NAME),
        base_level: 0,
        base_total: 0,
        base_stats: Stats {
            vig: 0,
            mnd: 0,
            end: 0,
            str: 0,
            dex: 0,
            int: 0,
            fai: 0,
            arc: 0,
        },
    }
}

pub const STARTING_CLASSES: [StartingClass; 12] = [
    StartingClass {
        name: Cow::Borrowed("Vagabond"),
        base_level: 9,
        base_total: 88,
        base_stats: Stats {
            vig: 15,
            mnd: 10,
            end: 11,
            str: 14,
            dex: 13,
            int: 9,
            fai: 9,
            arc: 7,
        },
    },
    StartingClass {
        name: Cow::Borrowed("Warrior"),
        base_level: 8,
        base_total: 87,
        base_stats: Stats {
            vig: 11,
            mnd: 12,
            end: 11,
            str: 10,
            dex: 16,
            int: 10,
            fai: 8,
            arc: 9,
        },
    },
    StartingClass {
        name: Cow::Borrowed("Hero"),
        base_level: 7,
        base_total: 86,
        base_stats: Stats {
            vig: 14,
            mnd: 9,
            end: 12,
            str: 16,
            dex: 9,
            int: 7,
            fai: 8,
            arc: 11,
        },
    },
    StartingClass {
        name: Cow::Borrowed("Bandit"),
        base_level: 5,
        base_total: 84,
        base_stats: Stats {
            vig: 10,
            mnd: 11,
            end: 10,
            str: 9,
            dex: 13,
            int: 9,
            fai: 8,
            arc: 14,
        },
    },
    StartingClass {
        name: Cow::Borrowed("Astrologer"),
        base_level: 6,
        base_total: 85,
        base_stats: Stats {
            vig: 9,
            mnd: 15,
            end: 9,
            str: 8,
            dex: 12,
            int: 16,
            fai: 7,
            arc: 9,
        },
    },
    StartingClass {
        name: Cow::Borrowed("Prophet"),
        base_level: 7,
        base_total: 86,
        base_stats: Stats {
            vig: 10,
            mnd: 14,
            end: 8,
            str: 11,
            dex: 10,
            int: 7,
            fai: 16,
            arc: 10,
        },
    },
    StartingClass {
        name: Cow::Borrowed("Samurai"),
        base_level: 9,
        base_total: 88,
        base_stats: Stats {
            vig: 12,
            mnd: 11,
            end: 13,
            str: 12,
            dex: 15,
            int: 9,
            fai: 8,
            arc: 8,
        },
    },
    StartingClass {
        name: Cow::Borrowed("Prisoner"),
        base_level: 9,
        base_total: 88,
        base_stats: Stats {
            vig: 11,
            mnd: 12,
            end: 11,
            str: 11,
            dex: 14,
            int: 14,
            fai: 6,
            arc: 9,
        },
    },
    StartingClass {
        name: Cow::Borrowed("Confessor"),
        base_level: 10,
        base_total: 89,
        base_stats: Stats {
            vig: 10,
            mnd: 13,
            end: 10,
            str: 12,
            dex: 12,
            int: 9,
            fai: 14,
            arc: 9,
        },
    },
    StartingClass {
        name: Cow::Borrowed("Wretch"),
        base_level: 1,
        base_total: 80,
        base_stats: Stats {
            vig: 10,
            mnd: 10,
            end: 10,
            str: 10,
            dex: 10,
            int: 10,
            fai: 10,
            arc: 10,
        },
    },
    StartingClass {
        name: Cow::Borrowed("Idus Knight"),
        base_level: 7,
        base_total: 86,
        base_stats: Stats {
            vig: 10,
            mnd: 12,
            end: 11,
            str: 13,
            dex: 15,
            int: 8,
            fai: 11,
            arc: 6,
        },
    },
    StartingClass {
        name: Cow::Borrowed("Heavy Knight"),
        base_level: 10,
        base_total: 89,
        base_stats: Stats {
            vig: 14,
            mnd: 8,
            end: 17,
            str: 15,
            dex: 11,
            int: 7,
            fai: 8,
            arc: 9,
        },
    },
];

/// Vanilla's built-in classes; profile-specific lookups use `GameData::class_by_name`.
pub fn class_by_name(name: &str) -> Option<StartingClass> {
    if name.eq_ignore_ascii_case(CUSTOM_STATS_CLASS_NAME) {
        return Some(custom_stats_class());
    }
    STARTING_CLASSES
        .iter()
        .find(|class_info| class_info.name.eq_ignore_ascii_case(name))
        .cloned()
}

pub fn compute_free_points(
    class_info: &StartingClass,
    character_level: u16,
    current_stats: &Stats,
) -> Result<u16, String> {
    let base = class_info.base_stats;
    let floor_ok = current_stats.vig >= base.vig
        && current_stats.mnd >= base.mnd
        && current_stats.end >= base.end
        && current_stats.str >= base.str
        && current_stats.dex >= base.dex
        && current_stats.int >= base.int
        && current_stats.fai >= base.fai
        && current_stats.arc >= base.arc;
    if !floor_ok {
        return Err("current stats are below class minimums".to_string());
    }

    let total_stat_points = i32::from(class_info.base_total)
        + (i32::from(character_level) - i32::from(class_info.base_level));
    let current_sum = i32::from(current_stats.sum_all_8());
    let free = total_stat_points - current_sum;

    if free < 0 {
        return Err("current stats exceed level budget".to_string());
    }
    u16::try_from(free).map_err(|_| format!("free stat points {free} exceed {}", u16::MAX))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::{calculate_ar, data::load_game_data};

    use super::*;

    fn find_weapon<'a>(data: &'a GameData, name: &str, affinity: &str) -> &'a Weapon {
        data.weapons
            .iter()
            .find(|weapon| weapon.name == name && weapon.affinity == affinity)
            .unwrap_or_else(|| panic!("weapon not found: {name} | {affinity}"))
    }

    #[test]
    fn scadutree_matches_regulation_117_outgoing_damage() {
        // Vanilla SpEffect 20000100..20000120: atkEnemyDmgCorrectRate_Physics.
        // All ten Enemy/Player elemental fields agree in the source regulation.
        let expected = [
            1.0, 1.1, 1.2, 1.25, 1.3, 1.35, 1.425, 1.5, 1.55, 1.6, 1.65, 1.75, 1.85, 1.875, 1.9,
            1.925, 1.95, 1.975, 2.0, 2.025, 2.05,
        ];
        for (level, multiplier) in expected.into_iter().enumerate() {
            assert_eq!(scadutree_attack_multiplier(true, level as u8), multiplier);
            assert_eq!(scadutree_attack_multiplier(false, level as u8), 1.0);
        }
    }

    #[test]
    fn custom_stats_class_is_neutral_and_has_no_budget_floor() {
        let class = class_by_name(CUSTOM_STATS_CLASS_NAME).expect("custom stats class");
        assert_eq!(class.base_level, 0);
        assert_eq!(class.base_total, 0);
        assert_eq!(class.base_stats.sum_all_8(), 0);
        let stats = Stats {
            vig: 1,
            mnd: 1,
            end: 1,
            str: 1,
            dex: 1,
            int: 1,
            fai: 1,
            arc: 1,
        };
        assert_eq!(compute_free_points(&class, 8, &stats), Ok(0));
    }

    #[test]
    fn glintblade_route_preserves_four_contacts_and_fixed_stance_damage() {
        let data = load_game_data(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/phase1"))
            .unwrap();
        let weapon = find_weapon(&data, "Longsword", "Standard");
        let stats = Stats {
            vig: 10,
            mnd: 10,
            end: 10,
            str: 20,
            dex: 30,
            int: 30,
            fai: 20,
            arc: 20,
        };
        let rows: Vec<_> = data.aow_attack_rows(200).iter().collect();
        let routes = calculate_aow_routes(weapon, &rows, 0, &stats, 20, &data).unwrap();
        let route = &routes[0];
        let blades: Vec<_> = route
            .actions
            .iter()
            .flat_map(|action| &action.hits)
            .filter(|hit| hit.sheet_row == 1224)
            .collect();
        // Bullet 2300 emits four blades; AtkParam 300200867 has atkSuperArmor=5.
        assert_eq!(blades.len(), 4);
        assert!(blades.iter().all(|hit| hit.poise_damage == 5.0));
        assert!((route.total_damage.total() - 449.89035).abs() < 0.001);
        assert!((route.first_hit_damage - 56.305275).abs() < 0.001);
        let scalar = prepare_scalar_aow_routes(&rows, &data).unwrap().unwrap();
        let metric =
            evaluate_scalar_aow_route(&scalar[0], weapon, 0, &stats, 20, 1.0, &data).unwrap();
        assert!((metric.full_sequence_damage - route.total_damage.total()).abs() < 0.001);
        assert!((metric.first_hit_damage - route.first_hit_damage).abs() < 0.001);
        for action in &route.actions {
            assert!(
                action
                    .hits
                    .windows(2)
                    .all(|pair| pair[0].hit_order < pair[1].hit_order)
            );
        }
    }

    #[test]
    fn data_matches_known_ar_cases() {
        let data_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("data")
            .join("phase1");
        let game_data = load_game_data(data_path).unwrap();

        let uchi = find_weapon(&game_data, "Uchigatana", "Keen");
        let uchi_stats = Stats {
            vig: 10,
            mnd: 10,
            end: 10,
            str: 11,
            dex: 40,
            int: 9,
            fai: 8,
            arc: 8,
        };
        let uchi_breakdown = calculate_ar(
            uchi,
            25,
            &uchi_stats,
            effective_str(uchi_stats.str, false, uchi.disable_two_hand_bonus),
            &game_data,
        )
        .unwrap();
        assert!((uchi_breakdown.total() - 475.983).abs() < 0.01);

        let lordsworn = find_weapon(&game_data, "Lordsworn's Greatsword", "Quality");
        let lordsworn_stats = Stats {
            vig: 10,
            mnd: 10,
            end: 10,
            str: 40,
            dex: 40,
            int: 9,
            fai: 9,
            arc: 7,
        };
        let lordsworn_breakdown = calculate_ar(
            lordsworn,
            25,
            &lordsworn_stats,
            effective_str(lordsworn_stats.str, false, lordsworn.disable_two_hand_bonus),
            &game_data,
        )
        .unwrap();
        assert!((lordsworn_breakdown.total() - 582.1702).abs() < 0.01);

        let reduvia = find_weapon(&game_data, "Reduvia", "Standard");
        let reduvia_stats = Stats {
            vig: 10,
            mnd: 10,
            end: 10,
            str: 5,
            dex: 13,
            int: 9,
            fai: 8,
            arc: 45,
        };
        let reduvia_breakdown = calculate_ar(
            reduvia,
            10,
            &reduvia_stats,
            effective_str(reduvia_stats.str, false, reduvia.disable_two_hand_bonus),
            &game_data,
        )
        .unwrap();
        assert!((reduvia_breakdown.total() - 343.6182).abs() < 0.01);

        let fire_uchi = find_weapon(&game_data, "Uchigatana", "Fire");
        let fire_uchi_stats = Stats {
            vig: 12,
            mnd: 11,
            end: 13,
            str: 48,
            dex: 15,
            int: 9,
            fai: 8,
            arc: 8,
        };
        let fire_uchi_breakdown = calculate_ar(
            fire_uchi,
            25,
            &fire_uchi_stats,
            effective_str(fire_uchi_stats.str, true, fire_uchi.disable_two_hand_bonus),
            &game_data,
        )
        .unwrap();
        assert!((fire_uchi_breakdown.total() - 652.8947).abs() < 0.02);
    }

    #[test]
    fn two_handed_strength_scales_beyond_stat_cap() {
        let data_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("data")
            .join("phase1");
        let game_data = load_game_data(data_path).unwrap();

        let giant_crusher = find_weapon(&game_data, "Giant-Crusher", "Heavy");
        let stats = Stats {
            vig: 60,
            mnd: 11,
            end: 20,
            str: 84,
            dex: 15,
            int: 9,
            fai: 8,
            arc: 8,
        };
        assert_eq!(
            effective_str(stats.str, true, giant_crusher.disable_two_hand_bonus),
            126
        );

        let breakdown = calculate_ar(
            giant_crusher,
            25,
            &stats,
            effective_str(stats.str, true, giant_crusher.disable_two_hand_bonus),
            &game_data,
        )
        .unwrap();
        assert!((breakdown.physical - 976.025).abs() < 0.02);

        let capped_stats = Stats { str: 99, ..stats };
        let capped_breakdown = calculate_ar(
            giant_crusher,
            25,
            &capped_stats,
            effective_str(capped_stats.str, true, giant_crusher.disable_two_hand_bonus),
            &game_data,
        )
        .unwrap();
        assert!(capped_breakdown.physical > breakdown.physical);
    }

    #[test]
    fn paired_weapons_do_not_gain_two_hand_bonus() {
        let data_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("data")
            .join("phase1");
        let game_data = load_game_data(data_path).unwrap();

        let iron_ball = find_weapon(&game_data, "Iron Ball", "Heavy");
        let stats = Stats {
            vig: 10,
            mnd: 10,
            end: 10,
            str: 68,
            dex: 15,
            int: 10,
            fai: 10,
            arc: 10,
        };
        let one_handed = calculate_ar(
            iron_ball,
            25,
            &stats,
            effective_str(stats.str, false, iron_ball.disable_two_hand_bonus),
            &game_data,
        )
        .unwrap();
        let two_handed = calculate_ar(
            iron_ball,
            25,
            &stats,
            effective_str(stats.str, true, iron_ball.disable_two_hand_bonus),
            &game_data,
        )
        .unwrap();
        assert!((one_handed.total() - 469.17657).abs() < 0.02);
        assert!((two_handed.total() - one_handed.total()).abs() < 0.001);
    }

    #[test]
    fn aow_damage_errors_when_override_attack_element_is_missing() {
        let data_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("data")
            .join("phase1");
        let mut game_data = load_game_data(data_path).unwrap();
        let weapon = find_weapon(&game_data, "Dagger", "Standard").clone();
        let damage_type = DamageType::Physical;
        let attack_row = game_data
            .aow_attack_rows
            .values()
            .flat_map(|rows| rows.iter())
            .find(|row| row.atk_id == 300_000_461)
            .expect("Storm Assault jump attack row")
            .clone();
        // Fixed-damage rows such as Carian Retaliation do not consult overrides.
        assert!(!attack_row.has_fixed_damage(&game_data.profile_id));
        assert!(attack_row.motion_values[damage_type.as_index()] > 0.0);
        let override_id = attack_row
            .overwrite_attack_element_correct_id
            .expect("missing override id");
        assert!(
            game_data
                .attack_element_correct_ext
                .remove(&override_id)
                .is_some()
        );
        let stats = Stats {
            vig: 10,
            mnd: 10,
            end: 10,
            str: 11,
            dex: 40,
            int: 9,
            fai: 8,
            arc: 8,
        };
        let err = calculate_skill_damage_for_type(
            &weapon,
            &attack_row,
            25,
            &stats,
            effective_str(stats.str, false, weapon.disable_two_hand_bonus),
            damage_type,
            &game_data,
        )
        .expect_err("expected missing override error");
        assert!(err.contains("missing attack_element_correct_ext_id"));
    }

    #[test]
    fn fixed_skill_attack_base_uses_reinforce_base_attack_multiplier() {
        let data_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("data")
            .join("phase1");
        let game_data = load_game_data(data_path).unwrap();
        let weapon = find_weapon(&game_data, "Dagger", "Standard");
        let kick = game_data
            .aow_attack_rows
            .values()
            .flat_map(|rows| rows.iter())
            .find(|row| row.raw_name == "Kick")
            .expect("Kick attack row");
        let stats = Stats {
            vig: 10,
            mnd: 10,
            end: 10,
            str: 10,
            dex: 10,
            int: 10,
            fai: 10,
            arc: 10,
        };

        let plus_zero = calculate_skill_damage_for_type(
            weapon,
            kick,
            0,
            &stats,
            10,
            DamageType::Physical,
            &game_data,
        )
        .unwrap();
        let plus_twenty_five = calculate_skill_damage_for_type(
            weapon,
            kick,
            25,
            &stats,
            10,
            DamageType::Physical,
            &game_data,
        )
        .unwrap();
        assert!((plus_zero - 30.0).abs() < 0.001);
        assert!((plus_twenty_five - 120.0).abs() < 0.001);

        let mut disabled = kick.clone();
        disabled.is_add_base_atk = false;
        disabled.is_arrow_attack = false;
        assert_eq!(
            calculate_skill_damage_for_type(
                weapon,
                &disabled,
                0,
                &stats,
                10,
                DamageType::Physical,
                &game_data,
            )
            .unwrap(),
            0.0
        );

        disabled.is_arrow_attack = true;
        assert!(
            (calculate_skill_damage_for_type(
                weapon,
                &disabled,
                0,
                &stats,
                10,
                DamageType::Physical,
                &game_data,
            )
            .unwrap()
                - 30.0)
                .abs()
                < 0.001
        );
    }

    #[test]
    fn adaptive_physical_attributes_resolve_from_weapon_data() {
        let data_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("data")
            .join("phase1");
        let game_data = load_game_data(data_path).unwrap();
        let dagger = find_weapon(&game_data, "Dagger", "Standard");
        let row = game_data
            .aow_attack_rows
            .values()
            .flat_map(|rows| rows.iter())
            .find(|row| {
                row.physical_attack_attribute
                    == crate::model::PhysicalAttackAttribute::AdaptiveSecondary
            })
            .expect("adaptive-secondary AoW row");
        assert_eq!(
            row.resolved_physical_attribute(dagger),
            crate::model::PhysicalAttackAttribute::Pierce
        );
    }

    #[test]
    fn unsupported_non_damaging_effect_does_not_require_a_route_assignment() {
        let data_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("data")
            .join("phase1");
        let game_data = load_game_data(data_path).unwrap();
        let weapon = find_weapon(&game_data, "Commander's Standard", "Standard");
        let rows = game_data
            .native_skill_attack_rows(weapon.weapon_id)
            .iter()
            .collect::<Vec<_>>();
        let stats = Stats {
            vig: 12,
            mnd: 11,
            end: 13,
            str: 24,
            dex: 14,
            int: 9,
            fai: 8,
            arc: 8,
        };

        let routes = calculate_aow_routes(
            weapon,
            &rows,
            10,
            &stats,
            effective_str(stats.str, true, weapon.disable_two_hand_bonus),
            &game_data,
        )
        .unwrap();

        assert!(routes.is_empty());
    }

    #[test]
    fn wild_strikes_routes_keep_finishers_exclusive_and_charge_stamina_per_action() {
        let data_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("data")
            .join("phase1");
        let game_data = load_game_data(data_path).unwrap();
        let weapon = find_weapon(&game_data, "Battle Axe", "Blood");
        let rows = game_data
            .aow_attack_rows(110)
            .iter()
            .filter(|row| row.variant_weapon_type == "Axe")
            .collect::<Vec<_>>();
        let stats = Stats {
            vig: 10,
            mnd: 10,
            end: 10,
            str: 30,
            dex: 30,
            int: 10,
            fai: 10,
            arc: 30,
        };
        let routes = calculate_aow_routes(weapon, &rows, 25, &stats, 30, &game_data).unwrap();
        assert_eq!(
            routes
                .iter()
                .map(|route| route.route_id.as_str())
                .collect::<Vec<_>>(),
            vec!["r1", "r2"]
        );
        assert!(routes.iter().all(|route| route.actions.len() == 3));

        let r1 = routes.iter().find(|route| route.route_id == "r1").unwrap();
        let r2 = routes.iter().find(|route| route.route_id == "r2").unwrap();
        assert!((r1.total_stamina_cost - 32.0 * weapon.stamina_consumption_rate).abs() < 0.001);
        assert!((r2.total_stamina_cost - 42.0 * weapon.stamina_consumption_rate).abs() < 0.001);

        let weapon_status = calculate_status_buildup(weapon, 25, &stats, &game_data).unwrap();
        assert!((r1.total_status_buildup.bleed - weapon_status.bleed * 4.0).abs() < 0.01);
        assert!((r2.total_status_buildup.bleed - weapon_status.bleed * 4.0).abs() < 0.01);

        let best_full = r1.total_damage.total().max(r2.total_damage.total());
        assert!(best_full < r1.total_damage.total() + r2.total_damage.total());
    }

    #[test]
    fn scaled_buff_route_matches_exact_full_sequence_score() -> Result<(), SearchError> {
        let data_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("data")
            .join("phase1");
        let mut game_data = load_game_data(data_path)?;
        let aow = game_data
            .aows
            .iter_mut()
            .find(|aow| aow.name == "Flame Skewer")
            .expect("Flame Skewer");
        aow.buff_activation_action_id = Some("activation".to_string());
        aow.buff_attack_power = [0.0, 0.0, 95.0, 0.0, 0.0];
        let row = game_data
            .aow_attack_rows
            .get_mut(&4140)
            .expect("Flame Skewer rows")
            .iter_mut()
            .find(|row| row.sheet_row == 1331)
            .expect("Flame Skewer follow-up row");
        row.weapon_buff_mv = 100.0;
        let weapon = find_weapon(&game_data, "Claymore", "Fire");

        let rows = game_data
            .aow_attack_rows(4140)
            .iter()
            .filter(|row| !row.is_lacking_fp && row.variant_weapon_type.is_empty())
            .collect::<Vec<_>>();
        let stats = Stats {
            vig: 40,
            mnd: 20,
            end: 30,
            str: 60,
            dex: 40,
            int: 20,
            fai: 20,
            arc: 20,
        };
        let effective_str_value = effective_str(stats.str, false, weapon.disable_two_hand_bonus);
        let base =
            calculate_aow_routes(weapon, &rows, 25, &stats, effective_str_value, &game_data)?
                .into_iter()
                .find(|route| route.route_id == "full")
                .expect("Flame Skewer route");
        let scaled = calculate_aow_routes_scaled_with_cancel(
            weapon,
            &rows,
            25,
            &stats,
            effective_str_value,
            2.05,
            &game_data,
            None,
            &mut || true,
        )?
        .into_iter()
        .find(|route| route.route_id == "full")
        .expect("scaled Flame Skewer route");
        assert!(
            scaled
                .actions
                .iter()
                .flat_map(|action| &action.hits)
                .any(|hit| hit.buff_active)
        );

        let scalar_route = prepare_scalar_aow_routes(&rows, &game_data)?
            .expect("scalar Flame Skewer route")
            .into_iter()
            .find(|route| route.route_id == "full")
            .expect("scalar Flame Skewer route");
        let scalar = evaluate_scalar_aow_route(
            &scalar_route,
            weapon,
            25,
            &stats,
            effective_str_value,
            2.05,
            &game_data,
        )?;
        assert!((scaled.total_damage.total() - scalar.full_sequence_damage).abs() < 0.001);
        assert!((scaled.first_hit_damage - scalar.first_hit_damage).abs() < 0.001);
        assert!((scaled.total_damage.total() - base.total_damage.total() * 2.05).abs() < 0.001);
        Ok(())
    }

    #[test]
    fn passive_status_buildup_scales_with_relevant_stat() {
        let data_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("data")
            .join("phase1");
        let game_data = load_game_data(data_path).unwrap();

        let star_fist_blood = find_weapon(&game_data, "Star Fist", "Blood");
        let blood_stats = Stats {
            vig: 10,
            mnd: 10,
            end: 10,
            str: 12,
            dex: 10,
            int: 10,
            fai: 10,
            arc: 68,
        };
        let blood_status =
            calculate_status_buildup(star_fist_blood, 25, &blood_stats, &game_data).unwrap();
        assert!(blood_status.bleed > 75.0);

        let star_fist_occult = find_weapon(&game_data, "Star Fist", "Occult");
        let occult_status =
            calculate_status_buildup(star_fist_occult, 25, &blood_stats, &game_data).unwrap();
        assert!(occult_status.bleed > 70.0);

        let star_fist_cold = find_weapon(&game_data, "Star Fist", "Cold");
        let cold_stats = Stats {
            int: 68,
            ..blood_stats
        };
        let cold_status =
            calculate_status_buildup(star_fist_cold, 25, &cold_stats, &game_data).unwrap();
        assert_eq!(cold_status.frost, 105.0);

        let antspur_occult = find_weapon(&game_data, "Antspur Rapier", "Occult");
        let antspur_status =
            calculate_status_buildup(antspur_occult, 25, &blood_stats, &game_data).unwrap();
        assert_eq!(antspur_status.scarlet_rot, 50.0);
        assert!(antspur_status.poison <= 0.0);
    }

    #[test]
    fn occult_fingerprint_madness_exception_is_vanilla_only() {
        let data_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/phase1");
        let mut data = load_game_data(data_path).unwrap();
        let occult = find_weapon(&data, "Fingerprint Stone Shield", "Occult").clone();
        let stats = Stats {
            vig: 10,
            mnd: 10,
            end: 10,
            str: 48,
            dex: 10,
            int: 10,
            fai: 10,
            arc: 99,
        };
        for upgrade in [0, 12, 25] {
            assert_eq!(
                calculate_status_buildup(&occult, upgrade, &stats, &data)
                    .unwrap()
                    .madness,
                0.0
            );
        }
        for affinity in ["Standard", "Blood", "Poison"] {
            let weapon = find_weapon(&data, "Fingerprint Stone Shield", affinity);
            assert!(
                calculate_status_buildup(weapon, 25, &stats, &data)
                    .unwrap()
                    .madness
                    > 0.0
            );
        }
        // A mod retaining the same row id must keep its own passive mechanics.
        data.profile_id = crate::data::CONVERGENCE_PROFILE_ID.into();
        assert!(
            calculate_status_buildup(&occult, 25, &stats, &data)
                .unwrap()
                .madness
                > 0.0
        );
    }

    #[test]
    fn frost_rot_and_death_buildup_do_not_gain_attribute_scaling() {
        let data_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/phase1");
        let data = load_game_data(data_path).unwrap();
        for (name, affinity, level, frost, rot) in [
            ("Bastard Sword", "Cold", 0, 80.0, 0.0),
            ("Bastard Sword", "Cold", 25, 127.0, 0.0),
            ("Poleblade of the Bud", "Standard", 0, 0.0, 55.0),
            ("Poleblade of the Bud", "Standard", 10, 0.0, 55.0),
        ] {
            let weapon = find_weapon(&data, name, affinity);
            for attribute in [10, 40, 99] {
                let stats = Stats {
                    vig: 10,
                    mnd: 10,
                    end: 10,
                    str: 20,
                    dex: 22,
                    int: attribute,
                    fai: 10,
                    arc: attribute,
                };
                let actual = calculate_status_buildup(weapon, level, &stats, &data).unwrap();
                assert_eq!(
                    (actual.frost, actual.scarlet_rot),
                    (frost, rot),
                    "{name} +{level}"
                );
                let added = StatusBuildup {
                    frost: 60.0,
                    scarlet_rot: 25.0,
                    death: 30.0,
                    ..StatusBuildup::default()
                };
                let flags = StatusCorrectionFlags {
                    frost: Some(true),
                    scarlet_rot: Some(true),
                    death: Some(true),
                    ..StatusCorrectionFlags::default()
                };
                let scaled =
                    scale_status_additions(added, flags, weapon, level, &stats, &data).unwrap();
                assert_eq!(
                    (scaled.frost, scaled.scarlet_rot, scaled.death),
                    (60.0, 25.0, 30.0)
                );
            }
        }
    }

    #[test]
    fn convergence_weapon_status_is_fixed_across_stats_and_upgrades() {
        let data_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("data")
            .join("profiles")
            .join("convergence");
        let game_data = load_game_data(data_path).unwrap();
        // The mod's default status curve is flat zero, so even arcane-scaling status
        // affinities gain nothing from Arcane, and player weapons have no upgrade
        // status offsets.
        assert!((0..=148).all(|value| game_data.calc_curve_value(28, value) == Some(0.0)));
        assert!(game_data.weapon_passive_overlays.is_empty());
        let low_stats = Stats {
            vig: 10,
            mnd: 10,
            end: 10,
            str: 15,
            dex: 15,
            int: 35,
            fai: 8,
            arc: 8,
        };
        let high_stats = Stats {
            int: 99,
            arc: 99,
            ..low_stats
        };
        let status = |buildup: StatusBuildup| {
            [
                buildup.bleed,
                buildup.frost,
                buildup.poison,
                buildup.scarlet_rot,
                buildup.sleep,
                buildup.madness,
                buildup.death,
            ]
        };

        for (name, affinity, expected) in [
            (
                "Galvanic Culling Blade [Twinblade]",
                "Standard",
                [0.0, 86.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            ),
            ("Reduvia", "Standard", [82.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            (
                "Scorpion's Stinger",
                "Standard",
                [0.0, 0.0, 0.0, 68.0, 0.0, 0.0, 0.0],
            ),
            ("Dagger", "Bloodflame", [68.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            ("Dagger", "Mystic", [0.0, 0.0, 0.0, 0.0, 79.0, 0.0, 0.0]),
        ] {
            let weapon = find_weapon(&game_data, name, affinity);
            let at_zero = calculate_status_buildup(weapon, 0, &low_stats, &game_data).unwrap();
            let at_fifteen = calculate_status_buildup(weapon, 15, &high_stats, &game_data).unwrap();
            assert_eq!(status(at_zero), expected, "{name} / {affinity}");
            assert_eq!(
                status(at_fifteen),
                expected,
                "{name} / {affinity} must not scale"
            );
        }
    }

    #[test]
    fn convergence_galvanic_plus_thirteen_matches_reference_ar() {
        let data_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("data")
            .join("profiles")
            .join("convergence");
        let game_data = load_game_data(data_path).unwrap();
        let weapon = find_weapon(&game_data, "Galvanic Culling Blade [Twinblade]", "Standard");
        let stats = Stats {
            vig: 10,
            mnd: 10,
            end: 10,
            str: 15,
            dex: 15,
            int: 35,
            fai: 8,
            arc: 77,
        };
        let ar = calculate_ar(weapon, 13, &stats, u16::from(stats.str), &game_data).unwrap();
        assert!((ar.lightning - 605.654).abs() < 0.01);
        assert!((ar.total() - 605.654).abs() < 0.01);
    }

    #[test]
    fn passive_status_overlays_apply_upgrade_growth() {
        let data_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("data")
            .join("phase1");
        let game_data = load_game_data(data_path).unwrap();

        let great_katana_blood = find_weapon(&game_data, "Great Katana", "Blood");
        let stats = Stats {
            vig: 10,
            mnd: 10,
            end: 10,
            str: 30,
            dex: 53,
            int: 9,
            fai: 8,
            arc: 8,
        };
        let plus_zero =
            calculate_status_buildup(great_katana_blood, 0, &stats, &game_data).unwrap();
        let plus_twenty_five =
            calculate_status_buildup(great_katana_blood, 25, &stats, &game_data).unwrap();
        assert!(plus_zero.bleed >= 69.0);
        assert_eq!(plus_twenty_five.bleed, 101.0);
        assert!(plus_twenty_five.bleed > plus_zero.bleed + 25.0);
    }

    #[test]
    fn unmodeled_effect_warning_omits_empty_name_parentheses() {
        let effect = |effect_id: u32, effect_name: &str, reason: &str| AowEffect {
            record_id: 1,
            aow_id: 100,
            sheet_row: 1,
            effect_id,
            effect_name: effect_name.to_string(),
            role: AowEffectRole::PerHitStatus,
            activation_action_id: String::new(),
            activation_timing: String::new(),
            is_canonical: Some(false),
            is_supported: false,
            reason: reason.to_string(),
            attack_power: [0.0; DAMAGE_TYPE_COUNT],
            status_buildup: StatusBuildup::default(),
            uses_status_correction: false,
        };

        assert_eq!(
            format_unmodeled_effect_warning(&effect(500, "", "unsupported trigger")),
            "effect 500 is not modeled: unsupported trigger"
        );
        assert_eq!(
            format_unmodeled_effect_warning(&effect(501, "   \t ", "unsupported trigger")),
            "effect 501 is not modeled: unsupported trigger"
        );
        assert_eq!(
            format_unmodeled_effect_warning(&effect(502, "Frostbite", "overlap")),
            "effect 502 (Frostbite) is not modeled: overlap"
        );
        assert_eq!(
            format_unmodeled_effect_warning(&effect(503, " Bleed Proc ", "conditional")),
            "effect 503 (Bleed Proc) is not modeled: conditional"
        );
    }

    #[test]
    fn convergence_godskin_peeler_and_persistent_buff_routes_resolve_cleanly() {
        use crate::data::{CONVERGENCE_PROFILE_ID, load_embedded_game_profile};

        let data = load_embedded_game_profile(CONVERGENCE_PROFILE_ID)
            .expect("Convergence embedded snapshot loads");
        let peeler = data
            .weapons
            .iter()
            .find(|weapon| weapon.weapon_id == 10_010_000)
            .expect("Convergence Godskin Peeler");
        let peeler_rows: Vec<&AowAttackRow> = data
            .native_skill_attack_rows(peeler.weapon_id)
            .iter()
            .collect();
        assert!(
            !peeler_rows.is_empty(),
            "Godskin Peeler has native skill rows"
        );
        let stats = Stats {
            vig: 40,
            mnd: 20,
            end: 25,
            str: 30,
            dex: 40,
            int: 10,
            fai: 30,
            arc: 10,
        };
        let routes = calculate_aow_routes(peeler, &peeler_rows, 10, &stats, 30, &data)
            .expect("Godskin Peeler routes calculate");
        assert!(!routes.is_empty(), "Godskin Peeler has evaluated routes");
        for route in &routes {
            let route_warnings: Vec<&str> = route
                .actions
                .iter()
                .flat_map(|action| action.hits.iter())
                .flat_map(|hit| hit.warnings.iter().map(String::as_str))
                .collect();
            assert!(
                route_warnings.is_empty(),
                "Godskin Peeler route {} should not carry false SpEffect warnings: {:?}",
                route.route_id,
                route_warnings
            );
            assert!(
                route
                    .actions
                    .iter()
                    .flat_map(|action| action.hits.iter())
                    .flat_map(|hit| hit.effects.iter())
                    .all(|effect| effect.is_supported),
                "Godskin Peeler route {} should have no unsupported effects",
                route.route_id
            );
        }

        // Genuinely unmodeled Poison Moth Flight (119) still warns, with a populated effect name
        // rather than empty `()`.
        let uchi = find_weapon(&data, "Uchigatana", "Standard");
        let pmf_rows: Vec<&AowAttackRow> = data
            .aow_attack_rows(119)
            .iter()
            .filter(|row| row.variant_weapon_type.is_empty())
            .collect();
        let pmf_routes = calculate_aow_routes(uchi, &pmf_rows, 10, &stats, 30, &data)
            .expect("Poison Moth Flight routes calculate");
        let pmf_warnings: Vec<&str> = pmf_routes
            .iter()
            .flat_map(|route| route.actions.iter())
            .flat_map(|action| action.hits.iter())
            .flat_map(|hit| hit.warnings.iter().map(String::as_str))
            .collect();
        assert!(
            !pmf_warnings.is_empty(),
            "Poison Moth Flight must remain flagged for its unmodeled conditional chain"
        );
        assert!(
            pmf_warnings.iter().all(|warning| !warning.contains("()")),
            "warnings must never contain empty parentheses: {pmf_warnings:?}"
        );

        // Convergence transferable persistent weapon buff Flaming Strike (214) activates on slot_10
        // (matching Vanilla's r2 activation), while Flame Arc (807) activates on slot_00 so its
        // slot_10 follow-up hits carry `buff_active == true`.
        let flaming_rows: Vec<&AowAttackRow> = data
            .aow_attack_rows(214)
            .iter()
            .filter(|row| row.variant_weapon_type.is_empty())
            .collect();
        let flaming_routes = calculate_aow_routes(uchi, &flaming_rows, 10, &stats, 30, &data)
            .expect("Flaming Strike routes calculate");
        assert!(
            flaming_routes
                .iter()
                .any(|route| route.buff_activation_action_id.as_deref() == Some("slot_10")),
            "Flaming Strike follow-up must record buff activation at slot_10"
        );

        let flame_arc_rows: Vec<&AowAttackRow> = data
            .aow_attack_rows(807)
            .iter()
            .filter(|row| row.variant_weapon_type.is_empty())
            .collect();
        let flame_arc_routes = calculate_aow_routes(uchi, &flame_arc_rows, 10, &stats, 30, &data)
            .expect("Flame Arc routes calculate");
        assert!(
            flame_arc_routes.iter().any(|route| {
                route.buff_activation_action_id.as_deref() == Some("slot_00")
                    && route
                        .actions
                        .iter()
                        .flat_map(|action| action.hits.iter())
                        .any(|hit| hit.buff_active)
            }),
            "Flame Arc follow-up hits must carry active weapon buff from slot_00"
        );
    }
}
