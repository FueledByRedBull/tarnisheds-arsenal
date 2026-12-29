use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use crate::clock::Instant;

use crate::math::exact::{
    RouteBoundCache, RouteUchHulls, ScaledBound, eval_route_uch_hulls, f32_world_multiplier_q24,
    fast_scalar_route_box_bound, project, project_damage, scaled_ar_with_buff_lt_cutoff,
    sum_components, uch_ar_base_bound, uch_route_upper_bound_and_hulls,
    uch_route_upper_bound_cached,
};
use crate::math::exact_value::ExactRational;
use num_bigint::BigInt;
use num_integer::Integer;
use num_traits::{One, ToPrimitive, Zero};
use rayon::prelude::*;

use crate::error::SearchError;
use crate::math::{CompiledScalarRoute, RouteHandling, ScalarRouteRef};
use crate::math::{
    apply_aow_status_buffs, calculate_aow_routes_scaled_with_cancel, calculate_status_buildup,
    compute_free_points, effective_str, meets_requirements,
};
#[cfg(test)]
use crate::math::{calculate_aow_routes, evaluate_scalar_aow_route, prepare_scalar_aow_routes};
#[cfg(test)]
use crate::model::DamageType;
use crate::model::{
    Aow, AowAttackRow, AowRouteResult, COMBAT_STAT_COUNT, DamageBreakdown, GameData,
    MAX_RUNE_LEVEL, MAX_STAT_VALUE, STANDARD_AFFINITY, STAT_ARC, STAT_DEX, STAT_FAI, STAT_INT,
    STAT_STR, Stats, StatusBuildup, StatusEffectSource, Weapon, normalize_weapon_type_display,
};
use crate::search_index::{
    NO_AEC_IDX, NO_AOW_ORD, NO_ROW_SET, SearchIndex, WeaponIndexMeta, mask_to_bools,
};

mod types;
pub use types::*;
mod ranking;
use ranking::*;
mod coupled;
use coupled::KEY;
mod exact_dp;
use exact_dp::StatAdditions;
mod preparation;
use preparation::*;
mod progress;
use progress::*;
mod counting;

mod cache;
use cache::*;
mod dominance;
use dominance::*;
mod materialize;
use materialize::*;
pub use materialize::{PreparedLoadoutEvaluator, PreparedUpgradeSeriesEvaluator};
mod objective;
use objective::*;
mod work_unit;
use work_unit::*;

#[derive(Clone, Copy, Debug)]
struct AowChoice<'a> {
    no_applied_ash: bool,
    aow: Option<&'a Aow>,
    aow_ord: u16,
    skill_id: Option<u16>,
    skill_name: Option<&'a str>,
    row_set_id: u32,
}

#[derive(Clone, Copy)]
struct HandledRouteSet<'d> {
    routes: &'d [CompiledScalarRoute],
    source_rows: &'d [AowAttackRow],
    two_handing: bool,
}

impl<'d> HandledRouteSet<'d> {
    #[inline]
    fn is_empty(self) -> bool {
        !self
            .routes
            .iter()
            .any(|route| route.handling.matches(self.two_handing))
    }

    #[inline]
    fn iter(self) -> impl Iterator<Item = &'d CompiledScalarRoute> {
        self.routes
            .iter()
            .filter(move |route| route.handling.matches(self.two_handing))
    }

    #[inline]
    fn view(self, route: &'d CompiledScalarRoute) -> ScalarRouteRef<'d, 'd> {
        route.view(self.source_rows)
    }

    #[inline]
    fn all_positive_corrections(self, data: &GameData) -> bool {
        self.iter()
            .all(|route| route.has_positive_corrections(self.source_rows, data))
    }
}

fn handled_route_set<'d>(
    choice: &AowChoice<'_>,
    index: &'d SearchIndex,
    data: &'d GameData,
    two_handing: bool,
) -> Result<Option<HandledRouteSet<'d>>, SearchError> {
    index
        .compiled_routes_with_source(choice.row_set_id, data)
        .map(|opt| {
            opt.map(|(routes, source_rows)| HandledRouteSet {
                routes,
                source_rows,
                two_handing,
            })
        })
}

fn route_matches_handling(route_id: &str, two_handing: bool) -> bool {
    RouteHandling::from_route_id(route_id).matches(two_handing)
}

#[derive(Clone, Copy, Debug)]
struct CombatConstraints {
    mins: [u8; COMBAT_STAT_COUNT],
    maxs: [u8; COMBAT_STAT_COUNT],
    remaining_free: u16,
}

#[derive(Clone, Debug)]
struct PreparedWeapon<'a> {
    weapon_ord: usize,
    weapon: &'a Weapon,
    aow_choices: Vec<AowChoice<'a>>,
    upgrades: UpgradeList,
    /// Whether each upgrade's upgrade-dependent inputs are bounded by the next upgrade's
    /// (`upgrade_inputs_dominated`); one entry per adjacent pair of `upgrades`.
    inputs_dominated_by_next: DominatedFlags,
    /// Lowest ARC at which every Ash choice and upgrade here meets the request's minimum
    /// bleed buildup; 0 without one. A weapon splits into one entry per distinct floor.
    arc_floor: u8,
}

type SharedRetainedAows = Arc<OnceLock<Arc<[usize]>>>;

#[derive(Clone)]
struct PreparedSearchGroup {
    prepared_idx: usize,
    search: RelevantStatSearch,
    aow_range: (u32, u32),
    /// Lazily populated flat-AR-undominated Ash indices when `flat_ar_dominance_applies` holds;
    /// initialized on first surviving weapon evaluation and shared across lower range levels.
    retained_aow_indices: Option<SharedRetainedAows>,
}

impl std::fmt::Debug for PreparedSearchGroup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedSearchGroup")
            .field("prepared_idx", &self.prepared_idx)
            .field("search", &self.search)
            .field("aow_range", &self.aow_range)
            .finish()
    }
}

#[derive(Clone, Debug)]
pub struct PreparedSearchPlan<'a> {
    request: OptimizeRequest,
    data: &'a GameData,
    weapons: Arc<[PreparedWeapon<'a>]>,
    aow_index_pool: Arc<[u32]>,
    groups: Vec<PreparedSearchGroup>,
    group_estimates: Option<Arc<[(f32, f32)]>>,
    fine_work_units: Vec<SearchWorkUnit>,
    serial_work_units: Vec<SearchWorkUnit>,
    estimate: SearchEstimate,
    route_bounds: RangeRouteBounds,
}

impl PreparedSearchPlan<'_> {
    #[inline]
    fn group_aow_indices(&self, group: &PreparedSearchGroup) -> &[u32] {
        let (start, end) = group.aow_range;
        &self.aow_index_pool[start as usize..end as usize]
    }
}

impl PreparedSearchPlan<'_> {
    pub fn estimate(&self) -> SearchEstimate {
        self.estimate
    }
}

#[derive(Clone, Copy, Debug)]
struct CandidateMetric {
    score: f32,
    ar: DamageBreakdown,
    aow_first_hit_damage: f32,
    aow_full_sequence_damage: f32,
}

#[derive(Clone, Debug)]
struct ScoredCandidate {
    prepared_idx: usize,
    aow_idx: usize,
    upgrade: u8,
    stats: Stats,
    metric: CandidateMetric,
    key: ObjectiveKey,
    route_id: Option<Arc<str>>,
}

#[derive(Clone, Copy, Debug)]
struct SearchWorkUnit {
    group_idx: usize,
    aow_start: usize,
    aow_end: usize,
    candidate_count: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ResultGroupMode {
    WeaponOnly,
    Loadout,
}

const PARALLEL_SEARCH_MIN_COMBINATIONS: u64 = 1_000_000;
const PARALLEL_SEARCH_MIN_WORK_UNITS: usize = 64;
const PARALLEL_AOW_CHUNK_SIZE: usize = 8;
const PARALLEL_SKILL_AOW_CHUNK_SIZE: usize = 3;
const PARALLEL_MATERIALIZE_MIN_CANDIDATES: usize = 16;

pub fn prepare_search<'a>(
    request: &OptimizeRequest,
    data: &'a GameData,
) -> Result<PreparedSearchPlan<'a>, SearchError> {
    prepare_search_with_cancel(request, data, || true)
}

pub fn prepare_search_with_cancel<'a, F>(
    request: &OptimizeRequest,
    data: &'a GameData,
    mut should_continue: F,
) -> Result<PreparedSearchPlan<'a>, SearchError>
where
    F: FnMut() -> bool,
{
    prepare_search_erased(request, data, &mut should_continue)
}

fn prepare_search_erased<'a>(
    request: &OptimizeRequest,
    data: &'a GameData,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<PreparedSearchPlan<'a>, SearchError> {
    if !should_continue() {
        return Err(SearchError::Cancelled);
    }
    validate_profile_capabilities(request, data)?;
    let constraints = build_combat_constraints(request, data)?;
    let weapons = Arc::from(
        prepare_weapons_with_cancel(request, data, Some(constraints), should_continue)?
            .into_boxed_slice(),
    );
    build_prepared_plan(request, data, constraints, weapons, false, should_continue)
}

fn validate_profile_capabilities(request: &OptimizeRequest, data: &GameData) -> Result<(), String> {
    for filter in &request.filters {
        if filter.dimension == FilterDimension::WeaponFamily
            && !data
                .weapons
                .iter()
                .any(|weapon| weapon.family_filter_id().eq_ignore_ascii_case(&filter.id))
        {
            return Err("A weapon family filter is no longer valid for this profile; remove it and reselect the weapon family".to_string());
        }
    }
    let profile = data.profile_display_name.as_str();
    if request.scadutree_level > crate::math::SCADUTREE_MAX_LEVEL {
        return Err(format!(
            "Scadutree Blessing level must be {} or lower",
            crate::math::SCADUTREE_MAX_LEVEL
        ));
    }
    // A Custom stats level offered next to mod classes is the eight-stat total, not a
    // Rune Level; Vanilla keeps the Rune Level bound for every class.
    let custom_stats_total = data.offers_custom_stats()
        && request
            .class_name
            .eq_ignore_ascii_case(crate::math::CUSTOM_STATS_CLASS_NAME);
    let max_character_level: u16 = if data.capabilities.class_budget && !custom_stats_total {
        MAX_RUNE_LEVEL
    } else {
        8 * u16::from(MAX_STAT_VALUE)
    };
    if request.character_level > max_character_level {
        return Err(format!(
            "character level must be {max_character_level} or lower; got {}",
            request.character_level,
        ));
    }
    if request.standard_max_upgrade > data.rules.standard_max_upgrade {
        return Err(format!(
            "{profile} supports weapon upgrades only through +{}",
            data.rules.standard_max_upgrade
        ));
    }
    if request.somber_max_upgrade > data.rules.somber_max_upgrade {
        return Err(format!(
            "{profile} supports alternate weapon upgrades only through +{}",
            data.rules.somber_max_upgrade
        ));
    }
    if !data.rules.scadutree_scaling && (request.dlc_scaling || request.scadutree_level != 0) {
        return Err(format!("{profile} does not use Scadutree Blessing scaling"));
    }
    if !data.capabilities.weapon_ar {
        return Err(format!("{profile} does not provide weapon AR data"));
    }
    request.requirements.validate(request.objective)?;
    if request.requirements.min_bleed_buildup.is_some() && !data.capabilities.status_buildup {
        return Err(format!("{profile} does not provide status-buildup data"));
    }
    match request.objective {
        OptimizeObjective::MaxAr | OptimizeObjective::MaxPhysicalAr => Ok(()),
        OptimizeObjective::BleedThenAr if data.capabilities.status_buildup => Ok(()),
        OptimizeObjective::BleedThenAr => {
            Err(format!("{profile} does not provide status-buildup data"))
        }
        OptimizeObjective::AowFirstHit if data.capabilities.aow_damage => Ok(()),
        OptimizeObjective::AowFirstHit => Err(format!(
            "{profile} does not provide verified Ash of War damage data"
        )),
        OptimizeObjective::AowFullSequence
            if data.capabilities.aow_damage && data.capabilities.aow_routes =>
        {
            Ok(())
        }
        OptimizeObjective::AowFullSequence => Err(format!(
            "{profile} does not provide verified Ash of War route data"
        )),
    }
}

fn weapon_uses_two_handing(request: &OptimizeRequest, weapon: &Weapon) -> bool {
    request.two_handing || weapon.forces_two_handing()
}

fn effective_str_for_weapon(request: &OptimizeRequest, weapon: &Weapon, strength: u8) -> u16 {
    effective_str(
        strength,
        weapon_uses_two_handing(request, weapon),
        weapon.disable_two_hand_bonus,
    )
}

pub fn prepare_loadout_evaluator_with_cancel<'a, F>(
    request: &OptimizeRequest,
    data: &'a GameData,
    mut should_continue: F,
) -> Result<PreparedLoadoutEvaluator<'a>, SearchError>
where
    F: FnMut() -> bool,
{
    let (template, weapons) = prepare_reusable_weapons(request, data, true, &mut should_continue)?;
    Ok(PreparedLoadoutEvaluator {
        template,
        data,
        weapons,
    })
}

pub fn prepare_upgrade_series_evaluator_with_cancel<'a, F>(
    request: &OptimizeRequest,
    data: &'a GameData,
    mut should_continue: F,
) -> Result<PreparedUpgradeSeriesEvaluator<'a>, SearchError>
where
    F: FnMut() -> bool,
{
    let (template, weapons) = prepare_reusable_weapons(request, data, false, &mut should_continue)?;
    Ok(PreparedUpgradeSeriesEvaluator {
        template,
        data,
        weapons,
    })
}

/// Prepares one weapon and affinity for every stat budget: stat floors and locks are
/// cleared so later requests can change them without repeating preparation. Loadout
/// evaluators use one exact upgrade; upgrade series need an upgrade range.
fn prepare_reusable_weapons<'a>(
    request: &OptimizeRequest,
    data: &'a GameData,
    exact_upgrade: bool,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<(OptimizeRequest, Arc<[PreparedWeapon<'a>]>), SearchError> {
    validate_profile_capabilities(request, data)?;
    let purpose = if exact_upgrade {
        "reusable loadout evaluation"
    } else {
        "upgrade series evaluation"
    };
    if request.weapon_name.is_none() || request.affinity.is_none() {
        return Err(format!("{purpose} requires a weapon and affinity").into());
    }
    if !request.requirements.is_empty() {
        return Err(format!("{purpose} does not apply search requirements").into());
    }
    if request.exact_upgrade != exact_upgrade {
        let upgrades = if exact_upgrade {
            "exact upgrade levels"
        } else {
            "an upgrade range"
        };
        return Err(format!("{purpose} requires {upgrades}").into());
    }
    if !should_continue() {
        return Err(SearchError::Cancelled);
    }
    let mut preparation_request = request.clone();
    preparation_request.min_combat_stats = [0; COMBAT_STAT_COUNT];
    preparation_request.locked_combat_stats = [None; COMBAT_STAT_COUNT];
    preparation_request.top_k = 1;
    build_combat_constraints(&preparation_request, data)?;
    let weapons = Arc::from(
        prepare_weapons_with_cancel(&preparation_request, data, None, should_continue)?
            .into_boxed_slice(),
    );
    Ok((preparation_request, weapons))
}

fn validate_reusable_loadout(
    template: &OptimizeRequest,
    request: &OptimizeRequest,
    data: &GameData,
) -> Result<(), String> {
    validate_profile_capabilities(request, data)?;
    // Listing every field (no `..`) makes a new request field a compile error here until it
    // is compared or deliberately left out. Level, stats, floors, locks and top_k are the
    // per-call inputs a prepared evaluator accepts.
    let OptimizeRequest {
        class_name,
        character_level: _,
        current_stats: _,
        min_combat_stats: _,
        locked_combat_stats: _,
        standard_max_upgrade,
        somber_max_upgrade,
        exact_upgrade,
        two_handing,
        dlc_scaling,
        scadutree_level,
        weapon_name,
        affinity,
        aow_name,
        weapon_type_key,
        somber_filter,
        filters,
        result_grouping,
        objective,
        top_k: _,
        requirements,
    } = template;
    let compatible = *class_name == request.class_name
        && *standard_max_upgrade == request.standard_max_upgrade
        && *somber_max_upgrade == request.somber_max_upgrade
        && *exact_upgrade == request.exact_upgrade
        && *two_handing == request.two_handing
        && *dlc_scaling == request.dlc_scaling
        && *scadutree_level == request.scadutree_level
        && *weapon_name == request.weapon_name
        && *affinity == request.affinity
        && *aow_name == request.aow_name
        && *weapon_type_key == request.weapon_type_key
        && *somber_filter == request.somber_filter
        && *filters == request.filters
        && *result_grouping == request.result_grouping
        && *objective == request.objective
        && *requirements == request.requirements;
    if compatible {
        Ok(())
    } else {
        Err("request does not match the prepared loadout evaluator".to_string())
    }
}

fn build_prepared_plan<'a>(
    request: &OptimizeRequest,
    data: &'a GameData,
    constraints: CombatConstraints,
    weapons: Arc<[PreparedWeapon<'a>]>,
    share_retained_aows: bool,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<PreparedSearchPlan<'a>, SearchError> {
    let index = data.search_index();
    // Each Ash choice's stat search depends only on its weapon, so weapons resolve and group
    // their choices in parallel; groups keep weapon order.
    let mut weapon_groups: Vec<Vec<BuiltGroupInput>> = Vec::with_capacity(weapons.len());
    for chunk in weapons.chunks(prepare_weapon_chunk()) {
        if !should_continue() {
            return Err(SearchError::Cancelled);
        }
        weapon_groups.par_extend(chunk.par_iter().map_init(
            Vec::<(u8, BuiltGroupInput)>::new,
            |groups, prepared| {
                // A weapon's search depends only on its active stats, which fit in a 5-bit mask,
                // so choices sharing a mask join that group without rebuilding the search.
                groups.clear();
                let mut infeasible_masks: u32 = 0;
                let weapon_desc = index
                    .weapon_prep_meta(prepared.weapon_ord)
                    .weapon_record_desc;
                let weapon_bleed = index
                    .weapon_can_scale_bleed_fast(prepared.weapon_ord, &prepared.upgrades)
                    .unwrap_or_else(|| weapon_can_scale_bleed(prepared, data));
                let base_mask =
                    weapon_desc.ar_active_mask | if weapon_bleed { 1_u8 << STAT_ARC } else { 0 };
                for (aow_idx, aow_choice) in prepared.aow_choices.iter().enumerate() {
                    let aow_idx_u32 = u32::try_from(aow_idx).expect("aow choice index fits in u32");
                    let active_mask = index.active_mask_for_choice(
                        &weapon_desc,
                        &prepared.weapon.scaling,
                        base_mask,
                        weapon_bleed,
                        aow_choice.aow_ord,
                        aow_choice.row_set_id,
                        data,
                    );
                    if let Some((_, (_, aow_indices, _))) =
                        groups.iter_mut().find(|(mask, _)| *mask == active_mask)
                    {
                        aow_indices.push(aow_idx_u32);
                    } else if (infeasible_masks & (1_u32 << active_mask)) == 0 {
                        let active = mask_to_bools(active_mask);
                        match RelevantStatSearch::new(request, constraints, prepared, active) {
                            Some(search) => {
                                groups.push((active_mask, (search, vec![aow_idx_u32], None)))
                            }
                            None => infeasible_masks |= 1_u32 << active_mask,
                        }
                    }
                }
                groups.drain(..).map(|(_, entry)| entry).collect()
            },
        ));
    }
    let mut aow_index_pool = Vec::new();
    let mut ranged_groups: Vec<Vec<RangedGroupInput>> = Vec::with_capacity(weapon_groups.len());
    for groups in weapon_groups {
        let mut out = Vec::with_capacity(groups.len());
        for (search, aow_indices, retained) in groups {
            let start = u32::try_from(aow_index_pool.len()).expect("aow index pool fits in u32");
            aow_index_pool.extend_from_slice(&aow_indices);
            let end = u32::try_from(aow_index_pool.len()).expect("aow index pool fits in u32");
            out.push((search, (start, end), retained, None));
        }
        ranged_groups.push(out);
    }
    assemble_prepared_plan(
        request,
        data,
        weapons,
        Arc::from(aow_index_pool),
        ranged_groups,
        share_retained_aows,
        None,
        should_continue,
    )
}

/// The plan `build_prepared_plan` gives a lower level of `template`'s range. One weapon's
/// Ash choices share its stat bounds and budget, so they group by active stats alone, which
/// no budget changes; each group only takes this level's budget, shares `template`'s flat
/// `aow_index_pool`, and a weapon whose requirements no longer fit drops out.
fn level_plan_from<'a>(
    template: &PreparedSearchPlan<'a>,
    request: &OptimizeRequest,
    constraints: CombatConstraints,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<PreparedSearchPlan<'a>, SearchError> {
    let mut weapon_groups = vec![Vec::new(); template.weapons.len()];
    let template_estimates = template.group_estimates.as_deref();
    let mut has_all_estimates = template_estimates.is_some();
    for (group_idx, group) in template.groups.iter().enumerate() {
        if let Some(search) = RelevantStatSearch::new(
            request,
            constraints,
            &template.weapons[group.prepared_idx],
            group.search.active,
        ) {
            let est = template_estimates.map(|ests| ests[group_idx]);
            if est.is_none() {
                has_all_estimates = false;
            }
            weapon_groups[group.prepared_idx].push((
                search,
                group.aow_range,
                group.retained_aow_indices.clone(),
                est,
            ));
        }
    }
    let reuse_estimates = has_all_estimates.then(|| {
        let mut out = Vec::new();
        for groups in &weapon_groups {
            for &(_, _, _, est) in groups {
                out.push(est.expect("verified all estimates present"));
            }
        }
        out
    });
    assemble_prepared_plan(
        request,
        template.data,
        Arc::clone(&template.weapons),
        Arc::clone(&template.aow_index_pool),
        weapon_groups,
        true,
        reuse_estimates,
        should_continue,
    )
}

type BuiltGroupInput = (RelevantStatSearch, Vec<u32>, Option<SharedRetainedAows>);
type RangedGroupInput = (
    RelevantStatSearch,
    (u32, u32),
    Option<SharedRetainedAows>,
    Option<(f32, f32)>,
);

#[allow(clippy::too_many_arguments)]
fn assemble_prepared_plan<'a>(
    request: &OptimizeRequest,
    data: &'a GameData,
    weapons: Arc<[PreparedWeapon<'a>]>,
    aow_index_pool: Arc<[u32]>,
    weapon_groups: Vec<Vec<RangedGroupInput>>,
    share_retained_aows: bool,
    reused_estimates: Option<Vec<(f32, f32)>>,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<PreparedSearchPlan<'a>, SearchError> {
    let group_mode = result_group_mode(request);
    let cache_flat_ar_retained =
        share_retained_aows && flat_ar_dominance_applies(group_mode, request);
    let mut groups: Vec<PreparedSearchGroup> = Vec::new();
    let mut stat_candidates = 0_u64;
    let mut combinations = 0_u64;
    for (prepared_idx, (prepared, weapon_groups)) in weapons.iter().zip(weapon_groups).enumerate() {
        for (search, aow_range, cached_retained, _) in weapon_groups {
            let choices = u64::from(aow_range.1 - aow_range.0);
            stat_candidates =
                stat_candidates.saturating_add(search.candidate_count.saturating_mul(choices));
            combinations = combinations.saturating_add(
                search
                    .candidate_count
                    .saturating_mul(prepared.upgrades.len() as u64)
                    .saturating_mul(choices),
            );
            let retained_aow_indices = if cache_flat_ar_retained {
                Some(cached_retained.unwrap_or_else(|| Arc::new(OnceLock::new())))
            } else {
                None
            };
            groups.push(PreparedSearchGroup {
                prepared_idx,
                search,
                aow_range,
                retained_aow_indices,
            });
        }
    }

    // A bleed floor splits one weapon into adjacent entries; count the weapon once.
    let weapon_candidates = weapons
        .iter()
        .enumerate()
        .filter(|(idx, prepared)| {
            *idx == 0 || !std::ptr::eq(weapons[idx - 1].weapon, prepared.weapon)
        })
        .count();
    let estimate = SearchEstimate {
        weapon_candidates,
        stat_candidates,
        combinations,
    };
    let mut plan = PreparedSearchPlan {
        request: request.clone(),
        data,
        weapons,
        aow_index_pool,
        groups,
        group_estimates: None,
        fine_work_units: Vec::new(),
        serial_work_units: Vec::new(),
        estimate,
        route_bounds: RangeRouteBounds::Off,
    };
    let multi_thread = rayon::current_num_threads() > 1;
    let split_ar_aows = multi_thread && matches!(group_mode, ResultGroupMode::Loadout);
    let estimates: Option<Arc<[(f32, f32)]>> = match reused_estimates {
        Some(ests) => Some(Arc::from(ests)),
        None => compute_work_unit_estimates(&plan, should_continue)?.map(Arc::from),
    };
    plan.group_estimates = estimates;
    let estimates_ref = plan.group_estimates.as_deref();
    #[cfg(test)]
    {
        let fine_work_units = build_search_work_units_with_estimates(&plan, true, estimates_ref);
        plan.serial_work_units = if request.objective.scores_skill() || split_ar_aows {
            build_search_work_units_with_estimates(&plan, false, estimates_ref)
        } else {
            fine_work_units.clone()
        };
        plan.fine_work_units = fine_work_units;
    }
    #[cfg(not(test))]
    {
        if !multi_thread {
            plan.serial_work_units =
                build_search_work_units_with_estimates(&plan, false, estimates_ref);
        } else {
            let fine_work_units =
                build_search_work_units_with_estimates(&plan, true, estimates_ref);
            let total = fine_work_units
                .iter()
                .map(|unit| unit.candidate_count)
                .sum::<u64>();
            if should_use_parallel_search(total, fine_work_units.len()) {
                plan.fine_work_units = fine_work_units;
            } else if request.objective.scores_skill() || split_ar_aows {
                plan.serial_work_units =
                    build_search_work_units_with_estimates(&plan, false, estimates_ref);
            } else {
                plan.serial_work_units = fine_work_units;
            }
        }
    }
    Ok(plan)
}

pub fn optimize(
    request: &OptimizeRequest,
    data: &GameData,
) -> Result<Vec<OptimizeResult>, SearchError> {
    if request.top_k == 0 {
        validate_profile_capabilities(request, data)?;
        return Ok(Vec::new());
    }
    let plan = prepare_search(request, data)?;
    optimize_prepared_with_progress(&plan, 0, || true, |_| {})
}

pub fn optimize_with_cancel<F>(
    request: &OptimizeRequest,
    data: &GameData,
    should_continue: F,
) -> Result<Vec<OptimizeResult>, SearchError>
where
    F: Fn() -> bool + Sync,
{
    optimize_with_cancel_erased(request, data, &should_continue)
}

fn optimize_with_cancel_erased(
    request: &OptimizeRequest,
    data: &GameData,
    should_continue: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<OptimizeResult>, SearchError> {
    if request.top_k == 0 {
        validate_profile_capabilities(request, data)?;
        return Ok(Vec::new());
    }
    let mut should_continue_mut = should_continue;
    let plan = prepare_search_erased(request, data, &mut should_continue_mut)?;
    optimize_prepared_erased(&plan, 0, should_continue, &mut |_| {}, None, None)
}

/// Every level's ranked rows are retained, so callers keep `top_k` small (the desktop uses 1).
pub fn optimize_level_range_with_progress<F, C>(
    request: &OptimizeRequest,
    levels: &[u16],
    data: &GameData,
    mut level_complete: F,
    should_continue: C,
) -> Result<Vec<LevelOptimizeResult>, SearchError>
where
    F: FnMut(u16) -> bool,
    C: Fn() -> bool + Sync,
{
    optimize_level_range_erased(request, levels, data, &mut level_complete, &should_continue)
}

fn optimize_level_range_erased(
    request: &OptimizeRequest,
    levels: &[u16],
    data: &GameData,
    level_complete: &mut dyn FnMut(u16) -> bool,
    should_continue: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<LevelOptimizeResult>, SearchError> {
    validate_profile_capabilities(request, data)?;
    if levels.is_empty() {
        return Ok(Vec::new());
    }
    let mut ordered_levels = levels.to_vec();
    ordered_levels.sort_unstable();
    ordered_levels.dedup();
    if ordered_levels[0] < request.character_level {
        return Err(format!(
            "level range starts at {} below request level {}",
            ordered_levels[0], request.character_level
        )
        .into());
    }
    let max_level = *ordered_levels
        .last()
        .expect("non-empty levels must have a maximum");
    let mut max_request = request.clone();
    max_request.character_level = max_level;
    validate_profile_capabilities(&max_request, data)?;
    if request.top_k == 0 {
        return Ok(ordered_levels
            .iter()
            .copied()
            .map(|level| LevelOptimizeResult {
                level,
                rows: Vec::new(),
            })
            .collect());
    }

    if !should_continue() {
        return Err(SearchError::Cancelled);
    }
    let max_constraints = build_combat_constraints(&max_request, data)?;
    let mut should_continue_mut = should_continue;
    let shared_weapons = Arc::from(
        prepare_weapons_with_cancel(
            &max_request,
            data,
            Some(max_constraints),
            &mut should_continue_mut,
        )?
        .into_boxed_slice(),
    );
    let share_retained_aows = ordered_levels.len() > 1;
    let mut max_plan = build_prepared_plan(
        &max_request,
        data,
        max_constraints,
        shared_weapons,
        share_retained_aows,
        &mut should_continue_mut,
    )?;
    let dp_reuse = DpReuse::from_plan(&max_plan);
    let range_reuse_enabled = level_range_reuse_enabled(request);
    let cache_pool = RangeCachePool::new();

    // The highest level runs first and records route bounds that prune the lower levels.
    let mut max_rows = None;
    let mut route_bounds = RangeRouteBounds::Off;
    if ordered_levels.len() > 1 {
        let recording = Arc::new(Mutex::new(RouteBoundRecord::default()));
        max_plan.route_bounds = RangeRouteBounds::Record(Arc::clone(&recording));
        match solve_range_level(
            &max_plan,
            range_reuse_enabled.then_some(&dp_reuse),
            Some(&cache_pool),
            should_continue,
        ) {
            Ok(rows) => {
                max_rows = Some(rows);
                max_plan.route_bounds = RangeRouteBounds::Off;
                let recorded = Arc::try_unwrap(recording)
                    .map_err(|_| "route bounds are still shared".to_string())?
                    .into_inner()
                    .map_err(|_| "failed to lock recorded route bounds".to_string())?;
                route_bounds = RangeRouteBounds::Recorded(Arc::new(recorded));
            }
            Err(SearchError::Cancelled) => return Err(SearchError::Cancelled),
            // Other errors surface in level order, as the levels below may fail first.
            Err(_) => max_plan.route_bounds = RangeRouteBounds::Off,
        }
    }

    let solve_lower = |level: u16| {
        if !should_continue() {
            return Err(SearchError::Cancelled);
        }
        let mut level_request = request.clone();
        level_request.character_level = level;
        let constraints = build_combat_constraints(&level_request, data)?;
        let mut level_continue = should_continue;
        let mut plan =
            level_plan_from(&max_plan, &level_request, constraints, &mut level_continue)?;
        plan.route_bounds = route_bounds.clone();
        solve_range_level(
            &plan,
            range_reuse_enabled.then_some(&dp_reuse),
            Some(&cache_pool),
            should_continue,
        )
    };
    // Lower levels are independent, so they run side by side, one batch per pool width,
    // sharing the cache the highest level filled; results and progress still follow level order.
    let batch = rayon::current_num_threads();
    let (lower_levels, _) = ordered_levels.split_at(ordered_levels.len() - 1);
    let mut results = Vec::with_capacity(ordered_levels.len());
    for levels in lower_levels.chunks(batch) {
        let solved: Vec<_> = levels.par_iter().map(|&level| solve_lower(level)).collect();
        for (&level, rows) in levels.iter().zip(solved) {
            results.push(LevelOptimizeResult { level, rows: rows? });
            if !level_complete(level) {
                return Err(SearchError::Cancelled);
            }
        }
    }
    if !should_continue() {
        return Err(SearchError::Cancelled);
    }
    let rows = match max_rows {
        Some(rows) => rows,
        None => solve_range_level(
            &max_plan,
            range_reuse_enabled.then_some(&dp_reuse),
            Some(&cache_pool),
            should_continue,
        )?,
    };
    results.push(LevelOptimizeResult {
        level: max_level,
        rows,
    });
    if !level_complete(max_level) {
        return Err(SearchError::Cancelled);
    }
    Ok(results)
}

/// `dp_reuse` is the range's shared DP cache when its reuse is enabled.
fn solve_range_level<'a>(
    plan: &PreparedSearchPlan<'a>,
    dp_reuse: Option<&DpReuse>,
    cache_pool: Option<&RangeCachePool<'a>>,
    should_continue: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<OptimizeResult>, SearchError> {
    let reuse = dp_reuse.filter(|reuse| level_plan_can_reuse(plan, reuse));
    optimize_prepared_erased(plan, 0, should_continue, &mut |_| {}, reuse, cache_pool)
}
/// Independent level ranges, such as one per affinity, on the shared Rayon pool. Results
/// keep request order; `level_complete` also receives the request's position. The first
/// failure stops the remaining ranges, which then report `SearchError::Cancelled`.
pub fn optimize_level_ranges_with_progress<F, C>(
    requests: &[OptimizeRequest],
    levels: &[u16],
    data: &GameData,
    level_complete: F,
    should_continue: C,
) -> Vec<Result<Vec<LevelOptimizeResult>, SearchError>>
where
    F: Fn(usize, u16) -> bool + Sync,
    C: Fn() -> bool + Sync,
{
    optimize_level_ranges_erased(requests, levels, data, &level_complete, &should_continue)
}

fn optimize_level_ranges_erased(
    requests: &[OptimizeRequest],
    levels: &[u16],
    data: &GameData,
    level_complete: &(dyn Fn(usize, u16) -> bool + Sync),
    should_continue: &(dyn Fn() -> bool + Sync),
) -> Vec<Result<Vec<LevelOptimizeResult>, SearchError>> {
    let failed = AtomicBool::new(false);
    requests
        .par_iter()
        .enumerate()
        .map(|(index, request)| {
            let result = optimize_level_range_erased(
                request,
                levels,
                data,
                &mut |level| level_complete(index, level),
                &|| !failed.load(Ordering::Relaxed) && should_continue(),
            );
            if matches!(result, Err(SearchError::Failed(_))) {
                failed.store(true, Ordering::Relaxed);
            }
            result
        })
        .collect()
}

fn level_range_reuse_enabled(request: &OptimizeRequest) -> bool {
    // The DP cache lives for one range and holds at most one table set per stat shape,
    // Ash choice and route of the pinned weapon and upgrade; broaden it only after measuring
    // other range shapes.
    request.top_k == 1
        && request.exact_upgrade
        && request.weapon_name.is_some()
        && request.affinity.is_some()
}

fn level_plan_can_reuse(plan: &PreparedSearchPlan<'_>, reuse: &DpReuse) -> bool {
    !plan.groups.is_empty()
        && plan
            .groups
            .iter()
            .all(|group| reuse.max_search(&group.search).is_some())
}

/// `should_continue` is read at every search poll, from every worker, so keep it cheap.
/// `progress_cb` only receives snapshots, throttled by `progress_every` checked candidates
/// and a minimum interval; `progress_every == 0` disables them but not cancellation.
pub fn optimize_prepared_with_progress<F, C>(
    plan: &PreparedSearchPlan<'_>,
    progress_every: u64,
    should_continue: C,
    mut progress_cb: F,
) -> Result<Vec<OptimizeResult>, SearchError>
where
    F: FnMut(ProgressSnapshot) + Send,
    C: Fn() -> bool + Sync,
{
    optimize_prepared_erased(
        plan,
        progress_every,
        &should_continue,
        &mut progress_cb,
        None,
        None,
    )
}

/// With `reuse`, scoring shares exact DP tables across a level range.
#[cfg(test)]
fn optimize_prepared<F, C>(
    plan: &PreparedSearchPlan<'_>,
    progress_every: u64,
    should_continue: &C,
    mut progress_cb: F,
    reuse: Option<&DpReuse>,
) -> Result<Vec<OptimizeResult>, SearchError>
where
    F: FnMut(ProgressSnapshot) + Send,
    C: Fn() -> bool + Sync,
{
    optimize_prepared_erased(
        plan,
        progress_every,
        should_continue,
        &mut progress_cb,
        reuse,
        None,
    )
}

fn optimize_prepared_erased<'a>(
    plan: &PreparedSearchPlan<'a>,
    progress_every: u64,
    should_continue: &(dyn Fn() -> bool + Sync),
    progress_cb: &mut (dyn FnMut(ProgressSnapshot) + Send),
    reuse: Option<&DpReuse>,
    cache_pool: Option<&RangeCachePool<'a>>,
) -> Result<Vec<OptimizeResult>, SearchError> {
    let started = Instant::now();
    let mut last_snapshot = ProgressSnapshot {
        checked: 0,
        total: 0,
        eligible: 0,
        best_score: 0.0,
        elapsed_ms: 0,
    };
    let candidates = score_prepared_erased(
        plan,
        progress_every,
        should_continue,
        &mut |snapshot| {
            last_snapshot = snapshot;
            progress_cb(snapshot);
        },
        reuse,
        cache_pool,
    )?;
    // Hydration does not score more candidates. Keep the final counts while
    // allowing the same callback to cancel after the scoring workers join.
    if rayon::current_num_threads() > 1 && candidates.len() >= PARALLEL_MATERIALIZE_MIN_CANDIDATES {
        let state = Mutex::new((progress_cb, last_snapshot));
        materialize_scored_candidates_parallel(
            &plan.request,
            plan.data,
            &plan.weapons,
            candidates,
            should_continue,
            Some(&state),
            started,
        )
    } else {
        materialize_scored_candidates_with_cancel(
            &plan.request,
            plan.data,
            &plan.weapons,
            candidates,
            &mut || {
                last_snapshot.elapsed_ms = started.elapsed().as_millis() as u64;
                progress_cb(last_snapshot);
                should_continue()
            },
        )
    }
}

pub fn optimize_profiled(
    request: &OptimizeRequest,
    data: &GameData,
) -> Result<ProfiledOptimizeResult, SearchError> {
    let preparation_started = Instant::now();
    let plan = prepare_search(request, data)?;
    let preparation = preparation_started.elapsed();

    let scoring_started = Instant::now();
    let candidates = score_prepared_erased(&plan, 0, &|| true, &mut |_| {}, None, None)?;
    let scoring = scoring_started.elapsed();

    let materialization_started = Instant::now();
    let rows = materialize_scored_candidates(&plan.request, plan.data, &plan.weapons, candidates)?;
    let materialization = materialization_started.elapsed();
    Ok(ProfiledOptimizeResult {
        rows,
        timings: OptimizePhaseTimings {
            preparation,
            scoring,
            materialization,
        },
        estimate: plan.estimate(),
    })
}

#[cfg(test)]
fn score_prepared_with_progress<F, C>(
    plan: &PreparedSearchPlan<'_>,
    progress_every: u64,
    should_continue: &C,
    mut progress_cb: F,
    reuse: Option<&DpReuse>,
) -> Result<Vec<ScoredCandidate>, SearchError>
where
    F: FnMut(ProgressSnapshot) + Send,
    C: Fn() -> bool + Sync,
{
    score_prepared_erased(
        plan,
        progress_every,
        should_continue,
        &mut progress_cb,
        reuse,
        None,
    )
}

fn score_prepared_erased<'a>(
    plan: &PreparedSearchPlan<'a>,
    progress_every: u64,
    should_continue: &(dyn Fn() -> bool + Sync),
    progress_cb: &mut (dyn FnMut(ProgressSnapshot) + Send),
    reuse: Option<&DpReuse>,
    cache_pool: Option<&RangeCachePool<'a>>,
) -> Result<Vec<ScoredCandidate>, SearchError> {
    let request = &plan.request;
    let group_mode = result_group_mode(request);
    if request.top_k == 0 {
        return Ok(Vec::new());
    }
    if plan.weapons.is_empty() {
        return Ok(Vec::new());
    }

    let (use_parallel, active_units) = if !plan.fine_work_units.is_empty() {
        let total = plan
            .fine_work_units
            .iter()
            .map(|unit| unit.candidate_count)
            .sum::<u64>();
        if should_use_parallel_search(total, plan.fine_work_units.len()) {
            (true, &plan.fine_work_units)
        } else {
            (
                false,
                if !plan.serial_work_units.is_empty() {
                    &plan.serial_work_units
                } else {
                    &plan.fine_work_units
                },
            )
        }
    } else {
        (false, &plan.serial_work_units)
    };
    let total = active_units
        .iter()
        .map(|unit| unit.candidate_count)
        .sum::<u64>();
    if total == 0 {
        return Ok(Vec::new());
    }

    let mut candidates = if use_parallel {
        score_parallel(
            plan,
            active_units,
            group_mode,
            total,
            progress_every,
            should_continue,
            progress_cb,
            reuse,
            cache_pool,
        )?
    } else {
        let mut progress =
            SerialSearchProgress::from_refs(total, progress_every, progress_cb, should_continue);
        score_serial(
            plan,
            active_units,
            group_mode,
            &mut progress,
            reuse,
            cache_pool,
        )?
    };
    // Minimum AR is accepted only with Max AR, where the score is the exact total AR, so
    // every loadout below it ranks after every loadout that meets it: dropping that suffix
    // of the ranked top K leaves exactly the top K of the loadouts that meet it.
    if let Some(min_ar) = request.requirements.min_ar {
        debug_assert_eq!(request.objective, OptimizeObjective::MaxAr);
        let min_ar = ExactRational::from_integer(BigInt::from(min_ar));
        candidates.retain(|candidate| candidate.key.ar_total >= min_ar);
    }
    Ok(candidates)
}

fn result_group_mode(request: &OptimizeRequest) -> ResultGroupMode {
    match request.result_grouping {
        ResultGrouping::Weapon => ResultGroupMode::WeaponOnly,
        ResultGrouping::Loadout => ResultGroupMode::Loadout,
        ResultGrouping::Automatic if request.weapon_name.is_none() => ResultGroupMode::WeaponOnly,
        ResultGrouping::Automatic => ResultGroupMode::Loadout,
    }
}

fn should_use_parallel_search(total: u64, work_unit_count: usize) -> bool {
    let thread_count = rayon::current_num_threads();
    // Every work unit evaluates at least one exact allocation per Ash and upgrade, so many
    // units are real work even when locked stats or a low level leave few combinations.
    thread_count > 1
        && work_unit_count >= thread_count.min(2)
        && (total >= PARALLEL_SEARCH_MIN_COMBINATIONS
            || work_unit_count >= PARALLEL_SEARCH_MIN_WORK_UNITS)
}

#[cfg_attr(not(test), allow(dead_code))]
fn build_search_work_units(
    plan: &PreparedSearchPlan<'_>,
    split_aows: bool,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<Vec<SearchWorkUnit>, SearchError> {
    let estimates = compute_work_unit_estimates(plan, should_continue)?;
    Ok(build_search_work_units_with_estimates(
        plan,
        split_aows,
        estimates.as_deref(),
    ))
}

fn compute_work_unit_estimates(
    plan: &PreparedSearchPlan<'_>,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<Option<Vec<(f32, f32)>>, SearchError> {
    let want_estimates = plan.groups.len() > 1
        && (plan.request.objective.scores_ar()
            || (plan.request.objective.scores_skill() && plan.weapons.len() > 1));
    if !want_estimates {
        return Ok(None);
    }
    // `mins`, `maxs`, and `remaining_free` depend only on `(prepared_idx, arc_floor)` and not
    // on `active`, so compute the 5-probe `estimate_ar` best score once per prepared weapon.
    let mut first_group_for_weapon = vec![None; plan.weapons.len()];
    let mut unique_weapon_groups = Vec::new();
    for (group_idx, group) in plan.groups.iter().enumerate() {
        if first_group_for_weapon[group.prepared_idx].is_none() {
            first_group_for_weapon[group.prepared_idx] = Some(group_idx);
            unique_weapon_groups.push((group.prepared_idx, group_idx));
        }
    }
    let index = plan.data.search_index();
    let physical_only = matches!(plan.request.objective, OptimizeObjective::MaxPhysicalAr);
    let estimate_weapon_ar =
        |(prepared_idx, group_idx): (usize, usize)| -> Result<(usize, f32), SearchError> {
            let group = &plan.groups[group_idx];
            let prepared = &plan.weapons[prepared_idx];
            let weapon = prepared.weapon;
            let upgrade = *prepared
                .upgrades
                .last()
                .ok_or("weapon has no eligible upgrades")?;
            let prep_meta = index.weapon_prep_meta(prepared.weapon_ord);
            let aec_idx = if prep_meta.aec_idx == NO_AEC_IDX {
                usize::MAX
            } else {
                prep_meta.aec_idx as usize
            };
            let best = crate::math::estimate_ar_best_probe(
                weapon,
                upgrade,
                group.search.mins,
                group.search.maxs,
                group.search.remaining_free,
                weapon_uses_two_handing(&plan.request, weapon),
                physical_only,
                aec_idx,
                prep_meta.has_aec_ext,
                plan.data,
            )?;
            Ok((prepared_idx, best))
        };
    let mut weapon_best_ar = vec![0.0_f32; plan.weapons.len()];
    if rayon::current_num_threads() > 1 && unique_weapon_groups.len() >= 128 {
        for chunk in unique_weapon_groups.chunks(prepare_weapon_chunk()) {
            if !should_continue() {
                return Err(SearchError::Cancelled);
            }
            let batch: Vec<Result<(usize, f32), SearchError>> =
                chunk.par_iter().copied().map(estimate_weapon_ar).collect();
            for item in batch {
                let (prepared_idx, best) = item?;
                weapon_best_ar[prepared_idx] = best;
            }
        }
    } else {
        for entry in unique_weapon_groups {
            if !should_continue() {
                return Err(SearchError::Cancelled);
            }
            let (prepared_idx, best) = estimate_weapon_ar(entry)?;
            weapon_best_ar[prepared_idx] = best;
        }
    }
    let estimate_group = |group: &PreparedSearchGroup| -> Result<(f32, f32), SearchError> {
        let prepared = &plan.weapons[group.prepared_idx];
        let best = weapon_best_ar[group.prepared_idx];
        let bleed = if plan.request.objective == OptimizeObjective::BleedThenAr {
            let upgrade = *prepared
                .upgrades
                .last()
                .ok_or("weapon has no eligible upgrades")?;
            let choices = plan
                .group_aow_indices(group)
                .iter()
                .map(|&aow_idx| &prepared.aow_choices[aow_idx as usize]);
            max_bleed(
                &group.search,
                &plan.request,
                prepared,
                choices,
                upgrade,
                plan.data,
            )?
            .map_or(Ok(0.0), |bleed| project(&bleed))?
        } else {
            0.0
        };
        Ok((bleed, best))
    };
    // Float estimates only schedule work; every pruning decision uses exact bounds.
    let mut estimates = Vec::with_capacity(plan.groups.len());
    if plan.request.objective != OptimizeObjective::BleedThenAr {
        for group in &plan.groups {
            estimates.push((0.0, weapon_best_ar[group.prepared_idx]));
        }
    } else if rayon::current_num_threads() > 1 && plan.groups.len() >= 128 {
        for chunk in plan.groups.chunks(prepare_weapon_chunk()) {
            if !should_continue() {
                return Err(SearchError::Cancelled);
            }
            let batch: Vec<Result<(f32, f32), SearchError>> =
                chunk.par_iter().map(estimate_group).collect();
            for item in batch {
                estimates.push(item?);
            }
        }
    } else {
        for group in &plan.groups {
            if !should_continue() {
                return Err(SearchError::Cancelled);
            }
            estimates.push(estimate_group(group)?);
        }
    }
    Ok(Some(estimates))
}

fn build_search_work_units_with_estimates(
    plan: &PreparedSearchPlan<'_>,
    split_aows: bool,
    estimates: Option<&[(f32, f32)]>,
) -> Vec<SearchWorkUnit> {
    let multi_thread = rayon::current_num_threads() > 1;
    let split_ar_aows = split_aows
        && multi_thread
        && matches!(result_group_mode(&plan.request), ResultGroupMode::Loadout);
    let mut units = Vec::new();
    for (group_idx, group) in plan.groups.iter().enumerate() {
        let group_aow_len = (group.aow_range.1 - group.aow_range.0) as usize;
        let chunk_size = if plan.request.objective.scores_skill() {
            if split_aows {
                PARALLEL_SKILL_AOW_CHUNK_SIZE
            } else {
                PARALLEL_AOW_CHUNK_SIZE
            }
        } else if split_ar_aows && group_aow_len > PARALLEL_AOW_CHUNK_SIZE {
            PARALLEL_AOW_CHUNK_SIZE
        } else {
            group_aow_len.max(1)
        };
        for aow_start in (0..group_aow_len).step_by(chunk_size) {
            let aow_end = (aow_start + chunk_size).min(group_aow_len);
            let prepared = &plan.weapons[group.prepared_idx];
            let candidate_count = group
                .search
                .candidate_count
                .saturating_mul(prepared.upgrades.len() as u64)
                .saturating_mul((aow_end - aow_start) as u64);
            units.push(SearchWorkUnit {
                group_idx,
                aow_start,
                aow_end,
                candidate_count,
            });
        }
    }
    if let Some(estimates) = estimates {
        if plan.request.objective.scores_skill() {
            let index = plan.data.search_index();
            let full_sequence = plan.request.objective == OptimizeObjective::AowFullSequence;
            let key_unit = |unit: SearchWorkUnit| {
                let group = &plan.groups[unit.group_idx];
                let prepared = &plan.weapons[group.prepared_idx];
                let (_, best_ar) = estimates[unit.group_idx];
                let mut rough_skill = 0.0_f32;
                for &aow_idx in &plan.group_aow_indices(group)[unit.aow_start..unit.aow_end] {
                    let choice = &prepared.aow_choices[aow_idx as usize];
                    let terms = index.row_set_estimate_terms(choice.row_set_id);
                    let choice_estimate = if full_sequence {
                        best_ar * terms.full_mv_sum + terms.full_fixed_sum
                    } else {
                        best_ar * terms.first_hit_mv_max + terms.first_hit_fixed_max
                    };
                    rough_skill = rough_skill.max(choice_estimate);
                }
                ((rough_skill, best_ar), unit)
            };
            let cmp = |(left, _): &((f32, f32), SearchWorkUnit),
                       (right, _): &((f32, f32), SearchWorkUnit)| {
                right.0.total_cmp(&left.0).then(right.1.total_cmp(&left.1))
            };
            if multi_thread && units.len() >= 512 {
                let mut keyed_units: Vec<((f32, f32), SearchWorkUnit)> =
                    units.into_par_iter().map(key_unit).collect();
                keyed_units.par_sort_by(cmp);
                units = keyed_units.into_iter().map(|(_, unit)| unit).collect();
            } else {
                let mut keyed_units: Vec<((f32, f32), SearchWorkUnit)> =
                    units.into_iter().map(key_unit).collect();
                keyed_units.sort_by(cmp);
                units = keyed_units.into_iter().map(|(_, unit)| unit).collect();
            }
        } else {
            units.sort_by(|left, right| {
                let (left, right) = (estimates[left.group_idx], estimates[right.group_idx]);
                right.0.total_cmp(&left.0).then(right.1.total_cmp(&left.1))
            });
        }
    }
    units
}

fn score_cutoff<'a>(
    plan: &PreparedSearchPlan<'_>,
    unit: SearchWorkUnit,
    candidates: &'a [ScoredCandidate],
    group_mode: ResultGroupMode,
) -> Option<&'a ObjectiveKey> {
    let global = (candidates.len() == plan.request.top_k)
        .then(|| candidates.last().map(|candidate| &candidate.key))
        .flatten();
    let group = if matches!(group_mode, ResultGroupMode::WeaponOnly) {
        let weapon = plan.weapons[plan.groups[unit.group_idx].prepared_idx].weapon;
        candidates
            .iter()
            .find(|candidate| {
                plan.weapons[candidate.prepared_idx]
                    .weapon
                    .name
                    .eq_ignore_ascii_case(&weapon.name)
            })
            .map(|candidate| &candidate.key)
    } else {
        None
    };
    global.max(group)
}

fn score_serial<'a>(
    plan: &PreparedSearchPlan<'a>,
    work_units: &[SearchWorkUnit],
    group_mode: ResultGroupMode,
    progress: &mut SerialSearchProgress<'_>,
    reuse: Option<&DpReuse>,
    cache_pool: Option<&RangeCachePool<'a>>,
) -> Result<Vec<ScoredCandidate>, SearchError> {
    let request = &plan.request;
    progress.emit_initial()?;
    let mut route_cache = match cache_pool {
        Some(pool) => WorkerRouteCache::Pooled(CheckedOutRouteCache::checkout(pool)),
        None => WorkerRouteCache::Local(ReusableRouteBoundCache::default()),
    };
    let mut candidates = Vec::<ScoredCandidate>::with_capacity(request.top_k.min(work_units.len()));
    for unit in work_units {
        let cutoff = score_cutoff(plan, *unit, &candidates, group_mode);
        let mut unit_results = search_dp_work_unit_inner(
            plan,
            *unit,
            group_mode,
            progress,
            cutoff,
            None,
            None,
            reuse,
            route_cache.get_mut(),
        )?;
        merge_scored_top_k(
            &mut candidates,
            unit_results.drain(..),
            &plan.weapons,
            group_mode,
            request.top_k,
        );
    }
    progress.emit_final()?;
    Ok(candidates)
}

#[allow(clippy::too_many_arguments)]
fn score_parallel<'a>(
    plan: &PreparedSearchPlan<'a>,
    work_units: &[SearchWorkUnit],
    group_mode: ResultGroupMode,
    total: u64,
    progress_every: u64,
    should_continue: &(dyn Fn() -> bool + Sync),
    progress_cb: &mut (dyn FnMut(ProgressSnapshot) + Send),
    reuse: Option<&DpReuse>,
    cache_pool: Option<&RangeCachePool<'a>>,
) -> Result<Vec<ScoredCandidate>, SearchError> {
    let request = &plan.request;
    let progress = Arc::new(ParallelSearchProgress::from_refs(
        total,
        progress_every,
        progress_cb,
        should_continue,
    ));
    progress.emit_initial()?;
    // Keep serial's exact top-K cutoff visible across Rayon workers. Top-K merging is
    // order-independent, so the shared list is the whole result.
    let shared_candidates = Mutex::new(Vec::<ScoredCandidate>::new());
    let cutoff_version = AtomicU64::new(0);
    let shared_cutoff = SharedCutoff {
        candidates: &shared_candidates,
        version: &cutoff_version,
    };
    let ar_bound_cache = (matches!(group_mode, ResultGroupMode::Loadout)
        && matches!(
            request.objective,
            OptimizeObjective::MaxAr | OptimizeObjective::MaxPhysicalAr
        )
        && work_units.len() > plan.groups.len())
    .then(|| ArBoundCache::new(plan));
    work_units.par_iter().try_for_each_init(
        || match cache_pool {
            Some(pool) => WorkerRouteCache::Pooled(CheckedOutRouteCache::checkout(pool)),
            None => WorkerRouteCache::Local(ReusableRouteBoundCache::default()),
        },
        |route_cache, unit| {
            let mut local_progress = ParallelLocalProgress::new(Arc::clone(&progress));
            let result = search_dp_work_unit_inner(
                plan,
                *unit,
                group_mode,
                &mut local_progress,
                None,
                Some(&shared_cutoff),
                ar_bound_cache.as_ref(),
                reuse,
                route_cache.get_mut(),
            );
            let finish_result = local_progress.finish();
            let results = match (result, finish_result) {
                (Ok(results), Ok(())) => results,
                (Err(error), _) | (_, Err(error)) => return Err(error),
            };
            if results.is_empty() {
                return Ok(());
            }
            let mut shared = shared_candidates
                .lock()
                .map_err(|_| "failed to lock parallel top-K candidates".to_string())?;
            merge_scored_top_k(
                &mut shared,
                results,
                &plan.weapons,
                group_mode,
                request.top_k,
            );
            cutoff_version.fetch_add(1, Ordering::Release);
            Ok(())
        },
    )?;
    let candidates = shared_candidates
        .into_inner()
        .map_err(|_| "failed to lock parallel top-K candidates".to_string())?;
    progress.emit_final()?;
    if progress.is_cancelled() {
        return Err(SearchError::Cancelled);
    }
    Ok(candidates)
}

#[cfg(test)]
fn optimize_serial(
    plan: &PreparedSearchPlan<'_>,
    work_units: &[SearchWorkUnit],
    group_mode: ResultGroupMode,
    progress: &mut SerialSearchProgress<'_>,
) -> Result<Vec<OptimizeResult>, SearchError> {
    let candidates = score_serial(plan, work_units, group_mode, progress, None, None)?;
    materialize_scored_candidates(&plan.request, plan.data, &plan.weapons, candidates)
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn optimize_parallel<F>(
    plan: &PreparedSearchPlan<'_>,
    work_units: &[SearchWorkUnit],
    group_mode: ResultGroupMode,
    total: u64,
    progress_every: u64,
    mut progress_cb: F,
) -> Result<Vec<OptimizeResult>, SearchError>
where
    F: FnMut(ProgressSnapshot) + Send,
{
    let candidates = score_parallel(
        plan,
        work_units,
        group_mode,
        total,
        progress_every,
        &|| true,
        &mut progress_cb,
        None,
        None,
    )?;
    materialize_scored_candidates(&plan.request, plan.data, &plan.weapons, candidates)
}

#[cfg(test)]
mod tests;
