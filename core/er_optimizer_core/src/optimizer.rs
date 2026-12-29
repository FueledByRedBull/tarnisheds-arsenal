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

/// Prepared weapon, Ash choice, upgrade and route index.
type RouteBoundKey = (usize, usize, u8, usize);
/// Exact first-hit and full-sequence upper bounds of one route.
type RouteBound = (ExactRational, ExactRational);

/// Pre-sorted UCH hulls recorded at a level range's highest level together with the
/// exact domain invariants needed for sound reuse at lower levels.
#[derive(Debug)]
struct RecordedRouteHull {
    hulls: RouteUchHulls,
    mins: [u8; COMBAT_STAT_COUNT],
    active: [bool; COMBAT_STAT_COUNT],
    two_handing_bonus: bool,
}

/// Route bounds a level range records at its highest level. Every lower level shares that
/// level's weapons, Ash routes and stat minima, and its stat maxima are no higher, so each
/// recorded bound also bounds the same route there: one below a lower level's threshold
/// prunes the route exactly as that level's own bound would.
#[derive(Debug, Default)]
struct RouteBoundRecord {
    routes: HashMap<RouteBoundKey, RouteBound>,
    route_hulls: HashMap<RouteBoundKey, RecordedRouteHull>,
    /// Skill objectives, by prepared weapon and Ash choice.
    ashes: HashMap<(usize, usize), AshRouteBound>,
}

type RouteBoundDomainKey = (
    [u16; COMBAT_STAT_COUNT],
    [u16; COMBAT_STAT_COUNT],
    u16,
    u16,
    [u16; COMBAT_STAT_COUNT],
    bool,
);

/// Wrapper around `RouteBoundCache` that tracks weapon and stat-domain keys so hoisting
/// across work units, Rayon workers, and range levels can never serve stale bounds while
/// keeping domain-independent `uch` weapon/upgrade terms and scratch capacities warm.
#[derive(Default)]
struct ReusableRouteBoundCache<'a> {
    cache: RouteBoundCache<'a>,
    weapon_id: Option<u32>,
    domain: Option<RouteBoundDomainKey>,
}

impl<'a> ReusableRouteBoundCache<'a> {
    #[inline]
    fn prepare(&mut self, weapon_id: u32, domain: RouteBoundDomainKey) -> &mut RouteBoundCache<'a> {
        if self.weapon_id != Some(weapon_id) {
            self.cache.clear_weapon();
            self.weapon_id = Some(weapon_id);
            self.domain = Some(domain);
        } else if self.domain != Some(domain) {
            self.cache.clear_domain();
            self.domain = Some(domain);
        }
        &mut self.cache
    }
}

struct RangeCachePool<'a>(Mutex<Vec<ReusableRouteBoundCache<'a>>>);

impl<'a> RangeCachePool<'a> {
    fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    fn checkout(&self) -> ReusableRouteBoundCache<'a> {
        self.0
            .lock()
            .ok()
            .and_then(|mut pool| pool.pop())
            .unwrap_or_default()
    }

    fn checkin(&self, cache: ReusableRouteBoundCache<'a>) {
        if let Ok(mut pool) = self.0.lock() {
            pool.push(cache);
        }
    }
}

struct CheckedOutRouteCache<'p, 'a> {
    pool: &'p RangeCachePool<'a>,
    cache: Option<ReusableRouteBoundCache<'a>>,
}

impl<'p, 'a> CheckedOutRouteCache<'p, 'a> {
    fn checkout(pool: &'p RangeCachePool<'a>) -> Self {
        Self {
            pool,
            cache: Some(pool.checkout()),
        }
    }

    fn get_mut(&mut self) -> &mut ReusableRouteBoundCache<'a> {
        self.cache.as_mut().expect("checked out cache present")
    }
}

impl Drop for CheckedOutRouteCache<'_, '_> {
    fn drop(&mut self) {
        if let Some(cache) = self.cache.take() {
            self.pool.checkin(cache);
        }
    }
}

enum WorkerRouteCache<'p, 'a> {
    Pooled(CheckedOutRouteCache<'p, 'a>),
    Local(ReusableRouteBoundCache<'a>),
}

impl<'a> WorkerRouteCache<'_, 'a> {
    fn get_mut(&mut self) -> &mut ReusableRouteBoundCache<'a> {
        match self {
            Self::Pooled(guard) => guard.get_mut(),
            Self::Local(cache) => cache,
        }
    }
}

/// An Ash's largest route bound over every upgrade the highest level solved it at (every
/// upgrade it did not skip as dominated), kept only when each of those upgrades bounded
/// every route. A lower level solves it at no other upgrade when it compares upgrades for
/// this Ash: dominance there needs nothing more, as its ARC interval is no wider. So when
/// this bound is below a lower level's threshold, every route it would solve is pruned.
#[derive(Debug)]
struct AshRouteBound {
    largest: ExactRational,
    /// Solved at every upgrade, so no dominance was needed.
    every_upgrade: bool,
    /// Every route has positive corrections, which comparing upgrades requires of each Ash
    /// in a work unit.
    positive_routes: bool,
}

#[derive(Clone, Debug, Default)]
enum RangeRouteBounds {
    #[default]
    Off,
    Record(Arc<Mutex<RouteBoundRecord>>),
    Recorded(Arc<RouteBoundRecord>),
}

pub struct PreparedLoadoutEvaluator<'a> {
    template: OptimizeRequest,
    data: &'a GameData,
    weapons: Arc<[PreparedWeapon<'a>]>,
}

pub struct PreparedUpgradeSeriesEvaluator<'a> {
    template: OptimizeRequest,
    data: &'a GameData,
    weapons: Arc<[PreparedWeapon<'a>]>,
}

impl PreparedLoadoutEvaluator<'_> {
    pub fn evaluate_with_cancel<F>(
        &self,
        request: &OptimizeRequest,
        should_continue: F,
    ) -> Result<Vec<OptimizeResult>, SearchError>
    where
        F: Fn() -> bool + Sync,
    {
        self.evaluate_with_cancel_erased(request, &should_continue)
    }

    fn evaluate_with_cancel_erased(
        &self,
        request: &OptimizeRequest,
        should_continue: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<OptimizeResult>, SearchError> {
        if !should_continue() {
            return Err(SearchError::Cancelled);
        }
        validate_reusable_loadout(&self.template, request, self.data)?;
        let constraints = build_combat_constraints(request, self.data)?;
        if request.top_k == 1 && request.locked_combat_stats.iter().all(Option::is_some) {
            let stats = stats_with_combat(request.current_stats, constraints.mins);
            let mut upgrades = self
                .weapons
                .iter()
                .flat_map(|weapon| weapon.upgrades.iter().copied())
                .collect::<Vec<_>>();
            upgrades.sort_unstable();
            upgrades.dedup();
            let mut best: Option<OptimizeResult> = None;
            let mut should_continue_mut = should_continue;
            for upgrade in upgrades {
                if let Some(row) = evaluate_fixed_loadout_upgrade(
                    request,
                    self.data,
                    &self.weapons,
                    upgrade,
                    stats,
                    &mut should_continue_mut,
                )? && best.as_ref().is_none_or(|best| better_result(&row, best))
                {
                    best = Some(row);
                }
            }
            return Ok(best.into_iter().collect());
        }
        let mut should_continue_mut = should_continue;
        let plan = build_prepared_plan(
            request,
            self.data,
            constraints,
            Arc::clone(&self.weapons),
            false,
            &mut should_continue_mut,
        )?;
        optimize_prepared_erased(&plan, 0, should_continue, &mut |_| {}, None, None)
    }

    /// All nondominated AR/bleed pairs for this fixed loadout and stat budget.
    pub fn evaluate_ar_bleed_frontier_with_cancel<F>(
        &self,
        request: &OptimizeRequest,
        should_continue: F,
    ) -> Result<Vec<ArBleedFrontierPoint>, SearchError>
    where
        F: Fn() -> bool + Sync,
    {
        self.evaluate_ar_bleed_frontier_with_cancel_erased(request, &should_continue)
    }

    fn evaluate_ar_bleed_frontier_with_cancel_erased(
        &self,
        request: &OptimizeRequest,
        should_continue: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<ArBleedFrontierPoint>, SearchError> {
        validate_reusable_loadout(&self.template, request, self.data)?;
        if !self.data.capabilities.status_buildup {
            return Err("selected profile does not provide status-buildup data".into());
        }
        if !should_continue() {
            return Err(SearchError::Cancelled);
        }
        let constraints = build_combat_constraints(request, self.data)?;
        let mut weapons = self.weapons.to_vec();
        for weapon in &mut weapons {
            weapon
                .aow_choices
                .retain(|choice| match request.aow_name.as_deref() {
                    Some(name) => choice
                        .skill_name
                        .is_some_and(|skill| skill.eq_ignore_ascii_case(name)),
                    None => choice.no_applied_ash || choice.skill_name.is_none(),
                });
        }
        if weapons.len() != 1 || weapons[0].aow_choices.len() != 1 || weapons[0].upgrades.len() != 1
        {
            return Err(
                "AR / bleed tradeoffs require one weapon, affinity, skill, and upgrade".into(),
            );
        }
        let mut fixed = request.clone();
        fixed.objective = OptimizeObjective::MaxAr;
        fixed.result_grouping = ResultGrouping::Loadout;
        fixed.top_k = 1;
        let evaluator = PreparedLoadoutEvaluator {
            template: fixed.clone(),
            data: self.data,
            weapons: Arc::from(weapons),
        };
        let other_capacity: u16 = (0..COMBAT_STAT_COUNT)
            .filter(|&stat| stat != STAT_ARC)
            .map(|stat| u16::from(constraints.maxs[stat] - constraints.mins[stat]))
            .sum();
        let min_spend = constraints.remaining_free.saturating_sub(other_capacity);
        let max_spend = constraints.remaining_free.min(u16::from(
            constraints.maxs[STAT_ARC] - constraints.mins[STAT_ARC],
        ));
        let mut should_continue_mut = should_continue;
        let candidates =
            match ar_bleed_candidates_with_reuse(&evaluator, &fixed, &mut should_continue_mut)? {
                Some(candidates) => candidates,
                None => {
                    let mut candidates = Vec::new();
                    // Coupled routes retain the ordinary solver's exhaustive path.
                    for spend in min_spend..=max_spend {
                        if !should_continue() {
                            return Err(SearchError::Cancelled);
                        }
                        fixed.locked_combat_stats[STAT_ARC] =
                            Some(constraints.mins[STAT_ARC] + spend as u8);
                        candidates.extend(
                            evaluator.evaluate_with_cancel_erased(&fixed, should_continue)?,
                        );
                    }
                    candidates
                }
            };
        build_ar_bleed_frontier(candidates, &mut should_continue_mut)
    }
}

fn build_ar_bleed_frontier(
    mut candidates: Vec<OptimizeResult>,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<Vec<ArBleedFrontierPoint>, SearchError> {
    candidates.sort_by(|a, b| {
        b.exact_key
            .ar_total
            .cmp(&a.exact_key.ar_total)
            .then_with(|| b.exact_key.bleed.cmp(&a.exact_key.bleed))
            .then_with(|| {
                if better_result(a, b) {
                    std::cmp::Ordering::Less
                } else if better_result(b, a) {
                    std::cmp::Ordering::Greater
                } else {
                    std::cmp::Ordering::Equal
                }
            })
    });
    let Some(first) = candidates.first() else {
        return Ok(Vec::new());
    };
    let max_ar = first.exact_key.ar_total.clone();
    let base_bleed = first.exact_key.bleed.clone();
    let mut best_bleed = None;
    let mut frontier = Vec::new();
    for result in candidates {
        if !should_continue() {
            return Err(SearchError::Cancelled);
        }
        if best_bleed
            .as_ref()
            .is_some_and(|best| result.exact_key.bleed <= *best)
        {
            continue;
        }
        best_bleed = Some(result.exact_key.bleed.clone());
        let loss = &max_ar - &result.exact_key.ar_total;
        frontier.push(ArBleedFrontierPoint {
            ar_loss: project(&loss)?,
            ar_loss_percent: if max_ar.is_zero() {
                0.0
            } else {
                project(&(&loss * model_coefficient(100.0)? / &max_ar))?
            },
            minimum_ar_loss_bps: minimum_ar_loss_bps(&loss, &max_ar)?,
            bleed_gain: project(&(&result.exact_key.bleed - &base_bleed))?,
            result,
        });
    }
    Ok(frontier)
}

fn ar_bleed_candidates_with_reuse(
    evaluator: &PreparedLoadoutEvaluator<'_>,
    request: &OptimizeRequest,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<Option<Vec<OptimizeResult>>, SearchError> {
    if !should_continue() {
        return Err(SearchError::Cancelled);
    }
    let prepared = &evaluator.weapons[0];
    let choice = &prepared.aow_choices[0];
    let upgrade = prepared.upgrades[0];
    let data = evaluator.data;
    let index = data.search_index();
    let Some(routes) = handled_route_set(
        choice,
        index,
        data,
        weapon_uses_two_handing(request, prepared.weapon),
    )?
    else {
        return Ok(None);
    };
    if routes
        .iter()
        .any(|route| !route.is_additive(routes.source_rows, data))
    {
        return Ok(None);
    }
    let constraints = build_combat_constraints(request, evaluator.data)?;
    let Some(search) = relevant_stat_search(request, data, constraints, prepared, choice) else {
        return Ok(Some(Vec::new()));
    };
    let maxima = formula_max_stats(&search, request, prepared.weapon);
    let ar_formula =
        crate::math::exact::compile_ar_formula(prepared.weapon, upgrade, data, maxima)?;
    let arc_capacity = search
        .remaining_free
        .min(u16::from(search.maxs[STAT_ARC] - search.mins[STAT_ARC]));
    let mut best: Vec<Option<ObjectiveAllocation>> = vec![None; usize::from(arc_capacity) + 1];
    let mut other = search;
    other.active[STAT_ARC] = false;
    other.maxs[STAT_ARC] = other.mins[STAT_ARC];
    let budget = usize::from(other.max_active_spend());
    let route_list: Vec<Option<ScalarRouteRef<'_, '_>>> = if routes.is_empty() {
        vec![None]
    } else {
        routes
            .iter()
            .map(|route| Some(routes.view(route)))
            .collect()
    };
    for route in route_list {
        if !should_continue() {
            return Err(SearchError::Cancelled);
        }
        let route_formula = route
            .map(|route| {
                crate::math::exact::compile_scalar_route_formula(
                    route,
                    prepared.weapon,
                    upgrade,
                    request.damage_multiplier(),
                    data,
                    maxima,
                )
            })
            .transpose()?;
        let evaluate = |combat| {
            evaluate_allocation_with_formulas(
                combat,
                request,
                prepared,
                choice,
                upgrade,
                route,
                data,
                Some(&ar_formula),
                route_formula.as_ref(),
            )
        };
        let base = evaluate(search.mins)?.key.components();
        let mut deltas = std::array::from_fn(|_| Vec::new());
        for stat in 0..COMBAT_STAT_COUNT {
            if !other.active[stat] {
                continue;
            }
            let cap = usize::from(other.maxs[stat] - other.mins[stat]).min(budget);
            for add in 0..=cap {
                if !should_continue() {
                    return Err(SearchError::Cancelled);
                }
                let mut combat = search.mins;
                combat[stat] += add as u8;
                let value = evaluate(combat)?.key.components();
                deltas[stat].push(std::array::from_fn(|component| {
                    &value[component] - &base[component]
                }));
            }
        }
        // ARC contributes a constant key at each slice. All remaining deltas,
        // including route ties, are shared; ranks remain comparable across spends.
        let solved = exact_dp::solve_exact_compact::<KEY>(
            &std::array::from_fn(|_| ExactRational::zero()),
            &deltas,
            other.mins,
            other.active,
            budget,
            false,
            None,
            true,
            should_continue,
        )?;
        for arc_spend in 0..=arc_capacity {
            if !should_continue() {
                return Err(SearchError::Cancelled);
            }
            let mut slice = other;
            slice.remaining_free -= arc_spend;
            slice.mins[STAT_ARC] += arc_spend as u8;
            slice.maxs[STAT_ARC] = slice.mins[STAT_ARC];
            let mut winner = None;
            for spent in slice.min_active_spend()..=slice.max_active_spend() {
                if !should_continue() {
                    return Err(SearchError::Cancelled);
                }
                let Some(mut combat) = solved.combat[usize::from(spent)] else {
                    continue;
                };
                combat[STAT_ARC] = slice.mins[STAT_ARC];
                fill_inactive_stats(&slice, &mut combat, slice.remaining_free - spent);
                let rank = solved.ranks[usize::from(spent)].expect("reachable DP rank");
                if winner.is_none_or(|(current_rank, current_combat)| {
                    rank > current_rank || rank == current_rank && combat < current_combat
                }) {
                    winner = Some((rank, combat));
                }
            }
            if let Some((_, combat)) = winner {
                let candidate = evaluate(combat)?;
                let current = &mut best[usize::from(arc_spend)];
                if current
                    .as_ref()
                    .is_none_or(|current| better_objective_allocation(&candidate, current))
                {
                    *current = Some(candidate);
                }
            }
        }
    }
    best.into_iter()
        .flatten()
        .map(|value| {
            let candidate = ScoredCandidate {
                prepared_idx: 0,
                aow_idx: 0,
                upgrade,
                stats: stats_with_combat(request.current_stats, value.combat),
                metric: metric_from_allocation(&value)?,
                key: value.key,
                route_id: value.route_id,
            };
            materialize_scored_candidate(
                candidate,
                request,
                data,
                &evaluator.weapons,
                request.damage_multiplier(),
                should_continue,
            )
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

impl PreparedUpgradeSeriesEvaluator<'_> {
    pub fn evaluate_with_cancel<F>(
        &self,
        request: &OptimizeRequest,
        max_upgrade: u8,
        mut should_continue: F,
    ) -> Result<Vec<OptimizeResult>, SearchError>
    where
        F: FnMut() -> bool + Send,
    {
        self.evaluate_with_cancel_erased(request, max_upgrade, &mut should_continue)
    }

    fn evaluate_with_cancel_erased(
        &self,
        request: &OptimizeRequest,
        max_upgrade: u8,
        should_continue: &mut dyn FnMut() -> bool,
    ) -> Result<Vec<OptimizeResult>, SearchError> {
        validate_reusable_loadout(&self.template, request, self.data)?;
        if request.locked_combat_stats.iter().any(Option::is_none) {
            return Err("upgrade series evaluation requires exact combat stats".into());
        }
        let constraints = build_combat_constraints(request, self.data)?;
        let [str_stat, dex, int_stat, fai, arc] = constraints.mins;
        let stats = Stats {
            str: str_stat,
            dex,
            int: int_stat,
            fai,
            arc,
            ..request.current_stats
        };
        let mut rows = Vec::new();
        for upgrade in 0..=max_upgrade {
            if !should_continue() {
                return Err(SearchError::Cancelled);
            }
            if let Some(row) = evaluate_fixed_loadout_upgrade(
                request,
                self.data,
                &self.weapons,
                upgrade,
                stats,
                should_continue,
            )? {
                rows.push(row);
            }
        }
        Ok(rows)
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

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct DpSearchShape {
    mins: [u8; COMBAT_STAT_COUNT],
    maxs: [u8; COMBAT_STAT_COUNT],
    active: [bool; COMBAT_STAT_COUNT],
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct PrimaryDpCacheKey {
    shape: DpSearchShape,
    prepared_idx: usize,
    upgrade: u8,
    effect_key: [u32; 9],
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum DpCacheStage {
    /// A skill route's first-stage table, which restricts its final one.
    RoutePrimary { route_id: Arc<str> },
    Final {
        route_id: Option<Arc<str>>,
        allowed: bool,
    },
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct RouteDpCacheKey {
    shape: DpSearchShape,
    prepared_idx: usize,
    aow_idx: usize,
    upgrade: u8,
    stage: DpCacheStage,
}

type DpAdditions = exact_dp::DpAdditions;

struct CachedDpResult {
    combat: Vec<Option<[u8; COMBAT_STAT_COUNT]>>,
    additions: Arc<DpAdditions>,
    ranks: Arc<Vec<Option<usize>>>,
}

enum DpSolve {
    Owned(exact_dp::CompactDpResult),
    Shared(Arc<CachedDpResult>),
}

impl DpSolve {
    fn combat(&self) -> &[Option<[u8; COMBAT_STAT_COUNT]>] {
        match self {
            Self::Owned(result) => &result.combat,
            Self::Shared(result) => &result.combat,
        }
    }

    fn additions(&self) -> &DpAdditions {
        match self {
            Self::Owned(result) => &result.additions,
            Self::Shared(result) => result.additions.as_ref(),
        }
    }

    fn ranks(&self) -> &[Option<usize>] {
        match self {
            Self::Owned(result) => &result.ranks,
            Self::Shared(result) => result.ranks.as_ref(),
        }
    }

    fn into_shared_parts(self) -> (Arc<DpAdditions>, Arc<Vec<Option<usize>>>) {
        match self {
            Self::Owned(result) => (Arc::new(result.additions), Arc::new(result.ranks)),
            Self::Shared(result) => (result.additions.clone(), result.ranks.clone()),
        }
    }
}

/// Tables shared by the levels and workers of one range. Every entry is a pure function of its
/// key, so a lookup that races with an insert at worst solves the same table twice.
struct DpReuse {
    max_searches: HashMap<DpSearchShape, RelevantStatSearch>,
    solved_primary: Mutex<HashMap<PrimaryDpCacheKey, Arc<CachedDpResult>>>,
    primary_prep: Mutex<HashMap<PrimaryDpCacheKey, Arc<PrimaryPreparation>>>,
    solved_route: Mutex<HashMap<RouteDpCacheKey, Arc<CachedDpResult>>>,
}

/// A poisoned lock means a worker panicked, so it is an error here as everywhere else.
fn locked<T>(mutex: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>, String> {
    mutex
        .lock()
        .map_err(|_| "failed to lock shared DP tables".to_string())
}

impl DpReuse {
    fn from_plan(plan: &PreparedSearchPlan<'_>) -> Self {
        let mut max_searches = HashMap::new();
        for group in &plan.groups {
            max_searches
                .entry(group.search.shape())
                .and_modify(|current: &mut RelevantStatSearch| {
                    if group.search.remaining_free > current.remaining_free {
                        *current = group.search;
                    }
                })
                .or_insert(group.search);
        }
        Self {
            max_searches,
            solved_primary: Mutex::new(HashMap::new()),
            primary_prep: Mutex::new(HashMap::new()),
            solved_route: Mutex::new(HashMap::new()),
        }
    }

    fn cached_primary(
        &self,
        key: &PrimaryDpCacheKey,
    ) -> Result<Option<Arc<CachedDpResult>>, String> {
        Ok(locked(&self.solved_primary)?.get(key).cloned())
    }

    fn cached_primary_prep(
        &self,
        key: &PrimaryDpCacheKey,
    ) -> Result<Option<Arc<PrimaryPreparation>>, String> {
        Ok(locked(&self.primary_prep)?.get(key).cloned())
    }

    fn insert_primary_prep(
        &self,
        key: PrimaryDpCacheKey,
        prep: Arc<PrimaryPreparation>,
    ) -> Result<(), String> {
        locked(&self.primary_prep)?.insert(key, prep);
        Ok(())
    }

    fn cached_route(&self, key: &RouteDpCacheKey) -> Result<Option<Arc<CachedDpResult>>, String> {
        Ok(locked(&self.solved_route)?.get(key).cloned())
    }

    fn max_search(&self, search: &RelevantStatSearch) -> Option<RelevantStatSearch> {
        let max_search = self.max_searches.get(&search.shape())?;
        (max_search.remaining_free >= search.remaining_free).then_some(*max_search)
    }

    #[allow(clippy::too_many_arguments)]
    fn solve_primary<const N: usize>(
        &self,
        key: PrimaryDpCacheKey,
        base: &[ExactRational; N],
        deltas: &[Vec<[ExactRational; N]>; COMBAT_STAT_COUNT],
        mins: [u8; COMBAT_STAT_COUNT],
        active: [bool; COMBAT_STAT_COUNT],
        budget: usize,
        should_continue: &mut dyn FnMut() -> bool,
    ) -> Result<Arc<CachedDpResult>, SearchError> {
        if let Some(result) = self.cached_primary(&key)? {
            if !should_continue() {
                return Err(SearchError::Cancelled);
            }
            return Ok(result);
        }
        let result = exact_dp::solve_exact_compact(
            base,
            deltas,
            mins,
            active,
            budget,
            true,
            None,
            true,
            should_continue,
        )?;
        let result = Arc::new(CachedDpResult {
            combat: result.combat,
            additions: Arc::new(result.additions),
            ranks: Arc::new(result.ranks),
        });
        Ok(Arc::clone(
            locked(&self.solved_primary)?.entry(key).or_insert(result),
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn solve_route<const N: usize>(
        &self,
        key: RouteDpCacheKey,
        base: &[ExactRational; N],
        deltas: &[Vec<[ExactRational; N]>; COMBAT_STAT_COUNT],
        mins: [u8; COMBAT_STAT_COUNT],
        active: [bool; COMBAT_STAT_COUNT],
        budget: usize,
        primary_only: bool,
        allowed: Option<&DpAdditions>,
        should_continue: &mut dyn FnMut() -> bool,
    ) -> Result<Arc<CachedDpResult>, SearchError> {
        if let Some(result) = self.cached_route(&key)? {
            if !should_continue() {
                return Err(SearchError::Cancelled);
            }
            return Ok(result);
        }
        let result = exact_dp::solve_exact_compact(
            base,
            deltas,
            mins,
            active,
            budget,
            primary_only,
            allowed,
            true,
            should_continue,
        )?;
        let result = Arc::new(CachedDpResult {
            combat: result.combat,
            additions: Arc::new(result.additions),
            ranks: Arc::new(result.ranks),
        });
        Ok(Arc::clone(
            locked(&self.solved_route)?.entry(key).or_insert(result),
        ))
    }
}

fn primary_dp_cache_key(
    reuse: Option<&DpReuse>,
    search: &RelevantStatSearch,
    prepared_idx: usize,
    upgrade: u8,
    effect_key: [u32; 9],
) -> Option<PrimaryDpCacheKey> {
    reuse
        .and_then(|reuse| reuse.max_search(search))
        .map(|_| PrimaryDpCacheKey {
            shape: search.shape(),
            prepared_idx,
            upgrade,
            effect_key,
        })
}

fn route_dp_cache_key(
    reuse: Option<&DpReuse>,
    search: &RelevantStatSearch,
    prepared_idx: usize,
    aow_idx: usize,
    upgrade: u8,
    stage: DpCacheStage,
) -> Option<RouteDpCacheKey> {
    reuse
        .and_then(|reuse| reuse.max_search(search))
        .map(|_| RouteDpCacheKey {
            shape: search.shape(),
            prepared_idx,
            aow_idx,
            upgrade,
            stage,
        })
}

#[allow(clippy::too_many_arguments)]
fn solve_primary_with_reuse<const N: usize>(
    reuse: Option<&DpReuse>,
    key: Option<PrimaryDpCacheKey>,
    base: &[ExactRational; N],
    deltas: &[Vec<[ExactRational; N]>; COMBAT_STAT_COUNT],
    mins: [u8; COMBAT_STAT_COUNT],
    active: [bool; COMBAT_STAT_COUNT],
    budget: usize,
    need_ranks: bool,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<DpSolve, SearchError> {
    match (reuse, key) {
        (Some(reuse), Some(key)) => Ok(DpSolve::Shared(reuse.solve_primary(
            key,
            base,
            deltas,
            mins,
            active,
            budget,
            should_continue,
        )?)),
        _ => {
            let result = exact_dp::solve_exact_compact(
                base,
                deltas,
                mins,
                active,
                budget,
                true,
                None,
                need_ranks,
                should_continue,
            )?;
            Ok(DpSolve::Owned(result))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn solve_route_with_reuse<const N: usize>(
    reuse: Option<&DpReuse>,
    key: Option<RouteDpCacheKey>,
    base: &[ExactRational; N],
    deltas: &[Vec<[ExactRational; N]>; COMBAT_STAT_COUNT],
    mins: [u8; COMBAT_STAT_COUNT],
    active: [bool; COMBAT_STAT_COUNT],
    budget: usize,
    primary_only: bool,
    allowed: Option<&DpAdditions>,
    need_ranks: bool,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<DpSolve, SearchError> {
    match (reuse, key) {
        (Some(reuse), Some(key)) => Ok(DpSolve::Shared(reuse.solve_route(
            key,
            base,
            deltas,
            mins,
            active,
            budget,
            primary_only,
            allowed,
            should_continue,
        )?)),
        _ => {
            let result = exact_dp::solve_exact_compact(
                base,
                deltas,
                mins,
                active,
                budget,
                primary_only,
                allowed,
                need_ranks,
                should_continue,
            )?;
            Ok(DpSolve::Owned(result))
        }
    }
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

struct SharedCutoff<'a> {
    candidates: &'a Mutex<Vec<ScoredCandidate>>,
    version: &'a AtomicU64,
}

impl SharedCutoff<'_> {
    fn refresh(
        &self,
        plan: &PreparedSearchPlan<'_>,
        unit: SearchWorkUnit,
        group_mode: ResultGroupMode,
        local_version: &mut u64,
        cutoff: &mut Option<ObjectiveKey>,
    ) -> Result<(), String> {
        let current_version = self.version.load(Ordering::Acquire);
        if current_version == *local_version {
            return Ok(());
        }
        let shared = self
            .candidates
            .lock()
            .map_err(|_| "failed to lock parallel top-K candidates".to_string())?;
        if let Some(next) = score_cutoff(plan, unit, &shared, group_mode)
            && cutoff.as_ref().is_none_or(|existing| next > existing)
        {
            *cutoff = Some(next.clone());
        }
        *local_version = current_version;
        Ok(())
    }
}

struct CachedArBound {
    box_base: OnceLock<Result<ExactRational, String>>,
    uch_base: OnceLock<Option<ScaledBound>>,
}

struct ArBoundCache {
    offsets: Vec<usize>,
    slots: Vec<CachedArBound>,
}

impl ArBoundCache {
    fn new(plan: &PreparedSearchPlan<'_>) -> Self {
        let mut offsets = Vec::with_capacity(plan.groups.len());
        let mut total = 0_usize;
        for group in &plan.groups {
            offsets.push(total);
            total += plan.weapons[group.prepared_idx].upgrades.len();
        }
        let slots = (0..total)
            .map(|_| CachedArBound {
                box_base: OnceLock::new(),
                uch_base: OnceLock::new(),
            })
            .collect();
        Self { offsets, slots }
    }

    fn slot(&self, group_idx: usize, upgrade_idx: usize) -> &CachedArBound {
        &self.slots[self.offsets[group_idx] + upgrade_idx]
    }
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

/// Test oracle for the DP search.
#[cfg(test)]
fn search_work_unit_exhaustive<P>(
    plan: &PreparedSearchPlan<'_>,
    unit: SearchWorkUnit,
    group_mode: ResultGroupMode,
    progress: &mut P,
) -> Result<Vec<ScoredCandidate>, SearchError>
where
    P: SearchProgress,
{
    let request = &plan.request;
    let group = &plan.groups[unit.group_idx];
    let prepared = &plan.weapons[group.prepared_idx];
    let aow_indices = &plan.group_aow_indices(group)[unit.aow_start..unit.aow_end];
    let mut candidates = Vec::new();
    let mut visit_result: Result<(), SearchError> = Ok(());

    let mut current_combat = group.search.mins;
    group.search.visit(&mut current_combat, |combat| {
        if progress.is_cancelled() {
            visit_result = Err(SearchError::Cancelled);
            return false;
        }
        let mut stats = request.current_stats;
        stats.str = combat[STAT_STR];
        stats.dex = combat[STAT_DEX];
        stats.int = combat[STAT_INT];
        stats.fai = combat[STAT_FAI];
        stats.arc = combat[STAT_ARC];

        let effective_str_value = effective_str_for_weapon(request, prepared.weapon, stats.str);

        if !meets_requirements(prepared.weapon, effective_str_value, &stats) {
            let skipped = (prepared.upgrades.len() * aow_indices.len()) as u64;
            if let Err(err) = progress.advance(skipped, 0, None) {
                visit_result = Err(err);
                return false;
            }
            return true;
        }

        for upgrade in &prepared.upgrades {
            for &aow_idx in aow_indices {
                let candidate = match exact_candidate(
                    request,
                    plan.data,
                    &plan.weapons,
                    group.prepared_idx,
                    aow_idx as usize,
                    *upgrade,
                    stats,
                ) {
                    Ok(candidate) => candidate,
                    Err(error) => {
                        visit_result = Err(error);
                        return false;
                    }
                };
                if let Err(error) = progress.advance(1, 1, Some(candidate.metric.score)) {
                    visit_result = Err(error);
                    return false;
                }
                if request.objective.scores_skill() && candidate.key.score <= ExactRational::zero()
                {
                    continue;
                }
                if !could_enter_scored_top_k(&candidates, &candidate, request.top_k) {
                    continue;
                }
                push_scored_top_k(
                    &mut candidates,
                    candidate,
                    &plan.weapons,
                    group_mode,
                    request.top_k,
                );
            }
        }
        true
    });
    visit_result.as_ref().map_err(Clone::clone)?;
    progress.finish()?;

    Ok(candidates)
}

fn compute_unit_max_buff(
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

fn choice_ar_buff(choice: &AowChoice<'_>, physical_only: bool) -> Result<ExactRational, String> {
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
struct LocalArBound {
    box_base: Option<ExactRational>,
    uch_base: Option<Option<ScaledBound>>,
}

#[allow(clippy::too_many_arguments)]
fn ar_upgrade_pruned_two_stage(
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
struct BleedArcTable {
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
    fn first_qualifying_arc(&self, cutoff: &ExactRational) -> Option<u8> {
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

struct BleedEffectBucket<'a> {
    effect: [u32; 4],
    sample_aow: Option<&'a Aow>,
    max: ExactRational,
    /// Populated eagerly when the bleed curve is not verified non-decreasing, or lazily on
    /// demand when pointwise dominance compares >= 2 surviving buckets.
    table: Option<BleedArcTable>,
    max_buff: ExactRational,
}

impl<'a> BleedEffectBucket<'a> {
    fn ensure_table(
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
fn build_bleed_effect_buckets<'a>(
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
fn mark_dominated_bleed_buckets(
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

fn has_multiple_bleed_effects(prepared: &PreparedWeapon<'_>, aow_indices: &[usize]) -> bool {
    let Some(&first_idx) = aow_indices.first() else {
        return false;
    };
    let first = bleed_effect_key(&prepared.aow_choices[first_idx]);
    aow_indices[1..]
        .iter()
        .any(|&idx| bleed_effect_key(&prepared.aow_choices[idx]) != first)
}

fn bleed_effect_key(choice: &AowChoice<'_>) -> [u32; 4] {
    primary_effect_key(choice)[5..]
        .try_into()
        .expect("four bleed effect fields")
}

fn flat_ar_dominance_applies(group_mode: ResultGroupMode, request: &OptimizeRequest) -> bool {
    (matches!(group_mode, ResultGroupMode::WeaponOnly) || request.top_k == 1)
        && request.damage_multiplier() > 0.0
        && request.objective.scores_ar()
}

fn retain_undominated_flat_ar_aows(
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

enum UpgradeFlags {
    Inline([bool; 26]),
    Heap(Vec<bool>),
}

impl UpgradeFlags {
    fn new(len: usize) -> Self {
        if len <= 26 {
            Self::Inline([false; 26])
        } else {
            Self::Heap(vec![false; len])
        }
    }

    fn get(&self, idx: usize) -> bool {
        match self {
            Self::Inline(arr) => arr[idx],
            Self::Heap(vec) => vec[idx],
        }
    }

    fn set(&mut self, idx: usize) {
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
fn bleed_tie_ar_pruned_from_buckets(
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

#[cfg(test)]
#[cfg(test)]
fn search_dp_work_unit<P>(
    plan: &PreparedSearchPlan<'_>,
    unit: SearchWorkUnit,
    group_mode: ResultGroupMode,
    progress: &mut P,
    cutoff: Option<&ObjectiveKey>,
    reuse: Option<&DpReuse>,
) -> Result<Vec<ScoredCandidate>, SearchError>
where
    P: SearchProgress,
{
    let mut route_cache = ReusableRouteBoundCache::default();
    search_dp_work_unit_inner(
        plan,
        unit,
        group_mode,
        progress,
        cutoff,
        None,
        None,
        reuse,
        &mut route_cache,
    )
}

#[allow(clippy::too_many_arguments)]
fn search_dp_work_unit_inner<'a, P>(
    plan: &PreparedSearchPlan<'a>,
    unit: SearchWorkUnit,
    group_mode: ResultGroupMode,
    progress: &mut P,
    cutoff: Option<&ObjectiveKey>,
    shared_cutoff: Option<&SharedCutoff<'_>>,
    ar_bound_cache: Option<&ArBoundCache>,
    reuse: Option<&DpReuse>,
    route_cache: &mut ReusableRouteBoundCache<'a>,
) -> Result<Vec<ScoredCandidate>, SearchError>
where
    P: SearchProgress,
{
    let request = &plan.request;
    let group = &plan.groups[unit.group_idx];
    let prepared = &plan.weapons[group.prepared_idx];
    let aow_indices = &plan.group_aow_indices(group)[unit.aow_start..unit.aow_end];
    let reused_search = reuse.and_then(|reuse| reuse.max_search(&group.search));
    let dp_search = reused_search.as_ref().unwrap_or(&group.search);
    let skill_objective = request.objective.scores_skill();
    let mut live_cutoff: Option<ObjectiveKey> = None;
    let mut local_cutoff_version = 0_u64;
    if let Some(shared) = shared_cutoff {
        shared.refresh(
            plan,
            unit,
            group_mode,
            &mut local_cutoff_version,
            &mut live_cutoff,
        )?;
    }
    let current_cutoff = if shared_cutoff.is_some() {
        live_cutoff.as_ref()
    } else {
        cutoff
    };
    // A unit compares upgrades only when every one of its Ashes has positive routes.
    if skill_objective
        && let (RangeRouteBounds::Recorded(record), Some(cutoff)) =
            (&plan.route_bounds, current_cutoff)
        && let Some(bounds) = aow_indices
            .iter()
            .map(|&aow_idx| record.ashes.get(&(group.prepared_idx, aow_idx as usize)))
            .collect::<Option<Vec<_>>>()
        && bounds.iter().all(|bound| bound.largest < cutoff.score)
        && (bounds.iter().all(|bound| bound.positive_routes)
            || bounds.iter().all(|bound| bound.every_upgrade))
    {
        progress.advance(unit.candidate_count, unit.candidate_count, None)?;
        progress.finish()?;
        return Ok(Vec::new());
    }

    let two_handing = weapon_uses_two_handing(request, prepared.weapon);
    let damage_multiplier_f32 = request.damage_multiplier();
    let world_multiplier = model_coefficient(damage_multiplier_f32)?;
    let wm_q24 = f32_world_multiplier_q24(damage_multiplier_f32);
    let max_ar_obj = matches!(
        request.objective,
        OptimizeObjective::MaxAr | OptimizeObjective::MaxPhysicalAr
    );
    let physical_only = matches!(request.objective, OptimizeObjective::MaxPhysicalAr);
    let mut curve_maxima = std::array::from_fn(|_| std::array::from_fn(|_| None));
    let mut buff_upper: Option<ExactRational> = None;
    let mut local_ar_bounds: Vec<LocalArBound> = Vec::new();
    let mut pre_pruned_upgrades: Option<UpgradeFlags> = None;

    // For MaxAr / MaxPhysicalAr, run two-stage box -> UCH AR pruning BEFORE buffP or
    // lazy scalar-route compilation so pruned weapons never touch Ash route tables.
    if max_ar_obj && let Some(bound) = current_cutoff {
        local_ar_bounds.resize(prepared.upgrades.len(), LocalArBound::default());
        let flags = pre_pruned_upgrades.insert(UpgradeFlags::new(prepared.upgrades.len()));
        let max_buff = compute_unit_max_buff(prepared, aow_indices, physical_only)?;
        let mut any_survives = false;
        let mut prev_pruned = false;
        let mut ar_curves_nonnegative: Option<bool> = None;
        for (upgrade_idx, &upgrade) in prepared.upgrades.iter().enumerate().rev() {
            if prev_pruned
                && damage_multiplier_f32 >= 0.0
                && prepared
                    .inputs_dominated_by_next
                    .get(upgrade_idx)
                    .unwrap_or(false)
                && *ar_curves_nonnegative.get_or_insert_with(|| {
                    let mut mins = group.search.mins.map(u16::from);
                    let maxima = formula_max_stats(&group.search, request, prepared.weapon);
                    mins[0] =
                        effective_str_for_weapon(request, prepared.weapon, group.search.mins[0]);
                    weapon_ar_dominance_inputs_nonnegative(
                        prepared.weapon,
                        plan.data,
                        mins,
                        maxima,
                        physical_only,
                    )
                })
            {
                flags.set(upgrade_idx);
                continue;
            }
            let shared_slot = ar_bound_cache.map(|cache| cache.slot(unit.group_idx, upgrade_idx));
            if ar_upgrade_pruned_two_stage(
                &group.search,
                request,
                prepared,
                upgrade,
                plan.data,
                two_handing,
                physical_only,
                &max_buff,
                &world_multiplier,
                &bound.score,
                &mut curve_maxima,
                &mut local_ar_bounds[upgrade_idx],
                shared_slot,
            )? {
                flags.set(upgrade_idx);
                prev_pruned = true;
            } else {
                any_survives = true;
                break;
            }
        }
        buff_upper = Some(max_buff);
        if !any_survives {
            progress.advance(unit.candidate_count, unit.candidate_count, None)?;
            progress.finish()?;
            return Ok(Vec::new());
        }
    }

    let mut candidates: Vec<ScoredCandidate> =
        Vec::with_capacity(request.top_k.min(aow_indices.len()));
    let mut retained_aow_indices: Vec<usize> = if flat_ar_dominance_applies(group_mode, request) {
        let original_count = aow_indices.len();
        let retained = if aow_indices.len() == (group.aow_range.1 - group.aow_range.0) as usize
            && let Some(cell) = group.retained_aow_indices.as_ref()
        {
            if let Some(cached) = cell.get() {
                cached.to_vec()
            } else {
                let computed = retain_undominated_flat_ar_aows(prepared, aow_indices, request)?;
                let _ = cell.set(Arc::from(computed.as_slice()));
                computed
            }
        } else {
            retain_undominated_flat_ar_aows(prepared, aow_indices, request)?
        };
        let skipped = group
            .search
            .candidate_count
            .saturating_mul((original_count - retained.len()) as u64)
            .saturating_mul(prepared.upgrades.len() as u64);
        progress.advance(skipped, skipped, None)?;
        retained
    } else {
        aow_indices.iter().map(|&idx| idx as usize).collect()
    };

    let search_raw_mins = group.search.mins.map(u16::from);
    let search_raw_maxs: [u16; COMBAT_STAT_COUNT] = std::array::from_fn(|stat| {
        u16::from(group.search.mins[stat])
            + u16::from(group.search.maxs[stat] - group.search.mins[stat])
                .min(group.search.remaining_free)
    });
    let search_eff_str_min =
        effective_str_for_weapon(request, prepared.weapon, group.search.mins[0]);
    let search_eff_str_max =
        effective_str_for_weapon(request, prepared.weapon, search_raw_maxs[0] as u8);
    let search_caps: [u8; COMBAT_STAT_COUNT] =
        std::array::from_fn(|i| group.search.maxs[i] - group.search.mins[i]);
    let search_exact_maxs = formula_max_stats(&group.search, request, prepared.weapon);
    let bleed_lo = search_raw_mins[STAT_ARC] as u8;
    let bleed_hi = search_exact_maxs[STAT_ARC] as u8;
    let bleed_dominance = request.objective == OptimizeObjective::BleedThenAr
        && damage_multiplier_f32 > 0.0
        && (matches!(group_mode, ResultGroupMode::WeaponOnly) || request.top_k == 1);
    let bleed_base_stats = stats_with_combat(request.current_stats, group.search.mins);

    // For single-upgrade BleedThenAr searches, check bleed buckets before compiling scalar
    // routes so dominated or below-cutoff bleed-effect buckets never compile routes or solve DP.
    let mut pre_bleed_buckets: Option<Vec<BleedEffectBucket<'_>>> = None;
    if request.objective == OptimizeObjective::BleedThenAr && prepared.upgrades.len() == 1 {
        let need_buckets = current_cutoff.is_some()
            || (bleed_dominance && has_multiple_bleed_effects(prepared, &retained_aow_indices));
        if need_buckets {
            let mut buckets = build_bleed_effect_buckets(
                prepared,
                &retained_aow_indices,
                prepared.upgrades[0],
                bleed_base_stats,
                bleed_lo,
                bleed_hi,
                plan.data,
            )?;
            let mut drop_mask = vec![false; buckets.len()];
            if let Some(bound) = current_cutoff {
                for (dropped, bucket) in drop_mask.iter_mut().zip(&buckets) {
                    if bucket.max < bound.score {
                        *dropped = true;
                    }
                }
            }
            if bleed_dominance {
                mark_dominated_bleed_buckets(
                    &mut buckets,
                    &mut drop_mask,
                    prepared.weapon,
                    prepared.upgrades[0],
                    bleed_base_stats,
                    bleed_lo,
                    bleed_hi,
                    plan.data,
                )?;
            }
            if drop_mask.iter().any(|&d| d) {
                let mut idx = 0;
                buckets.retain(|_| {
                    let keep = !drop_mask[idx];
                    idx += 1;
                    keep
                });
                let original_count = retained_aow_indices.len();
                retained_aow_indices.retain(|&aow_idx| {
                    let effect = bleed_effect_key(&prepared.aow_choices[aow_idx]);
                    buckets.iter().any(|bucket| bucket.effect == effect)
                });
                let skipped = group
                    .search
                    .candidate_count
                    .saturating_mul((original_count - retained_aow_indices.len()) as u64);
                progress.advance(skipped, skipped, None)?;
                if retained_aow_indices.is_empty() {
                    progress.finish()?;
                    return Ok(Vec::new());
                }
            }
            pre_bleed_buckets = Some(buckets);
        }
    }

    let index = plan.data.search_index();
    let has_multi_bleed_routes =
        bleed_dominance && has_multiple_bleed_effects(prepared, &retained_aow_indices);
    let mut route_sets = Vec::with_capacity(retained_aow_indices.len());
    for aow_idx in retained_aow_indices {
        progress.poll()?;
        // Choices with unmodeled per-hit attack power are dropped during preparation.
        let routes = handled_route_set(
            &prepared.aow_choices[aow_idx],
            index,
            plan.data,
            two_handing,
        )?
        .ok_or_else(|| "supported per-hit attack-power effect is not implemented".to_string())?;
        route_sets.push((aow_idx, routes));
    }

    let search_domain_key: RouteBoundDomainKey = (
        search_raw_mins,
        search_raw_maxs,
        search_eff_str_min,
        search_eff_str_max,
        search_exact_maxs,
        two_handing,
    );
    let share_primary = group.search.remaining_free > 0 && request.objective.scores_ar();
    // Higher upgrades usually score best, so visiting them first lets the weapon-best bound
    // below skip lower levels early. Ranking is a total order, so visit order never changes
    // which candidate wins.
    let search_p_min = usize::from(group.search.min_active_spend());
    let search_p_max = usize::from(group.search.max_active_spend());
    let record_routes = matches!(plan.route_bounds, RangeRouteBounds::Record(_));
    let uch_route_p_min = if record_routes { 0 } else { search_p_min };

    // A lower upgrade whose every key component is pointwise at most the next higher one's
    // ranks below it: equal keys rank the higher upgrade first. With weapon grouping it cannot
    // place, since that upgrade was solved, pruned strictly below the threshold, or skipped the
    // same way. With loadout grouping each upgrade is its own group, so it cannot place below
    // `top_k` dominating upgrades; otherwise each Ash's result at the higher upgrade bounds it.
    let compare_upgrades = prepared.upgrades.len() > 1
        && damage_multiplier_f32 >= 0.0
        && route_sets
            .iter()
            .all(|(_, routes)| routes.all_positive_corrections(plan.data));
    let max_arc = formula_max_stats(dp_search, request, prepared.weapon)[STAT_ARC];
    let mut arc_nonnegative = None;
    let mut dominating_upgrades = 0;
    let mut upper_keys: Vec<Option<UpgradeBound>> = route_sets.iter().map(|_| None).collect();
    let recording = skill_objective && record_routes;
    let mut recorded_bounds = Vec::new();
    let mut recorded_hulls: Vec<(RouteBoundKey, RecordedRouteHull)> = Vec::new();
    // Per Ash: its largest route bound, the upgrades it was solved at, and those at which
    // every route was bounded.
    let mut ash_bounds = if recording {
        vec![(ExactRational::zero(), 0_usize, 0_usize); route_sets.len()]
    } else {
        Vec::new()
    };
    for (upgrade_idx, &upgrade) in prepared.upgrades.iter().enumerate().rev() {
        let mut cached_ar_formula: Option<crate::math::exact::ExactArFormula> = None;
        if let Some(shared) = shared_cutoff {
            shared.refresh(
                plan,
                unit,
                group_mode,
                &mut local_cutoff_version,
                &mut live_cutoff,
            )?;
        }
        let dominated = compare_upgrades
            && prepared
                .inputs_dominated_by_next
                .get(upgrade_idx)
                .is_some_and(|dominated| dominated)
            && *arc_nonnegative.get_or_insert_with(|| {
                crate::math::exact::arc_status_curve_nonnegative(
                    prepared.weapon,
                    max_arc,
                    plan.data,
                )
            });
        dominating_upgrades = if dominated {
            dominating_upgrades + 1
        } else {
            0
        };
        if (dominated
            && (matches!(group_mode, ResultGroupMode::WeaponOnly)
                || dominating_upgrades >= request.top_k))
            || pre_pruned_upgrades
                .as_ref()
                .is_some_and(|flags| flags.get(upgrade_idx))
        {
            let count = group
                .search
                .candidate_count
                .saturating_mul(route_sets.len() as u64);
            progress.advance(count, count, None)?;
            continue;
        }
        let current_cutoff = if shared_cutoff.is_some() {
            live_cutoff.as_ref()
        } else {
            cutoff
        };
        if let Some(bound) = current_cutoff.max(unit_cutoff(&candidates, group_mode, request.top_k))
            && max_ar_obj
        {
            let max_buff = match &buff_upper {
                Some(buff) => buff.clone(),
                None => {
                    let buff = compute_unit_max_buff(prepared, aow_indices, physical_only)?;
                    buff_upper = Some(buff.clone());
                    buff
                }
            };
            if local_ar_bounds.is_empty() {
                local_ar_bounds.resize(prepared.upgrades.len(), LocalArBound::default());
            }
            let shared_slot = ar_bound_cache.map(|cache| cache.slot(unit.group_idx, upgrade_idx));
            if ar_upgrade_pruned_two_stage(
                &group.search,
                request,
                prepared,
                upgrade,
                plan.data,
                two_handing,
                physical_only,
                &max_buff,
                &world_multiplier,
                &bound.score,
                &mut curve_maxima,
                &mut local_ar_bounds[upgrade_idx],
                shared_slot,
            )? {
                let count = group
                    .search
                    .candidate_count
                    .saturating_mul(route_sets.len() as u64);
                progress.advance(count, count, None)?;
                continue;
            }
        }
        let mut pruned_bleed_effects: Vec<[u32; 4]> = Vec::new();
        if request.objective == OptimizeObjective::BleedThenAr {
            let bound = current_cutoff.max(unit_cutoff(&candidates, group_mode, request.top_k));
            let need_buckets =
                pre_bleed_buckets.is_some() || bound.is_some() || has_multi_bleed_routes;
            if need_buckets {
                let mut owned_buckets;
                let buckets: &mut [BleedEffectBucket<'_>] = match pre_bleed_buckets.as_mut() {
                    Some(existing) => existing.as_mut_slice(),
                    None => {
                        let route_aow_indices: Vec<usize> =
                            route_sets.iter().map(|&(idx, _)| idx).collect();
                        owned_buckets = build_bleed_effect_buckets(
                            prepared,
                            &route_aow_indices,
                            upgrade,
                            bleed_base_stats,
                            bleed_lo,
                            bleed_hi,
                            plan.data,
                        )?;
                        owned_buckets.as_mut_slice()
                    }
                };
                let mut drop_mask = vec![false; buckets.len()];
                if let Some(bound) = bound {
                    for (dropped, bucket) in drop_mask.iter_mut().zip(buckets.iter()) {
                        if bucket.max < bound.score {
                            *dropped = true;
                        }
                    }
                }
                if bleed_dominance {
                    mark_dominated_bleed_buckets(
                        buckets,
                        &mut drop_mask,
                        prepared.weapon,
                        upgrade,
                        bleed_base_stats,
                        bleed_lo,
                        bleed_hi,
                        plan.data,
                    )?;
                }
                let mut surviving_buckets: Vec<&BleedEffectBucket<'_>> = Vec::new();
                for (bucket, &dropped) in buckets.iter().zip(&drop_mask) {
                    if dropped {
                        pruned_bleed_effects.push(bucket.effect);
                    } else {
                        surviving_buckets.push(bucket);
                    }
                }
                if surviving_buckets.is_empty() {
                    let count = group
                        .search
                        .candidate_count
                        .saturating_mul(route_sets.len() as u64);
                    progress.advance(count, count, None)?;
                    continue;
                }
                if let Some(bound) = bound {
                    let maximum = surviving_buckets
                        .iter()
                        .map(|bucket| &bucket.max)
                        .max()
                        .expect("at least one surviving bleed bucket");
                    let tie_pruned = *maximum == bound.score
                        && bleed_tie_ar_pruned_from_buckets(
                            &group.search,
                            request,
                            prepared.weapon,
                            &surviving_buckets,
                            upgrade,
                            bleed_base_stats,
                            bleed_lo,
                            bleed_hi,
                            plan.data,
                            two_handing,
                            &world_multiplier,
                            bound,
                        )?;
                    if tie_pruned {
                        let count = group
                            .search
                            .candidate_count
                            .saturating_mul(route_sets.len() as u64);
                        progress.advance(count, count, None)?;
                        continue;
                    }
                }
            }
        }
        let mut pruned_effects: Vec<[u32; 9]> = Vec::new();
        let mut checked_effects: Vec<[u32; 9]> = Vec::new();
        if max_ar_obj
            && let Some(bound) =
                current_cutoff.max(unit_cutoff(&candidates, group_mode, request.top_k))
            && let Some(max_buff) = buff_upper.as_ref()
        {
            if local_ar_bounds.is_empty() {
                local_ar_bounds.resize(prepared.upgrades.len(), LocalArBound::default());
            }
            let shared_slot = ar_bound_cache.map(|cache| cache.slot(unit.group_idx, upgrade_idx));
            for &(aow_idx, _) in &route_sets {
                let choice = &prepared.aow_choices[aow_idx];
                let effect_key = primary_effect_key(choice);
                if checked_effects.contains(&effect_key) {
                    continue;
                }
                checked_effects.push(effect_key);
                let effect_buff = choice_ar_buff(choice, physical_only)?;
                if effect_buff < *max_buff
                    && ar_upgrade_pruned_two_stage(
                        &group.search,
                        request,
                        prepared,
                        upgrade,
                        plan.data,
                        two_handing,
                        physical_only,
                        &effect_buff,
                        &world_multiplier,
                        &bound.score,
                        &mut curve_maxima,
                        &mut local_ar_bounds[upgrade_idx],
                        shared_slot,
                    )?
                {
                    pruned_effects.push(effect_key);
                }
            }
        }
        let mut primary_plans = HashMap::new();
        if share_primary {
            for &(aow_idx, _) in &route_sets {
                let choice = &prepared.aow_choices[aow_idx];
                let effect_key = primary_effect_key(choice);
                if pruned_effects.contains(&effect_key)
                    || pruned_bleed_effects.contains(&bleed_effect_key(choice))
                {
                    continue;
                }
                if let std::collections::hash_map::Entry::Vacant(entry) =
                    primary_plans.entry(effect_key)
                {
                    entry.insert(prepare_primary_allocations(
                        &group.search,
                        dp_search,
                        request,
                        prepared,
                        choice,
                        upgrade,
                        plan.data,
                        progress,
                        group.prepared_idx,
                        effect_key,
                        reuse,
                    )?);
                }
            }
        }
        let best_primary_key = if matches!(group_mode, ResultGroupMode::WeaponOnly) {
            primary_plans
                .values()
                .filter_map(|primary| primary.best_primary.as_ref())
                .map(|value| (&value.key.score, &value.key.ar_total))
                .max()
        } else {
            None
        };
        for (position, &(aow_idx, ref route_set)) in route_sets.iter().enumerate() {
            progress.poll()?;
            if let Some(shared) = shared_cutoff {
                shared.refresh(
                    plan,
                    unit,
                    group_mode,
                    &mut local_cutoff_version,
                    &mut live_cutoff,
                )?;
            }
            if recording {
                ash_bounds[position].1 += 1;
            }
            let aow_choice = &prepared.aow_choices[aow_idx];
            let effect_key = primary_effect_key(aow_choice);
            if pruned_effects.contains(&effect_key) {
                upper_keys[position] = Some(UpgradeBound::CannotPlace);
                progress.advance(
                    group.search.candidate_count,
                    group.search.candidate_count,
                    None,
                )?;
                continue;
            }
            if pruned_bleed_effects.contains(&bleed_effect_key(aow_choice)) {
                upper_keys[position] = None;
                progress.advance(
                    group.search.candidate_count,
                    group.search.candidate_count,
                    None,
                )?;
                continue;
            }
            let routes = *route_set;
            let primary = primary_plans.get(&effect_key);
            // A setup whose key is strictly below the K-th one this unit or earlier units kept,
            // or (per weapon) below that weapon's best, cannot appear. Ties are still solved,
            // so tie order is unchanged.
            let current_cutoff = if shared_cutoff.is_some() {
                live_cutoff.as_ref()
            } else {
                cutoff
            };
            let threshold = current_cutoff.max(unit_cutoff(&candidates, group_mode, request.top_k));
            let upper_key = upper_keys[position].take().filter(|_| dominated);
            if let Some(upper) = upper_key
                && match upper {
                    UpgradeBound::CannotPlace => true,
                    UpgradeBound::AtMost(key) => threshold.is_some_and(|bound| *key < *bound),
                }
            {
                upper_keys[position] = Some(UpgradeBound::CannotPlace);
                progress.advance(
                    group.search.candidate_count,
                    group.search.candidate_count,
                    None,
                )?;
                continue;
            }
            let best_primary = primary.and_then(|p| p.best_primary.as_ref());
            if let (Some(bound), Some(primary)) = (threshold, best_primary)
                && (&primary.key.score, &primary.key.ar_total) < (&bound.score, &bound.ar_total)
            {
                upper_keys[position] = Some(UpgradeBound::CannotPlace);
                progress.advance(
                    group.search.candidate_count,
                    group.search.candidate_count,
                    None,
                )?;
                continue;
            }
            if let (Some(bound), Some(primary)) = (
                best_primary_key,
                primary.and_then(|p| p.best_primary.as_ref()),
            ) && (&primary.key.score, &primary.key.ar_total) < bound
            {
                progress.advance(
                    group.search.candidate_count,
                    group.search.candidate_count,
                    None,
                )?;
                continue;
            }
            if routes.is_empty() && skill_objective {
                if recording {
                    ash_bounds[position].2 += 1;
                }
                progress.advance(
                    group.search.candidate_count,
                    group.search.candidate_count,
                    None,
                )?;
                continue;
            }
            let best = if routes.is_empty() {
                best_objective_allocation(
                    &group.search,
                    dp_search,
                    request,
                    prepared,
                    aow_choice,
                    upgrade,
                    None,
                    plan.data,
                    progress,
                    primary,
                    reuse,
                    group.prepared_idx,
                    aow_idx,
                    &mut cached_ar_formula,
                )?
            } else {
                // A route whose exact bound on the first key component it can still change
                // is strictly below the threshold's cannot win: a skill objective's score, or
                // full-sequence damage once the primary pair can at best tie. Ties are solved.
                let prune_below = threshold.and_then(|bound| {
                    if skill_objective {
                        Some(&bound.score)
                    } else {
                        best_primary
                            .filter(|primary| {
                                (&primary.key.score, &primary.key.ar_total)
                                    == (&bound.score, &bound.ar_total)
                            })
                            .map(|_| &bound.aow_full)
                    }
                });
                let mut pruned = false;
                let mut best: Option<ObjectiveAllocation> = None;
                let mut best_route_idx: Option<usize> = None;
                let first_hit = request.objective == OptimizeObjective::AowFirstHit;
                let below = |(first, full): &RouteBound, threshold: &ExactRational| {
                    (if first_hit { first } else { full }) < threshold
                };
                let has_unique_combat = primary.is_some_and(|p| p.exact_unique_combat.is_some());
                let mut reordered_routes: Option<Vec<(usize, &CompiledScalarRoute)>> = None;
                if skill_objective && let RangeRouteBounds::Recorded(record) = &plan.route_bounds {
                    let mut list: Vec<(usize, &CompiledScalarRoute)> =
                        routes.iter().enumerate().collect();
                    if list.len() > 1 {
                        let any_recorded = list.iter().any(|&(route_idx, _)| {
                            let key = (group.prepared_idx, aow_idx, upgrade, route_idx);
                            record.routes.contains_key(&key)
                        });
                        if any_recorded {
                            list.sort_by(|a, b| {
                                let ea = record
                                    .routes
                                    .get(&(group.prepared_idx, aow_idx, upgrade, a.0))
                                    .map(|(first, full)| if first_hit { first } else { full });
                                let eb = record
                                    .routes
                                    .get(&(group.prepared_idx, aow_idx, upgrade, b.0))
                                    .map(|(first, full)| if first_hit { first } else { full });
                                match (ea, eb) {
                                    (Some(va), Some(vb)) => vb.cmp(va).then_with(|| a.0.cmp(&b.0)),
                                    (Some(_), None) => std::cmp::Ordering::Less,
                                    (None, Some(_)) => std::cmp::Ordering::Greater,
                                    (None, None) => a.0.cmp(&b.0),
                                }
                            });
                            reordered_routes = Some(list);
                        }
                    }
                }
                let c_eff_lo: [u8; COMBAT_STAT_COUNT] = std::array::from_fn(|i| {
                    if group.search.active[i] && search_p_max > 0 {
                        usize::from(search_caps[i]).min(search_p_max) as u8
                    } else {
                        0
                    }
                });
                let use_reordered = reordered_routes.is_some();
                let mut ordered_iter = reordered_routes.into_iter().flatten();
                let mut natural_iter = routes.iter().enumerate();
                while let Some((route_idx, route)) = if use_reordered {
                    ordered_iter.next()
                } else {
                    natural_iter.next()
                } {
                    let route_ref = routes.view(route);
                    let best_route_score = if skill_objective {
                        best.as_ref().map(|b| &b.key.score)
                    } else {
                        None
                    };
                    let effective_threshold = prune_below.max(best_route_score);
                    if let Some(effective_cutoff) = effective_threshold {
                        let key = (group.prepared_idx, aow_idx, upgrade, route_idx);
                        if !record_routes {
                            let mut skip_uch_rebuild = false;
                            if let RangeRouteBounds::Recorded(record) = &plan.route_bounds {
                                if record
                                    .routes
                                    .get(&key)
                                    .is_some_and(|bound| below(bound, effective_cutoff))
                                {
                                    pruned = true;
                                    continue;
                                }
                                if !has_unique_combat
                                    && let Some(wm_q24) = wm_q24
                                    && let Some(rec_hull) = record.route_hulls.get(&key)
                                    && rec_hull.mins == group.search.mins
                                    && rec_hull.active == group.search.active
                                    && rec_hull.two_handing_bonus == two_handing
                                {
                                    let hull_max_caps = match &rec_hull.hulls {
                                        RouteUchHulls::Full(h) => Some(h.max_caps),
                                        RouteUchHulls::FirstHit(hs) => {
                                            hs.first().map(|h| h.max_caps)
                                        }
                                    };
                                    match hull_max_caps {
                                        None => {
                                            if ScaledBound::ZERO.lt_exact(effective_cutoff) {
                                                pruned = true;
                                                continue;
                                            }
                                            skip_uch_rebuild = true;
                                        }
                                        Some(hull_caps) => {
                                            let caps_within = (0..COMBAT_STAT_COUNT).all(|i| {
                                                !group.search.active[i]
                                                    || c_eff_lo[i] <= hull_caps[i]
                                            });
                                            if caps_within {
                                                let caps_tighter =
                                                    (0..COMBAT_STAT_COUNT).any(|i| {
                                                        group.search.active[i]
                                                            && c_eff_lo[i] < hull_caps[i]
                                                    });
                                                if let Some(sb) = eval_route_uch_hulls(
                                                    &rec_hull.hulls,
                                                    uch_route_p_min,
                                                    search_p_max,
                                                    wm_q24,
                                                ) {
                                                    if sb.lt_exact(effective_cutoff) {
                                                        pruned = true;
                                                        continue;
                                                    }
                                                    if !caps_tighter {
                                                        skip_uch_rebuild = true;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            if !has_unique_combat {
                                let cache = route_cache
                                    .prepare(prepared.weapon.weapon_id, search_domain_key);
                                // Stage 1: zero-allocation integer box bound for only the needed component.
                                let box_pruned = match fast_scalar_route_box_bound(
                                    prepared.weapon,
                                    upgrade,
                                    route_ref,
                                    plan.data,
                                    search_raw_mins,
                                    search_raw_maxs,
                                    search_eff_str_min,
                                    search_eff_str_max,
                                    two_handing,
                                    damage_multiplier_f32,
                                    first_hit,
                                    !first_hit,
                                    &mut cache.fast,
                                ) {
                                    Some(fast) => {
                                        let sel = if first_hit {
                                            fast.first_hit
                                        } else {
                                            fast.full_sequence
                                        };
                                        sel.is_some_and(|sb| sb.lt_exact(effective_cutoff))
                                    }
                                    None => {
                                        let bound =
                                            crate::math::exact::exact_scalar_route_upper_bound_need(
                                                route_ref,
                                                prepared.weapon,
                                                upgrade,
                                                damage_multiplier_f32,
                                                plan.data,
                                                search_raw_mins,
                                                search_exact_maxs,
                                                first_hit,
                                                !first_hit,
                                                cache,
                                            )?;
                                        below(&bound, effective_cutoff)
                                    }
                                };
                                if box_pruned {
                                    pruned = true;
                                    continue;
                                }
                                // Skip UCH when AR/Bleed tie-break Final DP is already cached.
                                let final_dp_cached = if primary.is_some()
                                    && let Some(reuse) = reuse
                                    && let Some(cache_key) = route_dp_cache_key(
                                        Some(reuse),
                                        &group.search,
                                        group.prepared_idx,
                                        aow_idx,
                                        upgrade,
                                        DpCacheStage::Final {
                                            route_id: Some(Arc::clone(&route.route_id)),
                                            allowed: true,
                                        },
                                    ) {
                                    reuse.cached_route(&cache_key)?.is_some()
                                } else {
                                    false
                                };
                                // Stage 2: budget-aware integer UCH route upper bound.
                                if !skip_uch_rebuild
                                    && !final_dp_cached
                                    && let Some(uch) = uch_route_upper_bound_cached(
                                        route_ref,
                                        prepared.weapon,
                                        upgrade,
                                        plan.data,
                                        group.search.mins,
                                        search_caps,
                                        group.search.active,
                                        uch_route_p_min,
                                        search_p_max,
                                        two_handing,
                                        first_hit,
                                        damage_multiplier_f32,
                                        &mut cache.uch,
                                    )
                                    && uch.lt_exact(effective_cutoff)
                                {
                                    pruned = true;
                                    continue;
                                }
                            }
                        } else {
                            // Recording bounds valid for all lower levels (p_min = 0 for UCH).
                            // Never store a single-point eval for unique combat.
                            // Even when skipped by intra-Ash `best_route_score`, record the
                            // route's sound bound and update `ash_bounds` first.
                            let cache =
                                route_cache.prepare(prepared.weapon.weapon_id, search_domain_key);
                            let mut bound = match fast_scalar_route_box_bound(
                                prepared.weapon,
                                upgrade,
                                route_ref,
                                plan.data,
                                search_raw_mins,
                                search_raw_maxs,
                                search_eff_str_min,
                                search_eff_str_max,
                                two_handing,
                                damage_multiplier_f32,
                                true,
                                true,
                                &mut cache.fast,
                            ) {
                                Some(fast) => (
                                    fast.first_hit.expect("requested first_hit").to_exact(),
                                    fast.full_sequence
                                        .expect("requested full_sequence")
                                        .to_exact(),
                                ),
                                None => crate::math::exact::exact_scalar_route_upper_bound(
                                    route_ref,
                                    prepared.weapon,
                                    upgrade,
                                    damage_multiplier_f32,
                                    plan.data,
                                    search_raw_mins,
                                    search_exact_maxs,
                                    cache,
                                )?,
                            };
                            let mut prune = below(&bound, effective_cutoff);
                            if !prune
                                && !has_unique_combat
                                && let Some((uch, hulls)) = uch_route_upper_bound_and_hulls(
                                    route_ref,
                                    prepared.weapon,
                                    upgrade,
                                    plan.data,
                                    group.search.mins,
                                    search_caps,
                                    group.search.active,
                                    0,
                                    search_p_max,
                                    two_handing,
                                    first_hit,
                                    damage_multiplier_f32,
                                    &mut cache.uch,
                                )
                            {
                                let uch_exact = uch.to_exact();
                                if first_hit {
                                    if uch_exact < bound.0 {
                                        bound.0 = uch_exact;
                                    }
                                } else if uch_exact < bound.1 {
                                    bound.1 = uch_exact;
                                }
                                recorded_hulls.push((
                                    key,
                                    RecordedRouteHull {
                                        hulls,
                                        mins: group.search.mins,
                                        active: group.search.active,
                                        two_handing_bonus: two_handing,
                                    },
                                ));
                                prune = below(&bound, effective_cutoff);
                            }
                            if recording && prune_below.is_some() {
                                let changeable = if first_hit { &bound.0 } else { &bound.1 };
                                let largest = &mut ash_bounds[position].0;
                                if changeable > largest {
                                    *largest = changeable.clone();
                                }
                            }
                            recorded_bounds.push((key, bound));
                            if prune {
                                pruned = true;
                                continue;
                            }
                        }
                    }
                    let candidate = best_objective_allocation(
                        &group.search,
                        dp_search,
                        request,
                        prepared,
                        aow_choice,
                        upgrade,
                        Some(route_ref),
                        plan.data,
                        progress,
                        primary,
                        reuse,
                        group.prepared_idx,
                        aow_idx,
                        &mut cached_ar_formula,
                    )?;
                    let is_better = match (&best, best_route_idx) {
                        (None, _) => true,
                        (Some(current), Some(cur_idx)) => {
                            better_objective_allocation(&candidate, current)
                                || (candidate.key == current.key
                                    && candidate.combat == current.combat
                                    && route_idx < cur_idx)
                        }
                        (Some(current), None) => better_objective_allocation(&candidate, current),
                    };
                    if is_better {
                        best = Some(candidate);
                        best_route_idx = Some(route_idx);
                    }
                }
                if recording && prune_below.is_some() {
                    ash_bounds[position].2 += 1;
                }
                match best {
                    Some(best) => best,
                    None if pruned => {
                        upper_keys[position] = Some(UpgradeBound::CannotPlace);
                        progress.advance(
                            group.search.candidate_count,
                            group.search.candidate_count,
                            None,
                        )?;
                        continue;
                    }
                    None => {
                        return Err("AoW route optimizer found no feasible allocation".into());
                    }
                }
            };
            let metric = metric_from_allocation(&best)?;
            if matches!(request.objective, OptimizeObjective::AowFirstHit)
                && best.key.aow_first <= ExactRational::zero()
                || matches!(request.objective, OptimizeObjective::AowFullSequence)
                    && best.key.aow_full <= ExactRational::zero()
            {
                upper_keys[position] = Some(UpgradeBound::CannotPlace);
                progress.advance(
                    group.search.candidate_count,
                    group.search.candidate_count,
                    None,
                )?;
                continue;
            }
            // Routes pruned above were strictly below a threshold that only rises, so this key
            // bounds every route of this Ash whenever it is itself below the later threshold.
            upper_keys[position] = Some(UpgradeBound::AtMost(Box::new(best.key.clone())));
            progress.advance(
                group.search.candidate_count,
                group.search.candidate_count,
                Some(metric.score),
            )?;
            let stats = stats_with_combat(request.current_stats, best.combat);
            let candidate = ScoredCandidate {
                prepared_idx: group.prepared_idx,
                aow_idx,
                upgrade,
                stats,
                metric,
                key: best.key,
                route_id: best.route_id,
            };
            if could_enter_scored_top_k(&candidates, &candidate, request.top_k) {
                push_scored_top_k(
                    &mut candidates,
                    candidate,
                    &plan.weapons,
                    group_mode,
                    request.top_k,
                );
            }
        }
    }
    progress.finish()?;
    if let RangeRouteBounds::Record(record) = &plan.route_bounds {
        let mut record = record
            .lock()
            .map_err(|_| "failed to lock recorded route bounds".to_string())?;
        record.routes.extend(recorded_bounds);
        record.route_hulls.extend(recorded_hulls);
        if recording {
            record
                .ashes
                .extend(route_sets.iter().zip(ash_bounds).filter_map(
                    |((aow_idx, routes), (largest, solved, bounded))| {
                        let bound = AshRouteBound {
                            largest,
                            every_upgrade: solved == prepared.upgrades.len(),
                            positive_routes: routes.all_positive_corrections(plan.data),
                        };
                        (solved == bounded).then_some(((group.prepared_idx, *aow_idx), bound))
                    },
                ));
        }
    }
    Ok(candidates)
}

/// What a higher upgrade established about one Ash's best key; an upgrade it dominates is no
/// better.
enum UpgradeBound {
    /// Strictly below a threshold, or never a result.
    CannotPlace,
    AtMost(Box<ObjectiveKey>),
}

/// The cutoff this unit's own results set: the K-th kept key, or for weapon grouping the
/// unit weapon's best (every result of one unit shares its weapon).
fn unit_cutoff(
    candidates: &[ScoredCandidate],
    group_mode: ResultGroupMode,
    top_k: usize,
) -> Option<&ObjectiveKey> {
    if matches!(group_mode, ResultGroupMode::WeaponOnly) {
        candidates.iter().map(|candidate| &candidate.key).max()
    } else {
        (candidates.len() == top_k)
            .then(|| candidates.last().map(|candidate| &candidate.key))
            .flatten()
    }
}

/// Keys compare field by field in declaration order (the derived `Ord`), so the field order
/// is the tie order: score, then total AR, full sequence, first hit and bleed.
#[derive(Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
struct ObjectiveKey {
    score: ExactRational,
    ar_total: ExactRational,
    aow_full: ExactRational,
    aow_first: ExactRational,
    bleed: ExactRational,
}

impl ObjectiveKey {
    fn components(&self) -> [ExactRational; KEY] {
        [
            self.score.clone(),
            self.ar_total.clone(),
            self.aow_full.clone(),
            self.aow_first.clone(),
            self.bleed.clone(),
        ]
    }
}

#[derive(Clone, Debug)]
struct ObjectiveAllocation {
    key: ObjectiveKey,
    ar: DamageBreakdown,
    combat: [u8; COMBAT_STAT_COUNT],
    route_id: Option<Arc<str>>,
}

#[derive(Debug)]
struct PrimaryPreparation {
    ar_formula: crate::math::exact::ExactArFormula,
    base: ObjectiveAllocation,
    values: Arc<[Vec<ObjectiveKey>; COMBAT_STAT_COUNT]>,
}

#[derive(Debug)]
struct PrimaryAllocationPlan {
    base: ObjectiveAllocation,
    values: Arc<[Vec<ObjectiveKey>; COMBAT_STAT_COUNT]>,
    additions: Arc<DpAdditions>,
    best_primary: Option<ObjectiveAllocation>,
    exact_unique_combat: Option<[u8; COMBAT_STAT_COUNT]>,
}

fn formula_max_stats(
    search: &RelevantStatSearch,
    request: &OptimizeRequest,
    weapon: &Weapon,
) -> [u16; COMBAT_STAT_COUNT] {
    let mut values = std::array::from_fn(|stat| {
        u16::from(search.mins[stat])
            + u16::from(search.maxs[stat] - search.mins[stat]).min(search.remaining_free)
    });
    values[0] = values[0].max(effective_str_for_weapon(request, weapon, values[0] as u8));
    values
}

/// Exact maximum bleed of these choices at one upgrade. Bleed reads stats only through
/// ARC's status-curve value, and each f32 step and floor of its evaluation is
/// nondecreasing in that value when the reinforcement scaling is nonnegative, so ARC's
/// largest curve value in its interval attains the maximum. `None` leaves pruning off.
fn max_bleed<'a, 'c>(
    search: &RelevantStatSearch,
    request: &OptimizeRequest,
    prepared: &PreparedWeapon<'a>,
    choices: impl Iterator<Item = &'c AowChoice<'a>>,
    upgrade: u8,
    data: &GameData,
) -> Result<Option<ExactRational>, SearchError>
where
    'a: 'c,
{
    let weapon = prepared.weapon;
    if data
        .reinforce_level(weapon.reinforce_type, upgrade)
        .is_none_or(|reinforce| reinforce.scaling_mult[STAT_ARC] < 0.0)
    {
        return Ok(None);
    }
    let highest = formula_max_stats(search, request, weapon)[STAT_ARC] as u8;
    let mut arc = None;
    for value in search.mins[STAT_ARC]..=highest {
        let Some(curve) = data.calc_curve_value(weapon.status_curve_ids.blood, u16::from(value))
        else {
            return Ok(None);
        };
        if arc.is_none_or(|(best, _)| curve > best) {
            arc = Some((curve, value));
        }
    }
    let Some((_, arc)) = arc else {
        return Ok(None);
    };
    let mut stats = stats_with_combat(request.current_stats, search.mins);
    stats.arc = arc;
    let mut maximum = None;
    let mut effects = Vec::new();
    for choice in choices {
        // Bleed reads an Ash only through these primary-effect fields.
        let effect: [u32; 4] = primary_effect_key(choice)[5..]
            .try_into()
            .expect("four bleed effect fields");
        if effects.contains(&effect) {
            continue;
        }
        effects.push(effect);
        let bleed = crate::math::exact::exact_bleed(weapon, upgrade, &stats, data, choice.aow)?;
        maximum = maximum.max(Some(bleed));
    }
    Ok(maximum)
}

fn primary_effect_key(choice: &AowChoice<'_>) -> [u32; 9] {
    let Some(ash) = choice.aow else { return [0; 9] };
    let scaling = ash.scaling_status_add;
    let mut key = [0; 9];
    for (destination, value) in key.iter_mut().zip(ash.buff_attack_power) {
        *destination = value.to_bits();
    }
    key[5] = ash.bleed_buildup_add.to_bits();
    key[6] = scaling.bleed.to_bits();
    key[7] = u32::from(
        [
            scaling.bleed,
            scaling.frost,
            scaling.poison,
            scaling.scarlet_rot,
            scaling.sleep,
            scaling.madness,
            scaling.death,
        ]
        .iter()
        .any(|value| *value > 0.0),
    );
    key[8] = match ash.scaling_status_flags.bleed {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    };
    key
}

#[allow(clippy::too_many_arguments)]
fn prepare_primary_allocations<P: SearchProgress>(
    search: &RelevantStatSearch,
    dp_search: &RelevantStatSearch,
    request: &OptimizeRequest,
    prepared: &PreparedWeapon<'_>,
    choice: &AowChoice<'_>,
    upgrade: u8,
    data: &GameData,
    progress: &mut P,
    prepared_idx: usize,
    effect_key: [u32; 9],
    reuse: Option<&DpReuse>,
) -> Result<PrimaryAllocationPlan, SearchError> {
    progress.poll()?;
    let key = primary_dp_cache_key(reuse, search, prepared_idx, upgrade, effect_key);
    let cached = match (reuse, key.as_ref()) {
        (Some(reuse), Some(key)) => {
            let preparation = reuse.cached_primary_prep(key)?;
            match (preparation, reuse.cached_primary(key)?) {
                (Some(preparation), Some(solved)) => Some((preparation, DpSolve::Shared(solved))),
                _ => None,
            }
        }
        _ => None,
    };
    let (preparation, solved) = if let Some(cached) = cached {
        cached
    } else {
        let ar_formula = crate::math::exact::compile_ar_formula(
            prepared.weapon,
            upgrade,
            data,
            formula_max_stats(dp_search, request, prepared.weapon),
        )?;
        let evaluate = |combat| {
            evaluate_allocation_with_formulas(
                combat,
                request,
                prepared,
                choice,
                upgrade,
                None,
                data,
                Some(&ar_formula),
                None,
            )
        };
        let base = evaluate(search.mins)?;
        let mut values: [Vec<ObjectiveKey>; COMBAT_STAT_COUNT] =
            std::array::from_fn(|_| Vec::new());
        let budget = usize::from(dp_search.max_active_spend());
        let mut deltas = std::array::from_fn(|_| Vec::new());
        for stat in 0..COMBAT_STAT_COUNT {
            if !dp_search.active[stat] {
                continue;
            }
            let cap = usize::from(dp_search.maxs[stat] - dp_search.mins[stat]).min(budget);
            deltas[stat].reserve(cap + 1);
            values[stat].reserve(cap + 1);
            for add in 0..=cap {
                progress.poll()?;
                let mut combat = search.mins;
                combat[stat] += add as u8;
                let delta = primary_delta(
                    stat,
                    combat,
                    &base,
                    request,
                    prepared,
                    choice,
                    upgrade,
                    data,
                    &ar_formula,
                )?;
                deltas[stat].push([delta.score.clone(), delta.ar_total.clone()]);
                values[stat].push(delta);
            }
        }
        let mut poll_error = None;
        let single_spend = search.min_active_spend() == search.max_active_spend();
        let need_ranks = reuse.is_some() || !single_spend;
        let solved = solve_primary_with_reuse(
            reuse,
            key,
            &std::array::from_fn(|_| ExactRational::zero()),
            &deltas,
            search.mins,
            search.active,
            budget,
            need_ranks,
            &mut || poll_continues(progress, &mut poll_error),
        )
        .map_err(|error| poll_error.take().unwrap_or(error))?;
        let preparation = Arc::new(PrimaryPreparation {
            ar_formula,
            base,
            values: Arc::new(values),
        });
        if let (Some(reuse), Some(key)) = (reuse, key) {
            reuse.insert_primary_prep(key, preparation.clone())?;
        }
        (preparation, solved)
    };
    let single_spend = search.min_active_spend() == search.max_active_spend();
    let (best_combat, unique_spent) = if single_spend && solved.ranks().is_empty() {
        let spent = search.min_active_spend();
        let mut combat = solved.combat()[usize::from(spent)]
            .ok_or_else(|| "stat optimizer could not satisfy the stat budget".to_string())?;
        fill_inactive_stats(search, &mut combat, search.remaining_free - spent);
        (combat, Some(spent))
    } else {
        let mut best: Option<(usize, u16, [u8; COMBAT_STAT_COUNT], bool)> = None;
        for spent in search.min_active_spend()..=search.max_active_spend() {
            progress.poll()?;
            let Some(rank) = solved.ranks()[usize::from(spent)] else {
                continue;
            };
            let Some(mut combat) = solved.combat()[usize::from(spent)] else {
                continue;
            };
            fill_inactive_stats(search, &mut combat, search.remaining_free - spent);
            match best {
                None => best = Some((rank, spent, combat, false)),
                Some((best_rank, _, _, _)) if rank > best_rank => {
                    best = Some((rank, spent, combat, false));
                }
                Some((best_rank, best_spent, best_combat, _)) if rank == best_rank => {
                    let winner_combat = if combat < best_combat {
                        combat
                    } else {
                        best_combat
                    };
                    best = Some((best_rank, best_spent, winner_combat, true));
                }
                _ => {}
            }
        }
        let (_, spent, combat, tied) =
            best.ok_or_else(|| "stat optimizer could not satisfy the stat budget".to_string())?;
        (combat, (!tied).then_some(spent))
    };
    let best_primary = Some(evaluate_allocation_with_formulas(
        best_combat,
        request,
        prepared,
        choice,
        upgrade,
        None,
        data,
        Some(&preparation.ar_formula),
        None,
    )?);
    let (additions, _ranks) = solved.into_shared_parts();
    let exact_unique_combat = if search.remaining_free == 0 {
        None
    } else if let Some(spent) = unique_spent {
        let (active_stats, active_len) = collect_active_stats(search.active);
        unique_primary_combat(search, &additions, &active_stats[..active_len], spent).map(
            |mut combat| {
                fill_inactive_stats(search, &mut combat, search.remaining_free - spent);
                combat
            },
        )
    } else {
        None
    };
    let (base, values) = match Arc::try_unwrap(preparation) {
        Ok(preparation) => (preparation.base, preparation.values),
        Err(preparation) => (preparation.base.clone(), preparation.values.clone()),
    };
    Ok(PrimaryAllocationPlan {
        base,
        values,
        additions,
        best_primary,
        exact_unique_combat,
    })
}

fn collect_active_stats(active: [bool; COMBAT_STAT_COUNT]) -> ([usize; COMBAT_STAT_COUNT], usize) {
    let mut out = [0_usize; COMBAT_STAT_COUNT];
    let mut len = 0;
    for (stat_idx, &is_active) in active.iter().enumerate() {
        if is_active {
            out[len] = stat_idx;
            len += 1;
        }
    }
    (out, len)
}

#[allow(clippy::too_many_arguments)]
fn exact_unique_primary_allocation<P: SearchProgress>(
    search: &RelevantStatSearch,
    progress: &mut P,
    ranks: &[Option<usize>],
    additions: &DpAdditions,
) -> Result<Option<[u8; COMBAT_STAT_COUNT]>, SearchError> {
    if search.remaining_free == 0 {
        return Ok(None);
    }
    let (active_stats, active_len) = collect_active_stats(search.active);

    let mut best = None;
    for spent in search.min_active_spend()..=search.max_active_spend() {
        progress.poll()?;
        let Some(rank) = ranks[usize::from(spent)] else {
            continue;
        };
        match best {
            None => best = Some((rank, spent, false)),
            Some((best_rank, _, _)) if rank > best_rank => best = Some((rank, spent, false)),
            Some((best_rank, best_spent, _)) if rank == best_rank => {
                best = Some((best_rank, best_spent, true))
            }
            _ => {}
        }
    }
    let Some((_, spent, false)) = best else {
        return Ok(None);
    };
    let Some(mut combat) =
        unique_primary_combat(search, additions, &active_stats[..active_len], spent)
    else {
        return Ok(None);
    };
    fill_inactive_stats(search, &mut combat, search.remaining_free - spent);
    Ok(Some(combat))
}

fn unique_primary_combat(
    search: &RelevantStatSearch,
    additions: &DpAdditions,
    active_stats: &[usize],
    spent: u16,
) -> Option<[u8; COMBAT_STAT_COUNT]> {
    let mut combat = search.mins;
    let mut destination = usize::from(spent);
    for &stat_idx in active_stats.iter().rev() {
        let add = match &additions[stat_idx] {
            StatAdditions::Empty => return None,
            StatAdditions::Mask(masks) => {
                let mask = *masks.get(destination)?;
                if !mask.is_power_of_two() {
                    return None;
                }
                mask.trailing_zeros() as usize
            }
            StatAdditions::Sparse(vecs) => {
                let [add] = vecs.get(destination)?.as_slice() else {
                    return None;
                };
                usize::from(*add)
            }
        };
        combat[stat_idx] = search.mins[stat_idx] + add as u8;
        destination -= add;
    }
    (destination == 0).then_some(combat)
}

#[allow(clippy::too_many_arguments)]
fn best_objective_allocation<P>(
    search: &RelevantStatSearch,
    dp_search: &RelevantStatSearch,
    request: &OptimizeRequest,
    prepared: &PreparedWeapon<'_>,
    aow_choice: &AowChoice<'_>,
    upgrade: u8,
    route: Option<ScalarRouteRef<'_, '_>>,
    data: &GameData,
    progress: &mut P,
    primary: Option<&PrimaryAllocationPlan>,
    reuse: Option<&DpReuse>,
    prepared_idx: usize,
    aow_idx: usize,
    cached_ar_formula: &mut Option<crate::math::exact::ExactArFormula>,
) -> Result<ObjectiveAllocation, SearchError>
where
    P: SearchProgress,
{
    progress.poll()?;
    let maxima = formula_max_stats(dp_search, request, prepared.weapon);
    if search.remaining_free == 0 {
        // Evaluating a single fixed point is cheaper directly than compiling an AR formula table;
        // reuse `cached_ar_formula` only if an earlier route already compiled it for this upgrade.
        let ar_ref = cached_ar_formula.as_ref();
        return Ok(evaluate_allocation_with_formulas(
            search.mins,
            request,
            prepared,
            aow_choice,
            upgrade,
            route,
            data,
            ar_ref,
            None,
        )?);
    }
    if route.is_none()
        && match request.objective {
            OptimizeObjective::BleedThenAr => true,
            OptimizeObjective::MaxAr | OptimizeObjective::MaxPhysicalAr => {
                !stat_can_increase_bleed_for_choice(prepared, aow_choice, data, STAT_ARC)
            }
            _ => false,
        }
        && let Some(best) = primary.and_then(|plan| plan.best_primary.as_ref())
    {
        // Without a route, the remaining metrics are zero, constant, or repeat bleed.
        return Ok(best.clone());
    }
    if let Some(combat) = primary.and_then(|plan| plan.exact_unique_combat) {
        let mut value = primary
            .and_then(|plan| plan.best_primary.clone())
            .expect("unique primary winner");
        value.combat = combat;
        if let Some(route) = route {
            let stats = stats_with_combat(request.current_stats, combat);
            let (first, full) = crate::math::exact::exact_scalar_route(
                route,
                prepared.weapon,
                upgrade,
                &stats,
                effective_str_for_weapon(request, prepared.weapon, stats.str),
                request.damage_multiplier(),
                data,
            )?;
            value.key.aow_first = first;
            value.key.aow_full = full;
            value.route_id = Some(route.route_id_arc());
        }
        return Ok(value);
    }
    if let Some(route) = route.filter(|route| !route.is_additive(data)) {
        return coupled_route_allocation(
            search, request, prepared, aow_choice, upgrade, route, data, progress,
        );
    }
    let first_hit_obj = request.objective == OptimizeObjective::AowFirstHit;
    let mut route_formula = route
        .map(|route| {
            if first_hit_obj {
                crate::math::exact::compile_scalar_route_formula_first_hit(
                    route,
                    prepared.weapon,
                    upgrade,
                    request.damage_multiplier(),
                    data,
                    maxima,
                )
            } else {
                crate::math::exact::compile_scalar_route_formula(
                    route,
                    prepared.weapon,
                    upgrade,
                    request.damage_multiplier(),
                    data,
                    maxima,
                )
            }
        })
        .transpose()?;
    if request.objective.scores_skill()
        && let Some(formula) = &route_formula
        && let Some(stat) = formula.sole_scaling_stat(first_hit_obj)
        && search.active[stat]
        && search.remaining_free <= u16::from(search.maxs[stat] - search.mins[stat])
    {
        let mut combat = search.mins;
        combat[stat] += search.remaining_free as u8;
        let old_stats = stats_with_combat(request.current_stats, search.mins);
        let old_str = effective_str_for_weapon(request, prepared.weapon, old_stats.str);
        let primary_value = |combat| -> Result<ExactRational, String> {
            let stats = stats_with_combat(request.current_stats, combat);
            let new_str = effective_str_for_weapon(request, prepared.weapon, stats.str);
            if first_hit_obj {
                formula.unscaled_first_hit_delta(stat, &old_stats, &stats, old_str, new_str)
            } else {
                let (_, full) =
                    formula.unscaled_delta(stat, &old_stats, &stats, old_str, new_str)?;
                Ok(full)
            }
        };
        let maximum = primary_value(combat)?;
        let mut unique = true;
        for add in 0..search.remaining_free {
            progress.poll()?;
            let mut other = search.mins;
            other[stat] += add as u8;
            if primary_value(other)? >= maximum {
                unique = false;
                break;
            }
        }
        if unique {
            let ar_ref = if primary.is_none() {
                Some(get_or_compile_ar_formula(
                    cached_ar_formula,
                    prepared.weapon,
                    upgrade,
                    data,
                    maxima,
                )?)
            } else {
                None
            };
            let full_route_ref = route_formula.as_ref().filter(|f| !f.is_first_hit_only());
            return Ok(evaluate_allocation_with_formulas(
                combat,
                request,
                prepared,
                aow_choice,
                upgrade,
                route,
                data,
                ar_ref,
                full_route_ref,
            )?);
        }
    }
    let mut route_primary = None;
    // The route's per-allocation (first, full) values, which the final table below reuses.
    let mut route_values: Option<[Vec<(ExactRational, ExactRational)>; COMBAT_STAT_COUNT]> = None;
    if request.objective.scores_skill()
        && let Some(formula) = &route_formula
        && formula.has_scaling(first_hit_obj)
    {
        let budget = usize::from(dp_search.max_active_spend());
        let key = route_dp_cache_key(
            reuse,
            search,
            prepared_idx,
            aow_idx,
            upgrade,
            DpCacheStage::RoutePrimary {
                route_id: route.expect("a route formula has a route").route_id_arc(),
            },
        );
        let cached = match (reuse, key.as_ref()) {
            (Some(reuse), Some(key)) => reuse.cached_route(key)?,
            _ => None,
        };
        let solved = match cached {
            Some(hit) => {
                progress.poll()?;
                DpSolve::Shared(hit)
            }
            None => {
                let old_stats = stats_with_combat(request.current_stats, search.mins);
                let old_str = effective_str_for_weapon(request, prepared.weapon, old_stats.str);
                let mut primary_deltas = std::array::from_fn(|_| Vec::new());
                let mut values: [Vec<(ExactRational, ExactRational)>; COMBAT_STAT_COUNT] =
                    std::array::from_fn(|_| Vec::new());
                for stat in 0..COMBAT_STAT_COUNT {
                    if !dp_search.active[stat] {
                        continue;
                    }
                    let cap = usize::from(dp_search.maxs[stat] - dp_search.mins[stat]).min(budget);
                    primary_deltas[stat].reserve(cap + 1);
                    if !first_hit_obj {
                        values[stat].reserve(cap + 1);
                    }
                    for add in 0..=cap {
                        progress.poll()?;
                        let mut combat = search.mins;
                        combat[stat] += add as u8;
                        let stats = stats_with_combat(request.current_stats, combat);
                        let new_str = effective_str_for_weapon(request, prepared.weapon, stats.str);
                        if first_hit_obj {
                            let first = formula.unscaled_first_hit_delta(
                                stat, &old_stats, &stats, old_str, new_str,
                            )?;
                            primary_deltas[stat].push([first]);
                        } else {
                            let (first, full) = formula
                                .unscaled_delta(stat, &old_stats, &stats, old_str, new_str)?;
                            primary_deltas[stat].push([full.clone()]);
                            values[stat].push((first, full));
                        }
                    }
                }
                if !first_hit_obj {
                    route_values = Some(values);
                }
                let mut poll_error = None;
                let single_spend = search.min_active_spend() == search.max_active_spend();
                let need_ranks = reuse.is_some() || !single_spend;
                solve_route_with_reuse(
                    reuse,
                    key,
                    &std::array::from_fn(|_| ExactRational::zero()),
                    &primary_deltas,
                    search.mins,
                    search.active,
                    budget,
                    true,
                    None,
                    need_ranks,
                    &mut || poll_continues(progress, &mut poll_error),
                )
                .map_err(|error| poll_error.take().unwrap_or(error))?
            }
        };
        let single_spend = search.min_active_spend() == search.max_active_spend();
        let unique_combat = if single_spend && solved.ranks().is_empty() {
            let spent = search.min_active_spend();
            let (active_stats, active_len) = collect_active_stats(search.active);
            solved.combat()[usize::from(spent)].and_then(|_| {
                unique_primary_combat(
                    search,
                    solved.additions(),
                    &active_stats[..active_len],
                    spent,
                )
                .map(|mut combat| {
                    fill_inactive_stats(search, &mut combat, search.remaining_free - spent);
                    combat
                })
            })
        } else {
            exact_unique_primary_allocation(search, progress, solved.ranks(), solved.additions())?
        };
        if let Some(combat) = unique_combat {
            let ar_ref = if primary.is_none() {
                Some(get_or_compile_ar_formula(
                    cached_ar_formula,
                    prepared.weapon,
                    upgrade,
                    data,
                    maxima,
                )?)
            } else {
                None
            };
            let full_route_ref = route_formula.as_ref().filter(|f| !f.is_first_hit_only());
            return Ok(evaluate_allocation_with_formulas(
                combat,
                request,
                prepared,
                aow_choice,
                upgrade,
                route,
                data,
                ar_ref,
                full_route_ref,
            )?);
        }
        route_primary = Some(solved);
    }
    // Tie-breaking / Final DP needs full-sequence damage; recompile if we compiled first-hit only.
    if route_formula
        .as_ref()
        .is_some_and(|f| f.is_first_hit_only())
    {
        route_formula = Some(crate::math::exact::compile_scalar_route_formula(
            route.expect("a route formula has a route"),
            prepared.weapon,
            upgrade,
            request.damage_multiplier(),
            data,
            maxima,
        )?);
    }
    let ar_formula = if primary.is_none() {
        Some(get_or_compile_ar_formula(
            cached_ar_formula,
            prepared.weapon,
            upgrade,
            data,
            maxima,
        )?)
    } else {
        None
    };
    let evaluate = |combat| {
        evaluate_allocation_with_formulas(
            combat,
            request,
            prepared,
            aow_choice,
            upgrade,
            route,
            data,
            ar_formula,
            route_formula.as_ref(),
        )
    };
    let with_route = |mut value: ObjectiveAllocation| -> Result<ObjectiveAllocation, String> {
        if let Some(route) = route {
            let stats = stats_with_combat(request.current_stats, value.combat);
            let (first, full) = route_formula.as_ref().expect("compiled route").evaluate(
                &stats,
                effective_str_for_weapon(request, prepared.weapon, stats.str),
            )?;
            value.key.aow_full = full;
            value.key.aow_first = first;
            value.route_id = Some(route.route_id_arc());
        }
        Ok(value)
    };
    let budget = usize::from(dp_search.max_active_spend());
    let key = route_dp_cache_key(
        reuse,
        search,
        prepared_idx,
        aow_idx,
        upgrade,
        DpCacheStage::Final {
            route_id: route.map(|route| route.route_id_arc()),
            allowed: primary.is_some() || route_primary.is_some(),
        },
    );
    // A hit skips building the delta tables, which dominates a level range's repeated solves.
    let cached = match (reuse, key.as_ref()) {
        (Some(reuse), Some(key)) => reuse.cached_route(key)?,
        _ => None,
    };
    let solved = match cached {
        Some(hit) => {
            progress.poll()?;
            DpSolve::Shared(hit)
        }
        None => {
            let base = match primary {
                Some(plan) => with_route(plan.base.clone())?,
                None => evaluate(search.mins)?,
            };
            let mut deltas = std::array::from_fn(|_| Vec::new());
            for stat in 0..COMBAT_STAT_COUNT {
                if !dp_search.active[stat] {
                    continue;
                }
                let cap = usize::from(dp_search.maxs[stat] - dp_search.mins[stat]).min(budget);
                deltas[stat].reserve(cap + 1);
                for add in 0..=cap {
                    progress.poll()?;
                    let mut combat = search.mins;
                    combat[stat] += add as u8;
                    let mut delta = match primary {
                        Some(plan) => plan.values[stat][add].clone(),
                        None => primary_delta(
                            stat,
                            combat,
                            &base,
                            request,
                            prepared,
                            aow_choice,
                            upgrade,
                            data,
                            ar_formula.expect("compiled AR"),
                        )?,
                    };
                    if let Some(formula) = &route_formula {
                        let (first, full) = match &route_values {
                            Some(values) => values[stat][add].clone(),
                            None => {
                                let old_stats =
                                    stats_with_combat(request.current_stats, search.mins);
                                let new_stats = stats_with_combat(request.current_stats, combat);
                                formula.unscaled_delta(
                                    stat,
                                    &old_stats,
                                    &new_stats,
                                    effective_str_for_weapon(
                                        request,
                                        prepared.weapon,
                                        old_stats.str,
                                    ),
                                    effective_str_for_weapon(
                                        request,
                                        prepared.weapon,
                                        new_stats.str,
                                    ),
                                )?
                            }
                        };
                        delta.aow_first = first;
                        delta.aow_full = full;
                        match request.objective {
                            OptimizeObjective::AowFirstHit => delta.score = delta.aow_first.clone(),
                            OptimizeObjective::AowFullSequence => {
                                delta.score = delta.aow_full.clone()
                            }
                            _ => {}
                        }
                    }
                    deltas[stat].push(delta.components());
                }
            }
            let mut poll_error = None;
            let single_spend = search.min_active_spend() == search.max_active_spend();
            let need_ranks = reuse.is_some() || !single_spend;
            solve_route_with_reuse(
                reuse,
                key,
                &std::array::from_fn(|_| ExactRational::zero()),
                &deltas,
                search.mins,
                search.active,
                budget,
                false,
                primary
                    .map(|plan| plan.additions.as_ref())
                    .or_else(|| route_primary.as_ref().map(|plan| plan.additions())),
                need_ranks,
                &mut || poll_continues(progress, &mut poll_error),
            )
            .map_err(|error| poll_error.take().unwrap_or(error))?
        }
    };
    let single_spend = search.min_active_spend() == search.max_active_spend();
    let combat = if single_spend && solved.ranks().is_empty() {
        let spent = search.min_active_spend();
        let mut combat = solved.combat()[usize::from(spent)]
            .ok_or_else(|| "stat optimizer could not satisfy the stat budget".to_string())?;
        fill_inactive_stats(search, &mut combat, search.remaining_free - spent);
        combat
    } else {
        let mut best = None;
        for spent in search.min_active_spend()..=search.max_active_spend() {
            progress.poll()?;
            let Some(mut combat) = solved.combat()[usize::from(spent)] else {
                continue;
            };
            fill_inactive_stats(search, &mut combat, search.remaining_free - spent);
            let rank = solved.ranks()[usize::from(spent)].expect("reachable DP state has a rank");
            if best.as_ref().is_none_or(|&(current_rank, current_combat)| {
                rank > current_rank || rank == current_rank && combat < current_combat
            }) {
                best = Some((rank, combat));
            }
        }
        best.ok_or_else(|| "stat optimizer could not satisfy the stat budget".to_string())?
            .1
    };
    Ok(evaluate(combat)?)
}

/// A non-additive correction couples only the stats sharing a corrected damage type
/// (optimizer-math Section 3). Those are enumerated; every other active stat adds an exact
/// separable delta, so one DP gives each remaining spend's best completion. The combined key
/// is exact and the DP keeps the smallest tied combat, so comparing (key, combat) over these
/// candidates selects the same allocation as enumerating every stat.
#[allow(clippy::too_many_arguments)]
fn coupled_route_allocation<P: SearchProgress>(
    search: &RelevantStatSearch,
    request: &OptimizeRequest,
    prepared: &PreparedWeapon<'_>,
    aow_choice: &AowChoice<'_>,
    upgrade: u8,
    route: ScalarRouteRef<'_, '_>,
    data: &GameData,
    progress: &mut P,
) -> Result<ObjectiveAllocation, SearchError> {
    // Compiled once per route and upgrade: every candidate below is then table lookups and
    // exact sums instead of re-deriving AR and every hit from the loaded floats.
    let maxima = formula_max_stats(search, request, prepared.weapon);
    let ar_formula =
        crate::math::exact::compile_ar_formula(prepared.weapon, upgrade, data, maxima)?;
    let route_formula = crate::math::exact::compile_coupled_route_formula(
        route,
        prepared.weapon,
        upgrade,
        request.damage_multiplier(),
        data,
        maxima,
    )?;
    let evaluate = |combat| {
        evaluate_allocation_with_formulas(
            combat,
            request,
            prepared,
            aow_choice,
            upgrade,
            Some(route),
            data,
            Some(&ar_formula),
            Some(&route_formula),
        )
    };
    // Route damage dominates evaluation cost. For AR and bleed objectives the leading score
    // and AR total do not involve the route, so a candidate behind on them is skipped.
    let route_free_prefix = !request.objective.scores_skill();
    let route_free_key = |combat| {
        objective_key_with_formulas(
            combat,
            request,
            prepared,
            aow_choice,
            upgrade,
            None,
            data,
            Some(&ar_formula),
            None,
        )
        .map(|(key, _)| key.components())
    };
    // Tabulated route parts give the same exact damage as the formula with sums of
    // precomputed values; without them every hit is multiplied out again.
    let parts = route_formula.parts()?;
    let key_at = |combat| -> Result<[ExactRational; KEY], String> {
        let Some((first_parts, full_parts)) = &parts else {
            return objective_key_with_formulas(
                combat,
                request,
                prepared,
                aow_choice,
                upgrade,
                Some(route),
                data,
                Some(&ar_formula),
                Some(&route_formula),
            )
            .map(|(key, _)| key.components());
        };
        let mut key = route_free_key(combat)?;
        let stats = stats_with_combat(request.current_stats, combat);
        let effective = effective_str_for_weapon(request, prepared.weapon, stats.str);
        let first = first_parts.evaluate(&stats, effective)?;
        let full = full_parts.evaluate(&stats, effective)?;
        match request.objective {
            OptimizeObjective::AowFirstHit => key[0] = first.clone(),
            OptimizeObjective::AowFullSequence => key[0] = full.clone(),
            _ => {}
        }
        key[2] = full;
        key[3] = first;
        Ok(key)
    };
    let coupled = route.coupled_stats(data, search.active);
    let mut enumerated = *search;
    let mut separable = *search;
    for (stat, coupled) in coupled.into_iter().enumerate() {
        enumerated.active[stat] &= coupled;
        separable.active[stat] &= !coupled;
    }
    let base = key_at(search.mins)?;
    let route_free_base = route_free_key(search.mins)?;
    let budget = usize::from(separable.max_active_spend());
    let mut deltas = std::array::from_fn(|_| Vec::new());
    for stat in (0..COMBAT_STAT_COUNT).filter(|&stat| separable.active[stat]) {
        let cap = usize::from(search.maxs[stat] - search.mins[stat]).min(budget);
        for add in 0..=cap {
            progress.poll()?;
            let mut combat = search.mins;
            combat[stat] += add as u8;
            let Some((first_parts, full_parts)) = &parts else {
                let value = key_at(combat)?;
                deltas[stat].push(std::array::from_fn(|component| {
                    &value[component] - &base[component]
                }));
                continue;
            };
            // Only the route parts that read this stat change.
            let free = route_free_key(combat)?;
            let mut delta: [ExactRational; KEY] =
                std::array::from_fn(|component| &free[component] - &route_free_base[component]);
            let old_stats = stats_with_combat(request.current_stats, search.mins);
            let new_stats = stats_with_combat(request.current_stats, combat);
            let old = (
                &old_stats,
                effective_str_for_weapon(request, prepared.weapon, old_stats.str),
            );
            let new = (
                &new_stats,
                effective_str_for_weapon(request, prepared.weapon, new_stats.str),
            );
            let first = first_parts.delta(stat, old, new)?;
            let full = full_parts.delta(stat, old, new)?;
            match request.objective {
                OptimizeObjective::AowFirstHit => delta[0] = first.clone(),
                OptimizeObjective::AowFullSequence => delta[0] = full.clone(),
                _ => {}
            }
            delta[2] = full;
            delta[3] = first;
            deltas[stat].push(delta);
        }
    }
    let mut poll_error = None;
    let solved = exact_dp::solve_exact_compact::<KEY>(
        &std::array::from_fn(|_| ExactRational::zero()),
        &deltas,
        search.mins,
        separable.active,
        budget,
        false,
        None,
        false,
        &mut || poll_continues(progress, &mut poll_error),
    )
    .map_err(|error| poll_error.take().unwrap_or(error))?;
    let completion_values = solved
        .combat
        .iter()
        .map(|combat| {
            combat.map(|combat| {
                std::array::from_fn(|component| {
                    (0..COMBAT_STAT_COUNT)
                        .filter(|&stat| separable.active[stat])
                        .fold(ExactRational::zero(), |sum, stat| {
                            sum + &deltas[stat][usize::from(combat[stat] - search.mins[stat])]
                                [component]
                        })
                })
            })
        })
        .collect::<Vec<Option<[ExactRational; KEY]>>>();
    // Best completion per coupled spend, with coupled stats still at their minimums.
    let inactive_capacity = search.inactive_capacity();
    let mut completions = Vec::new();
    for spent in 0..=enumerated.max_active_spend() {
        let left = search.remaining_free - spent;
        let mut best: Option<([ExactRational; KEY], [u8; COMBAT_STAT_COUNT])> = None;
        for separable_spent in left.saturating_sub(inactive_capacity)..=left.min(budget as u16) {
            progress.poll()?;
            let (Some(mut combat), Some(value)) = (
                solved.combat[usize::from(separable_spent)],
                &completion_values[usize::from(separable_spent)],
            ) else {
                continue;
            };
            fill_inactive_stats(search, &mut combat, left - separable_spent);
            if best.as_ref().is_none_or(|(current, current_combat)| {
                value > current || value == current && combat < *current_combat
            }) {
                best = Some((value.clone(), combat));
            }
        }
        completions.push(best);
    }
    if let Some((first, full)) = &parts {
        let heads = std::array::from_fn(|component| match (component, request.objective) {
            (0, OptimizeObjective::AowFirstHit) | (3, _) => {
                coupled::Head::Route { first_hit: true }
            }
            (0, OptimizeObjective::AowFullSequence) | (2, _) => {
                coupled::Head::Route { first_hit: false }
            }
            _ => coupled::Head::Separable,
        });
        // AR and bleed are separable, so the coupled stats' own deltas give their heads.
        let mut separable_deltas = Vec::new();
        for stat in (0..COMBAT_STAT_COUNT).filter(|&stat| enumerated.active[stat]) {
            let cap = u16::from(search.maxs[stat] - search.mins[stat]).min(search.remaining_free);
            let mut values = Vec::with_capacity(usize::from(cap) + 1);
            for add in 0..=cap {
                progress.poll()?;
                let mut combat = search.mins;
                combat[stat] += add as u8;
                let value = route_free_key(combat)?;
                values.push(std::array::from_fn(|component| {
                    &value[component] - &route_free_base[component]
                }));
            }
            separable_deltas.push((stat, values));
        }
        let tails: Vec<_> = completions
            .iter()
            .map(|completion| completion.as_ref().map(|(tail, _)| tail.clone()))
            .collect();
        let combats: Vec<_> = completions
            .iter()
            .map(|completion| completion.as_ref().map(|(_, combat)| *combat))
            .collect();
        // A candidate reads coupled stats over their caps and every other stat at its minimum.
        let reachable = |stat: usize, raw_str: bool| {
            let low = search.mins[stat];
            let high = if enumerated.active[stat] {
                low + (search.maxs[stat] - low).min(search.remaining_free.min(255) as u8)
            } else {
                low
            };
            if stat == 0 && !raw_str {
                (
                    effective_str_for_weapon(request, prepared.weapon, low),
                    effective_str_for_weapon(request, prepared.weapon, high),
                )
            } else {
                (u16::from(low), u16::from(high))
            }
        };
        let exact = coupled::exact_components(
            heads,
            (first, full),
            &route_free_base,
            &separable_deltas,
            search.mins,
            &tails,
            reachable,
        )?;
        let coupled_stats: Vec<usize> = (0..COMBAT_STAT_COUNT)
            .filter(|&stat| enumerated.active[stat])
            .collect();
        let effective = |strength| effective_str_for_weapon(request, prepared.weapon, strength);
        let best = match coupled::normalize_i256_fast(&exact) {
            Some(wide) => coupled::best_allocation(
                &wide,
                &enumerated,
                &coupled_stats,
                &combats,
                effective,
                progress,
            )?,
            None => {
                let normalized = coupled::normalize(&exact);
                match coupled::narrow(&normalized) {
                    Some(wide) => coupled::best_allocation(
                        &wide,
                        &enumerated,
                        &coupled_stats,
                        &combats,
                        effective,
                        progress,
                    )?,
                    None => coupled::best_allocation(
                        &normalized,
                        &enumerated,
                        &coupled_stats,
                        &combats,
                        effective,
                        progress,
                    )?,
                }
            }
        };
        return Ok(evaluate(
            best.ok_or_else(|| "no feasible skill allocation".to_string())?,
        )?);
    }
    let mut best: Option<([ExactRational; KEY], [u8; COMBAT_STAT_COUNT])> = None;
    let mut error = None;
    let mut current = search.mins;
    // Uncoupled stats are filled like inactive ones here; only the coupled values are used.
    enumerated.visit(&mut current, |filled| {
        let spent = (0..COMBAT_STAT_COUNT)
            .filter(|&stat| enumerated.active[stat])
            .map(|stat| u16::from(filled[stat] - search.mins[stat]))
            .sum::<u16>();
        let mut allocation = search.mins;
        for stat in (0..COMBAT_STAT_COUNT).filter(|&stat| enumerated.active[stat]) {
            allocation[stat] = filled[stat];
        }
        let candidate = progress.poll().and_then(|()| {
            let (tail, completion) = completions[usize::from(spent)]
                .as_ref()
                .ok_or_else(|| "feasible coupled allocation has no completion".to_string())?;
            if route_free_prefix && let Some((current, _)) = &best {
                let head = route_free_key(allocation)?;
                let prefix = [&head[0] + &tail[0], &head[1] + &tail[1]];
                if prefix.as_slice() < &current[..2] {
                    return Ok(None);
                }
            }
            let head = key_at(allocation)?;
            let mut combat = *completion;
            for stat in (0..COMBAT_STAT_COUNT).filter(|&stat| enumerated.active[stat]) {
                combat[stat] = allocation[stat];
            }
            Ok(Some((
                std::array::from_fn(|component| &head[component] + &tail[component]),
                combat,
            )))
        });
        match candidate {
            Ok(None) => true,
            Ok(Some((key, combat))) => {
                if best.as_ref().is_none_or(|(current, current_combat)| {
                    key > *current || key == *current && combat < *current_combat
                }) {
                    best = Some((key, combat));
                }
                true
            }
            Err(failure) => {
                error = Some(failure);
                false
            }
        }
    });
    if let Some(error) = error {
        return Err(error);
    }
    let (_, combat) = best.ok_or_else(|| "no feasible skill allocation".to_string())?;
    Ok(evaluate(combat)?)
}

#[allow(clippy::too_many_arguments)]
fn primary_delta(
    stat: usize,
    combat: [u8; COMBAT_STAT_COUNT],
    base: &ObjectiveAllocation,
    request: &OptimizeRequest,
    prepared: &PreparedWeapon<'_>,
    choice: &AowChoice<'_>,
    upgrade: u8,
    data: &GameData,
    formula: &crate::math::exact::ExactArFormula,
) -> Result<ObjectiveKey, String> {
    let old_stats = stats_with_combat(request.current_stats, base.combat);
    let new_stats = stats_with_combat(request.current_stats, combat);
    let (ar_total, physical) = formula.primary_delta(
        stat,
        &old_stats,
        &new_stats,
        effective_str_for_weapon(request, prepared.weapon, old_stats.str),
        effective_str_for_weapon(request, prepared.weapon, new_stats.str),
        prepared.weapon.disable_two_hand_bonus,
        request.objective == OptimizeObjective::MaxPhysicalAr,
    )?;
    let bleed = if stat == STAT_ARC {
        crate::math::exact::exact_bleed(prepared.weapon, upgrade, &new_stats, data, choice.aow)?
            - &base.key.bleed
    } else {
        ExactRational::zero()
    };
    let score = match request.objective {
        OptimizeObjective::MaxAr => ar_total.clone(),
        OptimizeObjective::MaxPhysicalAr => physical,
        OptimizeObjective::BleedThenAr => bleed.clone(),
        _ => ExactRational::zero(),
    };
    Ok(ObjectiveKey {
        score,
        ar_total,
        bleed,
        ..ObjectiveKey::default()
    })
}

#[allow(clippy::too_many_arguments)]
fn evaluate_objective_allocation(
    combat: [u8; COMBAT_STAT_COUNT],
    request: &OptimizeRequest,
    prepared: &PreparedWeapon<'_>,
    aow_choice: &AowChoice<'_>,
    upgrade: u8,
    route: Option<ScalarRouteRef<'_, '_>>,
    data: &GameData,
) -> Result<ObjectiveAllocation, String> {
    evaluate_allocation_with_formulas(
        combat, request, prepared, aow_choice, upgrade, route, data, None, None,
    )
}

#[allow(clippy::too_many_arguments)]
fn evaluate_allocation_with_formulas(
    combat: [u8; COMBAT_STAT_COUNT],
    request: &OptimizeRequest,
    prepared: &PreparedWeapon<'_>,
    aow_choice: &AowChoice<'_>,
    upgrade: u8,
    route: Option<ScalarRouteRef<'_, '_>>,
    data: &GameData,
    ar_formula: Option<&crate::math::exact::ExactArFormula>,
    route_formula: Option<&crate::math::exact::ExactScalarRouteFormula>,
) -> Result<ObjectiveAllocation, String> {
    let (key, components) = objective_key_with_formulas(
        combat,
        request,
        prepared,
        aow_choice,
        upgrade,
        route,
        data,
        ar_formula,
        route_formula,
    )?;
    Ok(ObjectiveAllocation {
        key,
        ar: project_damage(&components)?,
        combat,
        route_id: route.map(|route| route.route_id_arc()),
    })
}

/// An allocation's exact key and AR components, without the display projection that
/// candidate comparisons never read.
#[allow(clippy::too_many_arguments)]
fn objective_key_with_formulas(
    combat: [u8; COMBAT_STAT_COUNT],
    request: &OptimizeRequest,
    prepared: &PreparedWeapon<'_>,
    aow_choice: &AowChoice<'_>,
    upgrade: u8,
    route: Option<ScalarRouteRef<'_, '_>>,
    data: &GameData,
    ar_formula: Option<&crate::math::exact::ExactArFormula>,
    route_formula: Option<&crate::math::exact::ExactScalarRouteFormula>,
) -> Result<
    (
        ObjectiveKey,
        [ExactRational; crate::model::DAMAGE_TYPE_COUNT],
    ),
    String,
> {
    let stats = stats_with_combat(request.current_stats, combat);
    let effective_str_value = effective_str_for_weapon(request, prepared.weapon, stats.str);
    let mut components = match ar_formula {
        Some(formula) => formula.evaluate(
            &stats,
            effective_str_value,
            prepared.weapon.disable_two_hand_bonus,
        )?,
        None => crate::math::exact::exact_ar(
            prepared.weapon,
            upgrade,
            &stats,
            effective_str_value,
            data,
        )?,
    };
    let multiplier = model_coefficient(request.damage_multiplier())?;
    for (index, value) in components.iter_mut().enumerate() {
        if let Some(ash) = aow_choice.aow
            && ash.buff_attack_power[index] != 0.0
        {
            *value += model_coefficient(ash.buff_attack_power[index])?;
        }
        if !multiplier.is_one() {
            *value *= &multiplier;
        }
    }
    let ar_total = sum_components(&components);
    let bleed =
        crate::math::exact::exact_bleed(prepared.weapon, upgrade, &stats, data, aow_choice.aow)?;
    let (first, full) = match (route_formula, route) {
        (Some(formula), _) => formula.evaluate(&stats, effective_str_value)?,
        (None, Some(route)) => crate::math::exact::exact_scalar_route(
            route,
            prepared.weapon,
            upgrade,
            &stats,
            effective_str_value,
            request.damage_multiplier(),
            data,
        )?,
        (None, None) => (ExactRational::zero(), ExactRational::zero()),
    };
    let score = match request.objective {
        OptimizeObjective::MaxAr => ar_total.clone(),
        OptimizeObjective::MaxPhysicalAr => components[0].clone(),
        OptimizeObjective::BleedThenAr => bleed.clone(),
        OptimizeObjective::AowFirstHit => first.clone(),
        OptimizeObjective::AowFullSequence => full.clone(),
    };
    Ok((
        ObjectiveKey {
            score,
            ar_total,
            aow_full: full,
            aow_first: first,
            bleed,
        },
        components,
    ))
}

/// DP `should_continue` adapter that keeps a failed poll's own error (for example a
/// poisoned progress lock) instead of the solver's generic cancellation.
fn poll_continues(progress: &mut impl SearchProgress, error: &mut Option<SearchError>) -> bool {
    match progress.poll() {
        Ok(()) => true,
        Err(poll_error) => {
            *error = Some(poll_error);
            false
        }
    }
}

fn model_coefficient(value: f32) -> Result<ExactRational, String> {
    crate::math::exact::rational(value, "model coefficient")
}

fn minimum_ar_loss_bps(ar_loss: &ExactRational, max_ar: &ExactRational) -> Result<u16, String> {
    if max_ar.is_zero() {
        return Ok(0);
    }
    let scaled = (ar_loss * ExactRational::from_integer(BigInt::from(10_000))) / max_ar;
    let scaled = scaled.to_big();
    let (quotient, remainder) = scaled.numer().div_rem(scaled.denom());
    let bps = quotient
        + if remainder.is_zero() {
            BigInt::from(0)
        } else {
            BigInt::from(1)
        };
    bps.to_u16()
        .ok_or_else(|| "AR loss basis points exceed the supported range".to_string())
}

fn metric_from_allocation(value: &ObjectiveAllocation) -> Result<CandidateMetric, String> {
    Ok(CandidateMetric {
        score: project(&value.key.score)?,
        ar: value.ar,
        aow_first_hit_damage: project(&value.key.aow_first)?,
        aow_full_sequence_damage: project(&value.key.aow_full)?,
    })
}

fn stats_with_combat(mut stats: Stats, combat: [u8; COMBAT_STAT_COUNT]) -> Stats {
    stats.str = combat[STAT_STR];
    stats.dex = combat[STAT_DEX];
    stats.int = combat[STAT_INT];
    stats.fai = combat[STAT_FAI];
    stats.arc = combat[STAT_ARC];
    stats
}

#[cfg(test)]
fn add_objective_key(left: &ObjectiveKey, right: &ObjectiveKey) -> ObjectiveKey {
    ObjectiveKey {
        score: &left.score + &right.score,
        ar_total: &left.ar_total + &right.ar_total,
        aow_full: &left.aow_full + &right.aow_full,
        aow_first: &left.aow_first + &right.aow_first,
        bleed: &left.bleed + &right.bleed,
    }
}

fn get_or_compile_ar_formula<'a>(
    cached: &'a mut Option<crate::math::exact::ExactArFormula>,
    weapon: &Weapon,
    upgrade: u8,
    data: &GameData,
    maxima: [u16; COMBAT_STAT_COUNT],
) -> Result<&'a crate::math::exact::ExactArFormula, SearchError> {
    if cached.is_none() {
        *cached = Some(crate::math::exact::compile_ar_formula(
            weapon, upgrade, data, maxima,
        )?);
    }
    Ok(cached
        .as_ref()
        .expect("cached AR formula was just initialized"))
}

fn better_objective_allocation(
    candidate: &ObjectiveAllocation,
    current: &ObjectiveAllocation,
) -> bool {
    candidate.key > current.key || candidate.key == current.key && candidate.combat < current.combat
}

fn exact_candidate<'a>(
    request: &OptimizeRequest,
    data: &'a GameData,
    weapons: &[PreparedWeapon<'a>],
    prepared_idx: usize,
    aow_idx: usize,
    upgrade: u8,
    stats: Stats,
) -> Result<ScoredCandidate, SearchError> {
    let prepared = &weapons[prepared_idx];
    let choice = &prepared.aow_choices[aow_idx];
    let index = data.search_index();
    let routes = handled_route_set(
        choice,
        index,
        data,
        weapon_uses_two_handing(request, prepared.weapon),
    )?
    .ok_or_else(|| "supported per-hit attack-power effect is not implemented".to_string())?;
    let base = evaluate_objective_allocation(
        stats.combat_array(),
        request,
        prepared,
        choice,
        upgrade,
        None,
        data,
    )?;
    let effective_str_value = effective_str_for_weapon(request, prepared.weapon, stats.str);
    let mut best = None;
    for route in routes.iter() {
        let mut candidate = base.clone();
        let (first, full) = crate::math::exact::exact_scalar_route(
            routes.view(route),
            prepared.weapon,
            upgrade,
            &stats,
            effective_str_value,
            request.damage_multiplier(),
            data,
        )?;
        candidate.key.aow_first = first;
        candidate.key.aow_full = full;
        match request.objective {
            OptimizeObjective::AowFirstHit => candidate.key.score = candidate.key.aow_first.clone(),
            OptimizeObjective::AowFullSequence => {
                candidate.key.score = candidate.key.aow_full.clone()
            }
            _ => {}
        }
        candidate.route_id = Some(Arc::clone(&route.route_id));
        if best
            .as_ref()
            .is_none_or(|current| better_objective_allocation(&candidate, current))
        {
            best = Some(candidate);
        }
    }
    let best = best.unwrap_or(base);
    Ok(ScoredCandidate {
        prepared_idx,
        aow_idx,
        upgrade,
        stats,
        metric: metric_from_allocation(&best)?,
        key: best.key,
        route_id: best.route_id,
    })
}

fn materialize_scored_candidates(
    request: &OptimizeRequest,
    data: &GameData,
    weapons: &[PreparedWeapon<'_>],
    candidates: Vec<ScoredCandidate>,
) -> Result<Vec<OptimizeResult>, SearchError> {
    if rayon::current_num_threads() > 1 && candidates.len() >= PARALLEL_MATERIALIZE_MIN_CANDIDATES {
        materialize_scored_candidates_parallel(
            request,
            data,
            weapons,
            candidates,
            &|| true,
            None,
            Instant::now(),
        )
    } else {
        materialize_scored_candidates_with_cancel(request, data, weapons, candidates, &mut || true)
    }
}

type MaterializeProgress<'a> = Mutex<(
    &'a mut (dyn FnMut(ProgressSnapshot) + Send),
    ProgressSnapshot,
)>;

fn materialize_scored_candidates_parallel(
    request: &OptimizeRequest,
    data: &GameData,
    weapons: &[PreparedWeapon<'_>],
    candidates: Vec<ScoredCandidate>,
    should_continue: &(dyn Fn() -> bool + Sync),
    progress: Option<&MaterializeProgress<'_>>,
    started: Instant,
) -> Result<Vec<OptimizeResult>, SearchError> {
    // Scoring has already grouped, bounded and ordered this batch. Collecting
    // per-candidate results in index order preserves exact rank and error order.
    debug_assert!(candidates.len() <= request.top_k);
    let damage_multiplier = request.damage_multiplier();
    let cancelled = AtomicBool::new(false);
    let progress_poisoned = AtomicBool::new(false);
    let results: Vec<Result<OptimizeResult, SearchError>> = candidates
        .into_par_iter()
        .map(|candidate| {
            let mut local_continue = || {
                if let Some(progress) = progress {
                    let Ok(mut guard) = progress.lock() else {
                        progress_poisoned.store(true, Ordering::Relaxed);
                        cancelled.store(true, Ordering::Relaxed);
                        return false;
                    };
                    if cancelled.load(Ordering::Relaxed) {
                        return false;
                    }
                    let (callback, snapshot) = &mut *guard;
                    snapshot.elapsed_ms = started.elapsed().as_millis() as u64;
                    callback(*snapshot);
                    if !should_continue() {
                        cancelled.store(true, Ordering::Relaxed);
                        return false;
                    }
                    true
                } else {
                    if cancelled.load(Ordering::Relaxed) {
                        return false;
                    }
                    if !should_continue() {
                        cancelled.store(true, Ordering::Relaxed);
                        return false;
                    }
                    true
                }
            };
            materialize_scored_candidate(
                candidate,
                request,
                data,
                weapons,
                damage_multiplier,
                &mut local_continue,
            )
        })
        .collect();
    if progress_poisoned.load(Ordering::Relaxed) {
        return Err(SearchError::Failed(
            "failed to lock materialization progress".to_string(),
        ));
    }
    let mut materialized = Vec::with_capacity(results.len());
    for result in results {
        match result {
            Ok(row) => materialized.push(row),
            Err(error @ SearchError::Failed(_)) => return Err(error),
            Err(SearchError::Cancelled) => return Err(SearchError::Cancelled),
        }
    }
    if cancelled.load(Ordering::Relaxed) || !should_continue() {
        return Err(SearchError::Cancelled);
    }
    Ok(materialized)
}

fn materialize_scored_candidates_with_cancel(
    request: &OptimizeRequest,
    data: &GameData,
    weapons: &[PreparedWeapon<'_>],
    candidates: Vec<ScoredCandidate>,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<Vec<OptimizeResult>, SearchError> {
    // Scoring has already grouped, bounded and ordered this batch. Hydration
    // preserves its exact keys and every final tie-break field.
    debug_assert!(candidates.len() <= request.top_k);
    let damage_multiplier = request.damage_multiplier();
    let mut results = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        let result = materialize_scored_candidate(
            candidate,
            request,
            data,
            weapons,
            damage_multiplier,
            should_continue,
        )?;
        results.push(result);
    }
    if !should_continue() {
        return Err(SearchError::Cancelled);
    }
    Ok(results)
}

fn evaluate_fixed_loadout_upgrade<'a>(
    request: &OptimizeRequest,
    data: &'a GameData,
    weapons: &[PreparedWeapon<'a>],
    upgrade: u8,
    stats: Stats,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<Option<OptimizeResult>, SearchError> {
    let mut results = Vec::with_capacity(1);
    let damage_multiplier = request.damage_multiplier();
    for (prepared_idx, prepared) in weapons.iter().enumerate() {
        if !prepared.upgrades.contains(&upgrade) {
            continue;
        }
        if !should_continue() {
            return Err(SearchError::Cancelled);
        }
        let effective_str_value = effective_str_for_weapon(request, prepared.weapon, stats.str);
        if !meets_requirements(prepared.weapon, effective_str_value, &stats) {
            continue;
        }
        for (aow_idx, _) in prepared.aow_choices.iter().enumerate() {
            if !should_continue() {
                return Err(SearchError::Cancelled);
            }
            let candidate = exact_candidate(
                request,
                data,
                weapons,
                prepared_idx,
                aow_idx,
                upgrade,
                stats,
            )?;
            if request.objective.scores_skill() && candidate.key.score <= ExactRational::zero() {
                continue;
            }
            push_scored_top_k(
                &mut results,
                candidate,
                weapons,
                ResultGroupMode::Loadout,
                1,
            );
        }
    }
    let result = results
        .pop()
        .map(|candidate| {
            materialize_scored_candidate(
                candidate,
                request,
                data,
                weapons,
                damage_multiplier,
                should_continue,
            )
        })
        .transpose()?;
    if !should_continue() {
        return Err(SearchError::Cancelled);
    }
    Ok(result)
}

fn materialize_scored_candidate(
    candidate: ScoredCandidate,
    request: &OptimizeRequest,
    data: &GameData,
    weapons: &[PreparedWeapon<'_>],
    damage_multiplier: f32,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<OptimizeResult, SearchError> {
    if !should_continue() {
        return Err(SearchError::Cancelled);
    }
    let prepared = &weapons[candidate.prepared_idx];
    let aow_choice = &prepared.aow_choices[candidate.aow_idx];
    if let Some(route_id) = candidate.route_id.as_deref()
        && !route_matches_handling(route_id, weapon_uses_two_handing(request, prepared.weapon))
    {
        return Err(format!(
            "selected AoW route {route_id} is incompatible with the requested handling"
        )
        .into());
    }
    let effective_str_value =
        effective_str_for_weapon(request, prepared.weapon, candidate.stats.str);
    let status_buildup = calculate_status_with_buffs(
        prepared,
        aow_choice,
        candidate.upgrade,
        &candidate.stats,
        data,
    )?;
    let CandidateMetric {
        score,
        ar,
        aow_first_hit_damage,
        aow_full_sequence_damage,
    } = candidate.metric;
    let aow_route = materialize_aow_route(
        candidate.route_id.as_deref(),
        prepared,
        aow_choice,
        candidate.upgrade,
        &candidate.stats,
        effective_str_value,
        damage_multiplier,
        data,
        should_continue,
    )?;
    if !should_continue() {
        return Err(SearchError::Cancelled);
    }
    let reinforce = data
        .reinforce_level(prepared.weapon.reinforce_type, candidate.upgrade)
        .ok_or_else(|| {
            format!(
                "missing reinforce row type={} level={}",
                prepared.weapon.reinforce_type, candidate.upgrade
            )
        })?;

    Ok(OptimizeResult {
        weapon_id: prepared.weapon.weapon_id,
        weapon_name: prepared.weapon.name.clone(),
        weapon_type_name: prepared.weapon.weapon_type_name.clone(),
        affinity: prepared.weapon.affinity.clone(),
        is_somber: prepared.weapon.is_somber,
        upgrade: candidate.upgrade,
        stats: candidate.stats,
        requirements: prepared.weapon.requirements,
        effective_scaling: std::array::from_fn(|idx| {
            prepared.weapon.scaling[idx] * reinforce.scaling_mult[idx]
        }),
        ar,
        aow_id: aow_choice.skill_id,
        aow_name: aow_choice.skill_name.map(str::to_string),
        bleed_buildup: project(&candidate.key.bleed)?,
        bleed_buildup_add: aow_choice
            .aow
            .map(|aow| aow.bleed_buildup_add)
            .unwrap_or(0.0),
        frost_buildup: status_buildup.frost,
        poison_buildup: status_buildup.poison,
        scarlet_rot_buildup: status_buildup.scarlet_rot,
        sleep_buildup: status_buildup.sleep,
        madness_buildup: status_buildup.madness,
        death_buildup: status_buildup.death,
        aow_first_hit_damage,
        aow_full_sequence_damage,
        aow_route,
        score,
        one_handed_stance: prepared.weapon.one_handed_stance,
        two_handed_stance: prepared.weapon.two_handed_stance,
        exact_key: candidate.key,
    })
}

#[allow(clippy::too_many_arguments)]
fn materialize_aow_route(
    selected_route: Option<&str>,
    prepared: &PreparedWeapon<'_>,
    aow_choice: &AowChoice<'_>,
    upgrade: u8,
    stats: &Stats,
    effective_str_value: u16,
    damage_multiplier: f32,
    data: &GameData,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<Option<AowRouteResult>, SearchError> {
    if !should_continue() {
        return Err(SearchError::Cancelled);
    }
    let Some(selected_route) = selected_route else {
        return Ok(None);
    };
    let index = data.search_index();
    let attack_rows = if aow_choice.row_set_id == NO_ROW_SET {
        if !prepared.weapon.can_change_aow {
            let exact_rows = select_attack_rows(
                data.native_skill_attack_rows(prepared.weapon.weapon_id),
                prepared.weapon,
            );
            if exact_rows.is_empty() {
                if let Some(skill_id) = aow_choice.skill_id {
                    select_aow_attack_rows(skill_id, prepared.weapon, data)
                } else {
                    Vec::new()
                }
            } else {
                exact_rows
            }
        } else if let Some(skill_id) = aow_choice.skill_id {
            select_aow_attack_rows(skill_id, prepared.weapon, data)
        } else {
            Vec::new()
        }
    } else {
        index.row_set_rows(aow_choice.row_set_id, data)
    };
    if attack_rows.is_empty() {
        return Ok(None);
    }
    let routes = calculate_aow_routes_scaled_with_cancel(
        prepared.weapon,
        &attack_rows,
        upgrade,
        stats,
        effective_str_value,
        damage_multiplier,
        data,
        Some(selected_route),
        &mut || should_continue(),
    )?;
    let route = routes
        .into_iter()
        .find(|route| route.route_id == selected_route)
        .ok_or_else(|| {
            format!("selected exact route {selected_route} is missing during materialization")
        })?;
    Ok(Some(route))
}

fn calculate_status_with_buffs(
    prepared: &PreparedWeapon<'_>,
    aow_choice: &AowChoice<'_>,
    upgrade: u8,
    stats: &Stats,
    data: &GameData,
) -> Result<StatusBuildup, String> {
    apply_aow_status_buffs(
        calculate_status_buildup(prepared.weapon, upgrade, stats, data)?,
        prepared.weapon,
        upgrade,
        stats,
        data,
        aow_choice.aow,
    )
}

#[cfg(test)]
fn calculate_bleed_with_buffs(
    prepared: &PreparedWeapon<'_>,
    aow_choice: &AowChoice<'_>,
    upgrade: u8,
    stats: &Stats,
    data: &GameData,
) -> Result<f32, String> {
    crate::math::apply_aow_bleed_buffs(
        crate::math::calculate_bleed_buildup(prepared.weapon, upgrade, stats, data)?,
        prepared.weapon,
        upgrade,
        stats,
        data,
        aow_choice.aow,
    )
}

fn weapon_ar_dominance_inputs_nonnegative(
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
    use super::*;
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

#[cfg(test)]
mod tests;
