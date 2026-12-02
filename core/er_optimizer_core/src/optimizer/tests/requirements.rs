use super::*;
use crate::model::StanceMove;

type LoadoutKey = (u32, u8, Option<u16>);

fn small_bleed_request(
    weapon: &str,
    aow: Option<&str>,
    objective: OptimizeObjective,
) -> OptimizeRequest {
    let mut request = base_request();
    request.character_level = 20;
    request.weapon_name = Some(weapon.to_string());
    request.affinity = None;
    request.aow_name = aow.map(str::to_string);
    request.standard_max_upgrade = 3;
    request.somber_max_upgrade = 1;
    request.exact_upgrade = false;
    request.result_grouping = ResultGrouping::Loadout;
    request.objective = objective;
    request.top_k = 1_000;
    request
}

/// Every allocation of the level's free points inside the request's floors, locks and the
/// weapon's own requirements, without the relevant-stat narrowing the search uses.
fn every_allocation(
    request: &OptimizeRequest,
    constraints: CombatConstraints,
    weapon: &Weapon,
) -> Vec<[u8; COMBAT_STAT_COUNT]> {
    let requirement_mins = weapon_requirement_mins(request, weapon, 0);
    let mut mins = constraints.mins;
    let mut budget = i32::from(constraints.remaining_free);
    for idx in 0..COMBAT_STAT_COUNT {
        if requirement_mins[idx] > mins[idx] {
            budget -= i32::from(requirement_mins[idx] - mins[idx]);
            mins[idx] = requirement_mins[idx];
        }
    }
    let mut out = Vec::new();
    if budget < 0
        || mins
            .iter()
            .zip(constraints.maxs)
            .any(|(min, max)| *min > max)
    {
        return out;
    }
    fn visit(
        idx: usize,
        budget: u16,
        mins: &[u8; COMBAT_STAT_COUNT],
        maxs: &[u8; COMBAT_STAT_COUNT],
        current: &mut [u8; COMBAT_STAT_COUNT],
        out: &mut Vec<[u8; COMBAT_STAT_COUNT]>,
    ) {
        if idx == COMBAT_STAT_COUNT {
            if budget == 0 {
                out.push(*current);
            }
            return;
        }
        let cap = u16::from(maxs[idx] - mins[idx]).min(budget);
        for add in 0..=cap {
            current[idx] = mins[idx] + add as u8;
            visit(idx + 1, budget - add, mins, maxs, current, out);
        }
    }
    let mut current = mins;
    visit(
        0,
        budget as u16,
        &mins,
        &constraints.maxs,
        &mut current,
        &mut out,
    );
    out
}

/// The exact key of every allocation of every loadout the unrestricted request prepares.
fn exhaustive_keys(request: &OptimizeRequest, data: &GameData) -> Vec<(LoadoutKey, ObjectiveKey)> {
    let constraints = build_combat_constraints(request, data).expect("constraints");
    let weapons = prepare_weapons(request, data, constraints).expect("prepared weapons");
    let mut out = Vec::new();
    for (prepared_idx, prepared) in weapons.iter().enumerate() {
        assert_eq!(prepared.arc_floor, 0);
        for combat in every_allocation(request, constraints, prepared.weapon) {
            let stats = stats_with_combat(request.current_stats, combat);
            for (aow_idx, choice) in prepared.aow_choices.iter().enumerate() {
                for &upgrade in &prepared.upgrades {
                    let candidate = exact_candidate(
                        request,
                        data,
                        &weapons,
                        prepared_idx,
                        aow_idx,
                        upgrade,
                        stats,
                    )
                    .expect("exact candidate");
                    out.push((
                        (prepared.weapon.weapon_id, upgrade, choice.skill_id),
                        candidate.key,
                    ));
                }
            }
        }
    }
    out
}

fn best_per_loadout(
    keys: &[(LoadoutKey, ObjectiveKey)],
    admit: impl Fn(&ObjectiveKey) -> bool,
) -> Vec<(LoadoutKey, ObjectiveKey)> {
    let mut best: HashMap<LoadoutKey, ObjectiveKey> = HashMap::new();
    for (loadout, key) in keys.iter().filter(|(_, key)| admit(key)) {
        let entry = best.entry(*loadout).or_insert_with(|| key.clone());
        if key > entry {
            *entry = key.clone();
        }
    }
    let mut rows: Vec<_> = best.into_iter().collect();
    rows.sort_by_key(|row| row.0);
    rows
}

fn row_keys(rows: &[OptimizeResult]) -> Vec<(LoadoutKey, ObjectiveKey)> {
    let mut keys: Vec<_> = rows
        .iter()
        .map(|row| {
            (
                (row.weapon_id, row.upgrade, row.aow_id),
                row.exact_key.clone(),
            )
        })
        .collect();
    keys.sort_by_key(|key| key.0);
    keys
}

fn integer(value: u32) -> ExactRational {
    ExactRational::from_integer(BigInt::from(value))
}

/// Thresholds across the observed values, so some loadouts meet each and some do not.
fn spread_thresholds(values: impl Iterator<Item = ExactRational>) -> Vec<u32> {
    let mut floors: Vec<u32> = values
        .map(|value| value.floor().to_u32().expect("small value"))
        .collect();
    floors.sort_unstable();
    floors.dedup();
    let last = *floors.last().expect("observed values");
    let mut out: Vec<u32> = [0, floors.len() / 4, floors.len() / 2, 3 * floors.len() / 4]
        .into_iter()
        .map(|idx| floors[idx].max(1))
        .chain([last.max(1), last + 1])
        .collect();
    out.dedup();
    out
}

#[test]
fn bleed_floor_matches_every_arc_value() {
    for data in [load_data(), load_convergence_data()] {
        let request = base_request();
        let bleed_ashes: Vec<&Aow> = data
            .aows
            .iter()
            .filter(|ash| ash.bleed_buildup_add > 0.0 || ash.scaling_status_add.bleed > 0.0)
            .take(3)
            .collect();
        let mut checked = 0;
        for weapon in data.weapons.iter().filter(|weapon| {
            weapon.affinity == "Blood" || data.weapon_passive(weapon.weapon_id).buildup.bleed > 0.0
        }) {
            let Some(levels) = data.reinforce.get(usize::from(weapon.reinforce_type)) else {
                continue;
            };
            let top = (levels.len() - 1) as u8;
            for upgrade in [0, top / 2, top] {
                if data
                    .reinforce_level(weapon.reinforce_type, upgrade)
                    .is_none()
                {
                    continue;
                }
                for aow in std::iter::once(None).chain(bleed_ashes.iter().map(|ash| Some(*ash))) {
                    let mut stats = request.current_stats;
                    let bleeds: Vec<ExactRational> = (0..=MAX_STAT_VALUE)
                        .map(|arc| {
                            stats.arc = arc;
                            crate::math::exact::exact_bleed(weapon, upgrade, &stats, &data, aow)
                                .expect("exact bleed")
                        })
                        .collect();
                    for target in spread_thresholds(bleeds.iter().cloned()) {
                        let target_value = integer(target);
                        let expected = bleeds
                            .iter()
                            .position(|bleed| *bleed >= target_value)
                            .map(|arc| arc as u8);
                        if let Some(floor) = expected {
                            assert!(
                                bleeds[usize::from(floor)..]
                                    .iter()
                                    .all(|bleed| *bleed >= target_value),
                                "{} {} +{upgrade}: qualifying ARC values are not upward closed",
                                weapon.affinity,
                                weapon.name
                            );
                        }
                        let actual =
                            bleed_arc_floor(weapon, upgrade, &request, &data, aow, &target_value)
                                .expect("bleed floor");
                        assert_eq!(
                            actual, expected,
                            "{} {} +{upgrade} target {target}",
                            weapon.affinity, weapon.name
                        );
                        checked += 1;
                    }
                }
            }
        }
        assert!(checked > 1_000, "{checked}");
    }
}

#[test]
fn bleed_requirement_matches_exhaustive_allocations_on_a_small_budget() {
    let data = load_data();
    for (weapon, aow) in [("Uchigatana", Some("Seppuku")), ("Reduvia", None)] {
        for objective in [OptimizeObjective::BleedThenAr, OptimizeObjective::MaxAr] {
            let request = small_bleed_request(weapon, aow, objective);
            let keys = exhaustive_keys(&request, &data);
            assert!(!keys.is_empty());
            for target in spread_thresholds(keys.iter().map(|(_, key)| key.bleed.clone())) {
                let mut restricted = request.clone();
                restricted.requirements.min_bleed_buildup = Some(target);
                let rows = optimize(&restricted, &data).expect("bleed requirement search");
                let target_value = integer(target);
                assert!(rows.iter().all(|row| row.exact_key.bleed >= target_value));
                assert_eq!(
                    row_keys(&rows),
                    best_per_loadout(&keys, |key| key.bleed >= target_value),
                    "{weapon} {objective:?} minimum bleed {target}"
                );
            }
        }
    }
}

#[test]
fn bleed_requirement_keeps_ranked_order_and_top_k() {
    let data = load_data();
    let mut request = small_bleed_request("Uchigatana", Some("Seppuku"), OptimizeObjective::MaxAr);
    request.requirements.min_bleed_buildup = Some(40);
    let all = optimize(&request, &data).expect("all rows");
    assert!(all.len() > 3, "{}", all.len());
    request.top_k = 3;
    let top = optimize(&request, &data).expect("top rows");
    assert_eq!(format!("{top:?}"), format!("{:?}", &all[..3]));
    request.result_grouping = ResultGrouping::Weapon;
    request.top_k = 1;
    let grouped = optimize(&request, &data).expect("weapon row");
    assert_eq!(format!("{grouped:?}"), format!("{:?}", &all[..1]));
}

#[test]
fn bleed_requirement_without_a_reachable_loadout_returns_no_rows() {
    let data = load_data();
    let mut request = base_request();
    request.affinity = Some("Keen".to_string());
    request.aow_name = None;
    request.requirements.min_bleed_buildup = Some(MAX_MIN_BLEED_BUILDUP);
    assert!(optimize(&request, &data).expect("search").is_empty());
}

#[test]
fn minimum_ar_drops_exactly_the_loadouts_below_it() {
    let data = load_data();
    let mut request = small_bleed_request("Uchigatana", None, OptimizeObjective::MaxAr);
    request.aow_name = Some("Seppuku".to_string());
    let all = optimize(&request, &data).expect("unrestricted rows");
    for target in spread_thresholds(all.iter().map(|row| row.exact_key.ar_total.clone())) {
        let target_value = integer(target);
        let expected: Vec<_> = all
            .iter()
            .filter(|row| row.exact_key.ar_total >= target_value)
            .collect();
        let mut restricted = request.clone();
        restricted.requirements.min_ar = Some(target);
        let rows = optimize(&restricted, &data).expect("minimum AR rows");
        assert_eq!(
            format!("{rows:?}"),
            format!("{expected:?}"),
            "minimum AR {target}"
        );
        restricted.top_k = 2;
        let top = optimize(&restricted, &data).expect("minimum AR top rows");
        assert_eq!(
            format!("{top:?}"),
            format!("{:?}", &expected[..expected.len().min(2)]),
            "minimum AR {target} top 2"
        );
    }
}

#[test]
fn minimum_ar_and_bleed_combine_exactly() {
    let data = load_data();
    let request = small_bleed_request("Uchigatana", Some("Seppuku"), OptimizeObjective::MaxAr);
    let keys = exhaustive_keys(&request, &data);
    let bleed = spread_thresholds(keys.iter().map(|(_, key)| key.bleed.clone()))[2];
    let bleed_value = integer(bleed);
    let constrained = best_per_loadout(&keys, |key| key.bleed >= bleed_value);
    let ar = spread_thresholds(constrained.iter().map(|(_, key)| key.ar_total.clone()))[2];
    let ar_value = integer(ar);
    let mut restricted = request.clone();
    restricted.requirements.min_bleed_buildup = Some(bleed);
    restricted.requirements.min_ar = Some(ar);
    let rows = optimize(&restricted, &data).expect("combined requirement rows");
    let expected: Vec<_> = constrained
        .into_iter()
        .filter(|(_, key)| key.ar_total >= ar_value)
        .collect();
    assert!(!expected.is_empty());
    assert_eq!(row_keys(&rows), expected);
}

#[test]
fn minimum_ar_is_rejected_where_it_cannot_be_exact() {
    let data = load_data();
    for objective in OptimizeObjective::ALL {
        let mut request = base_request();
        request.objective = objective;
        request.requirements.min_ar = Some(100);
        let result = optimize(&request, &data);
        if objective == OptimizeObjective::MaxAr {
            assert!(result.is_ok(), "{objective:?}");
        } else {
            let error = result.expect_err("minimum AR outside Max AR");
            assert!(
                error.contains("Minimum AR is available with Max AR"),
                "{error:?}"
            );
        }
    }
}

#[test]
fn requirement_bounds_are_validated() {
    let data = load_data();
    let cases = [
        (
            SearchRequirements {
                min_bleed_buildup: Some(0),
                ..Default::default()
            },
            "Minimum bleed buildup",
        ),
        (
            SearchRequirements {
                min_bleed_buildup: Some(MAX_MIN_BLEED_BUILDUP + 1),
                ..Default::default()
            },
            "Minimum bleed buildup",
        ),
        (
            SearchRequirements {
                min_ar: Some(0),
                ..Default::default()
            },
            "Minimum AR",
        ),
        (
            SearchRequirements {
                stance: Some(StanceRequirement {
                    stance_move: StanceMove::Light,
                    two_handed: false,
                    min_thousandths: 0,
                }),
                ..Default::default()
            },
            "Minimum stance damage",
        ),
        (
            SearchRequirements {
                stance: Some(StanceRequirement {
                    stance_move: StanceMove::Light,
                    two_handed: false,
                    min_thousandths: MAX_MIN_STANCE_THOUSANDTHS + 1,
                }),
                ..Default::default()
            },
            "Minimum stance damage",
        ),
    ];
    for (requirements, message) in cases {
        let mut request = base_request();
        request.requirements = requirements;
        let error = optimize(&request, &data).expect_err("invalid requirement");
        assert!(error.contains(message), "{error:?}");
    }
}

#[test]
fn reusable_evaluators_refuse_requirements() {
    let data = load_data();
    let mut request = base_request();
    request.exact_upgrade = true;
    request.requirements.min_bleed_buildup = Some(10);
    let error = prepare_loadout_evaluator_with_cancel(&request, &data, || true)
        .err()
        .expect("requirements on a reusable evaluator");
    assert!(
        error.contains("does not apply search requirements"),
        "{error:?}"
    );
}

#[test]
fn stance_requirement_keeps_exactly_the_weapons_that_list_enough_stance() {
    let data = load_data();
    let mut request = base_request();
    request.weapon_name = None;
    request.affinity = Some("Standard".to_string());
    request.aow_name = None;
    request.weapon_type_key = Some("SwordNormal".to_string());
    request.exact_upgrade = true;
    request.result_grouping = ResultGrouping::Loadout;
    request.top_k = 1_000;
    let all = optimize(&request, &data).expect("unrestricted rows");
    assert!(all.len() > 3);
    for row in &all {
        let weapon = data
            .weapons
            .iter()
            .find(|weapon| weapon.weapon_id == row.weapon_id)
            .expect("row weapon");
        assert_eq!(row.one_handed_stance, weapon.one_handed_stance);
        assert_eq!(row.two_handed_stance, weapon.two_handed_stance);
    }
    let mut values: Vec<u32> = all
        .iter()
        .filter_map(|row| row.two_handed_stance[StanceMove::ChargedHeavy.index()])
        .collect();
    values.sort_unstable();
    values.dedup();
    assert!(values.len() > 1, "{values:?}");
    let requirement = StanceRequirement {
        stance_move: StanceMove::ChargedHeavy,
        two_handed: true,
        min_thousandths: values[1],
    };
    request.requirements.stance = Some(requirement);
    let rows = optimize(&request, &data).expect("stance rows");
    let expected: Vec<_> = all
        .iter()
        .filter(|row| {
            row.two_handed_stance[StanceMove::ChargedHeavy.index()]
                .is_some_and(|value| value >= requirement.min_thousandths)
        })
        .collect();
    assert!(!expected.is_empty() && expected.len() < all.len());
    assert_eq!(format!("{rows:?}"), format!("{expected:?}"));
}

#[test]
fn stance_requirement_fails_a_weapon_without_a_value_for_the_move() {
    let data = load_data();
    let (weapon, stance_move) = data
        .weapons
        .iter()
        .filter(|weapon| weapon.affinity == "Standard" && !weapon.can_change_aow)
        .find_map(|weapon| {
            StanceMove::ALL
                .into_iter()
                .find(|stance_move| weapon.stance_thousandths(*stance_move, false).is_none())
                .map(|stance_move| (weapon, stance_move))
        })
        .expect("a weapon without a listed stance value");
    let mut request = base_request();
    request.weapon_name = Some(weapon.name.clone());
    request.affinity = Some(weapon.affinity.clone());
    request.aow_name = None;
    request.exact_upgrade = true;
    request.standard_max_upgrade = 0;
    request.somber_max_upgrade = 0;
    request.character_level = 150;
    request.requirements.stance = Some(StanceRequirement {
        stance_move,
        two_handed: false,
        min_thousandths: 1,
    });
    assert!(optimize(&request, &data).expect("search").is_empty());
}

#[test]
fn requests_without_requirements_prepare_one_unfloored_entry_per_weapon() {
    let data = load_data();
    let mut request = base_request();
    request.weapon_name = None;
    request.affinity = None;
    request.aow_name = None;
    request.weapon_type_key = Some("katana".to_string());
    let constraints = build_combat_constraints(&request, &data).expect("constraints");
    let weapons = prepare_weapons(&request, &data, constraints).expect("prepared weapons");
    assert!(weapons.iter().all(|prepared| prepared.arc_floor == 0));
    for pair in weapons.windows(2) {
        assert!(!std::ptr::eq(pair[0].weapon, pair[1].weapon));
    }
    let plan = prepare_search(&request, &data).expect("plan");
    assert_eq!(plan.estimate().weapon_candidates, weapons.len());
}
