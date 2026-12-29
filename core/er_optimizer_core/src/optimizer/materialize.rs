//! Fixed-loadout and upgrade-series evaluators, AR/bleed frontier builders,
//! and final candidate materialization into public result records.

use super::*;

pub struct PreparedLoadoutEvaluator<'a> {
    pub(super) template: OptimizeRequest,
    pub(super) data: &'a GameData,
    pub(super) weapons: Arc<[PreparedWeapon<'a>]>,
}

pub struct PreparedUpgradeSeriesEvaluator<'a> {
    pub(super) template: OptimizeRequest,
    pub(super) data: &'a GameData,
    pub(super) weapons: Arc<[PreparedWeapon<'a>]>,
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

pub(super) fn ar_bleed_candidates_with_reuse(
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

pub(super) fn exact_candidate<'a>(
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

pub(super) fn materialize_scored_candidates(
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

pub(super) fn materialize_scored_candidates_parallel(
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

pub(super) fn materialize_scored_candidates_with_cancel(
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

pub(super) fn evaluate_fixed_loadout_upgrade<'a>(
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

pub(super) fn materialize_scored_candidate(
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
pub(super) fn materialize_aow_route(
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

pub(super) fn calculate_status_with_buffs(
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
pub(super) fn calculate_bleed_with_buffs(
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
