//! Exact objective keys, primary allocation preparation, independent and coupled
//! stat allocation solvers, and route/AR formula evaluation helpers.

use super::*;

/// Keys compare field by field in declaration order (the derived `Ord`), so the field order
/// is the tie order: score, then total AR, full sequence, first hit and bleed.
#[derive(Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct ObjectiveKey {
    pub(super) score: ExactRational,
    pub(super) ar_total: ExactRational,
    pub(super) aow_full: ExactRational,
    pub(super) aow_first: ExactRational,
    pub(super) bleed: ExactRational,
}

impl ObjectiveKey {
    pub(super) fn components(&self) -> [ExactRational; KEY] {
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
pub(super) struct ObjectiveAllocation {
    pub(super) key: ObjectiveKey,
    pub(super) ar: DamageBreakdown,
    pub(super) combat: [u8; COMBAT_STAT_COUNT],
    pub(super) route_id: Option<Arc<str>>,
}

#[derive(Debug)]
pub(super) struct PrimaryPreparation {
    ar_formula: crate::math::exact::ExactArFormula,
    base: ObjectiveAllocation,
    values: Arc<[Vec<ObjectiveKey>; COMBAT_STAT_COUNT]>,
}

#[derive(Debug)]
pub(super) struct PrimaryAllocationPlan {
    pub(super) base: ObjectiveAllocation,
    pub(super) values: Arc<[Vec<ObjectiveKey>; COMBAT_STAT_COUNT]>,
    pub(super) additions: Arc<DpAdditions>,
    pub(super) best_primary: Option<ObjectiveAllocation>,
    pub(super) exact_unique_combat: Option<[u8; COMBAT_STAT_COUNT]>,
}

pub(super) fn formula_max_stats(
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
pub(super) fn max_bleed<'a, 'c>(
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

pub(super) fn primary_effect_key(choice: &AowChoice<'_>) -> [u32; 9] {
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
pub(super) fn prepare_primary_allocations<P: SearchProgress>(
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
pub(super) fn exact_unique_primary_allocation<P: SearchProgress>(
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

pub(super) fn unique_primary_combat(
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
pub(super) fn best_objective_allocation<P>(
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
pub(super) fn coupled_route_allocation<P: SearchProgress>(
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
pub(super) fn evaluate_objective_allocation(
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
pub(super) fn evaluate_allocation_with_formulas(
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

pub(super) fn model_coefficient(value: f32) -> Result<ExactRational, String> {
    crate::math::exact::rational(value, "model coefficient")
}

pub(super) fn minimum_ar_loss_bps(
    ar_loss: &ExactRational,
    max_ar: &ExactRational,
) -> Result<u16, String> {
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

pub(super) fn metric_from_allocation(
    value: &ObjectiveAllocation,
) -> Result<CandidateMetric, String> {
    Ok(CandidateMetric {
        score: project(&value.key.score)?,
        ar: value.ar,
        aow_first_hit_damage: project(&value.key.aow_first)?,
        aow_full_sequence_damage: project(&value.key.aow_full)?,
    })
}

pub(super) fn stats_with_combat(mut stats: Stats, combat: [u8; COMBAT_STAT_COUNT]) -> Stats {
    stats.str = combat[STAT_STR];
    stats.dex = combat[STAT_DEX];
    stats.int = combat[STAT_INT];
    stats.fai = combat[STAT_FAI];
    stats.arc = combat[STAT_ARC];
    stats
}

#[cfg(test)]
pub(super) fn add_objective_key(left: &ObjectiveKey, right: &ObjectiveKey) -> ObjectiveKey {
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

pub(super) fn better_objective_allocation(
    candidate: &ObjectiveAllocation,
    current: &ObjectiveAllocation,
) -> bool {
    candidate.key > current.key || candidate.key == current.key && candidate.combat < current.combat
}
