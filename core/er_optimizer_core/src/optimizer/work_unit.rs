//! Single work-unit search engines: the exact DP solver over upgrades and Ashes
//! and the exhaustive test oracle.

use super::*;

/// Test oracle for the DP search.
#[cfg(test)]
pub(super) fn search_work_unit_exhaustive<P>(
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

#[cfg(test)]
#[cfg(test)]
pub(super) fn search_dp_work_unit<P>(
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
pub(super) fn search_dp_work_unit_inner<'a, P>(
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
