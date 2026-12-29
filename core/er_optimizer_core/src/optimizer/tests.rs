use std::cell::Cell;
use std::path::Path;
use std::time::Duration;

use crate::data::load_game_data;
use crate::math::CUSTOM_STATS_CLASS_NAME;
use crate::model::{AowEffect, AowEffectRole};

use super::*;

mod requirements;
mod skill_data;

/// Message checks on a search failure; a cancellation where a failure was expected fails
/// the test.
trait FailureMessage {
    fn contains(&self, text: &str) -> bool;
}

impl FailureMessage for SearchError {
    fn contains(&self, text: &str) -> bool {
        match self {
            SearchError::Failed(message) => message.contains(text),
            SearchError::Cancelled => panic!("expected a failure, not a cancellation"),
        }
    }
}

fn load_data() -> GameData {
    let data_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("data")
        .join("phase1");
    load_game_data(data_path).expect("failed to load phase1 data")
}

fn load_convergence_data() -> GameData {
    let data_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("data")
        .join("profiles")
        .join("convergence");
    load_game_data(data_path).expect("failed to load Convergence data")
}

#[test]
fn objective_and_grouping_parsers_accept_only_canonical_ids() {
    for objective in OptimizeObjective::ALL {
        assert_eq!(OptimizeObjective::parse(objective.as_str()), Ok(objective));
    }
    for raw in ["max_phys_ar", "aow_full", " max_ar", "MAX_AR", "not_real"] {
        assert!(OptimizeObjective::parse(raw).is_err(), "{raw}");
    }
    assert_eq!(
        ResultGrouping::parse("loadout"),
        Ok(ResultGrouping::Loadout)
    );
    for raw in ["auto", "setup", "weapon_only", "Weapon"] {
        assert!(ResultGrouping::parse(raw).is_err(), "{raw}");
    }
}

#[test]
fn profile_capabilities_reject_unverified_aow_objectives() {
    let mut data = load_convergence_data();
    data.capabilities.aow_damage = false;
    data.capabilities.aow_routes = false;
    let mut request = base_request();
    request.standard_max_upgrade = 15;
    request.somber_max_upgrade = 15;
    request.objective = OptimizeObjective::AowFirstHit;
    let error = prepare_search(&request, &data).expect_err("AoW damage must be disabled");
    assert!(error.contains("The Convergence"));
    assert!(error.contains("verified Ash of War damage"));

    request.objective = OptimizeObjective::AowFullSequence;
    let error = prepare_search(&request, &data).expect_err("AoW routes must be disabled");
    assert!(error.contains("verified Ash of War route"));
}

#[test]
fn optimizer_rejects_levels_above_the_game_domain() {
    let data = load_data();
    let mut request = base_request();
    request.character_level = 714;

    assert!(
        optimize(&request, &data)
            .unwrap_err()
            .contains("713 or lower")
    );
    // Vanilla offers no Custom stats entry: the Rune Level bound applies first, and a
    // valid level still rejects the class without echoing its name.
    assert!(!data.offers_custom_stats());
    assert!(data.class_by_name(CUSTOM_STATS_CLASS_NAME).is_none());
    request.class_name = CUSTOM_STATS_CLASS_NAME.to_string();
    assert!(
        optimize(&request, &data)
            .unwrap_err()
            .contains("713 or lower")
    );
    request.character_level = 9;
    let error = optimize(&request, &data).unwrap_err();
    assert!(error.contains("not available for this profile"));
    assert!(!error.contains(CUSTOM_STATS_CLASS_NAME));
}

#[test]
fn core_errors_do_not_echo_request_text() {
    let data = load_data();
    let secret = "zz-hostile-text";
    let mut request = base_request();
    request.class_name = secret.to_string();
    assert!(!optimize(&request, &data).unwrap_err().contains(secret));

    let mut request = base_request();
    request.aow_name = Some(secret.to_string());
    let error = optimize(&request, &data).unwrap_err();
    assert!(error.contains("Ash of War is not available"));
    assert!(!error.contains(secret));

    let mut request = base_request();
    request.filters = vec![StableFilter {
        dimension: FilterDimension::WeaponFamily,
        id: secret.to_string(),
        mode: FilterMode::Include,
    }];
    assert!(!optimize(&request, &data).unwrap_err().contains(secret));

    for error in [
        OptimizeObjective::parse(secret).unwrap_err(),
        ResultGrouping::parse(secret).unwrap_err(),
        FilterDimension::parse(secret).unwrap_err(),
        FilterMode::parse(secret).unwrap_err(),
    ] {
        assert!(!error.contains(secret));
    }
}

#[test]
fn convergence_profile_rules_reject_vanilla_upgrades_and_accept_scadutree() {
    let data = load_convergence_data();
    let mut request = base_request();
    let error = prepare_search(&request, &data).expect_err("+25 must be rejected");
    assert!(error.contains("only through +15"));

    request.standard_max_upgrade = 15;
    request.somber_max_upgrade = 15;
    request.dlc_scaling = true;
    request.scadutree_level = 20;
    request.class_name = CUSTOM_STATS_CLASS_NAME.to_string();
    let stats = request.current_stats;
    request.character_level = [
        stats.vig, stats.mnd, stats.end, stats.str, stats.dex, stats.int, stats.fai, stats.arc,
    ]
    .into_iter()
    .map(u16::from)
    .sum();
    prepare_search(&request, &data).expect("the mod keeps the Scadutree Blessing");
}

#[test]
fn convergence_ammunition_weapons_are_not_ranked_without_an_ammo_model() {
    let data = load_convergence_data();
    let ranged = data
        .weapons
        .iter()
        .find(|weapon| weapon.weapon_type_name == "Greatbow")
        .expect("Convergence greatbow");
    let melee = data
        .weapons
        .iter()
        .find(|weapon| weapon.weapon_type_name == "Twinblade")
        .expect("Convergence twinblade");
    assert!(!data.weapon_ar_supported(ranged));
    assert!(data.weapon_ar_supported(melee));

    let mut request = base_request();
    request.weapon_name = Some(ranged.name.clone());
    request.affinity = Some(ranged.affinity.clone());
    request.standard_max_upgrade = 15;
    request.somber_max_upgrade = 15;
    request.exact_upgrade = true;
    use_profile_class(&mut request, &data);
    let plan = prepare_search(&request, &data).expect("supported Convergence request shape");
    assert_eq!(plan.estimate().weapon_candidates, 0);
}

#[test]
fn convergence_galvanic_optimizer_uses_str_dex_int_without_arcane_fill() {
    let data = load_convergence_data();
    let mut request = base_request();
    request.character_level = 107;
    request.weapon_name = Some("Galvanic Culling Blade [Twinblade]".to_string());
    request.affinity = Some("Standard".to_string());
    request.standard_max_upgrade = 13;
    request.somber_max_upgrade = 13;
    request.exact_upgrade = true;
    request.top_k = 3;
    use_profile_class(&mut request, &data);

    let rows = optimize(&request, &data).expect("Convergence Galvanic search");
    let best = rows.first().expect("Galvanic result");
    assert_eq!(best.stats.arc, 8, "Arcane does not scale this weapon");
    assert!(best.stats.str > 12 || best.stats.dex > 15 || best.stats.int > 35);
    assert!(
        best.ar.lightning > 280.0,
        "attribute scaling must add lightning AR"
    );
    assert_eq!(best.weapon_type_name, "Twinblade");
    assert!((best.effective_scaling[STAT_INT] - 2.277).abs() < 0.001);
    assert_eq!(best.requirements, [15, 12, 35, 0, 0]);
}

#[test]
fn sleep_and_madness_survive_result_materialization() {
    let data = load_data();
    let cases = [("Sword of St. Trina", true), ("Vyke's War Spear", false)];

    for (weapon_name, expects_sleep) in cases {
        let mut request = base_request();
        request.character_level = 150;
        request.weapon_name = Some(weapon_name.to_string());
        request.affinity = Some("Standard".to_string());
        request.exact_upgrade = true;
        request.top_k = 1;

        let rows = optimize(&request, &data).expect("status weapon search");
        let result = rows.first().expect("status weapon result");
        if expects_sleep {
            assert!(
                result.sleep_buildup > 0.0,
                "{weapon_name} sleep was discarded"
            );
            assert_eq!(result.madness_buildup, 0.0);
        } else {
            assert!(
                result.madness_buildup > 0.0,
                "{weapon_name} madness was discarded"
            );
            assert_eq!(result.sleep_buildup, 0.0);
        }
    }
}

#[test]
fn fixed_native_skill_falls_back_to_generic_rows_by_skill_id() {
    let data = load_data();
    let weapon = data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Carian Knight's Sword" && weapon.affinity == "Standard")
        .expect("Carian Knight's Sword");
    assert!(data.native_skill_attack_rows(weapon.weapon_id).is_empty());

    let choice = native_skill_choice_for_weapon(weapon, &data).expect("native skill choice");
    let rows = data.search_index().row_set_rows(choice.row_set_id, &data);
    assert_eq!(choice.skill_name, Some("Carian Grandeur"));
    assert!(!rows.is_empty());
    assert!(
        rows.iter()
            .all(|row| Some(row.aow_id) == weapon.native_skill_id)
    );
}

#[test]
fn unnamed_native_skill_preserves_id_without_inventing_a_name() {
    let data = load_convergence_data();
    let weapon = data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Velvet Sword of St. Trina")
        .unwrap();
    let choice = native_skill_choice_for_weapon(weapon, &data).unwrap();
    let rows = data.search_index().row_set_rows(choice.row_set_id, &data);
    assert_eq!(choice.skill_id, weapon.native_skill_id);
    assert!(choice.skill_name.is_none());
    assert!(
        rows.iter()
            .all(|row| Some(row.aow_id) == weapon.native_skill_id && row.aow_name.is_empty())
    );

    let mut request = base_request();
    request.weapon_name = Some(weapon.name.clone());
    request.character_level = 80;
    request.exact_upgrade = true;
    request.affinity = Some(weapon.affinity.clone());
    request.aow_name = None;
    request.standard_max_upgrade = 15;
    request.somber_max_upgrade = 15;
    request.filters = vec![StableFilter {
        dimension: FilterDimension::Aow,
        id: format!("aow:{}", weapon.native_skill_id.unwrap()),
        mode: FilterMode::Include,
    }];
    use_profile_class(&mut request, &data);
    let rows = optimize(&request, &data).unwrap();
    assert!(!rows.is_empty());
    assert!(
        rows.iter()
            .all(|row| row.aow_id == weapon.native_skill_id && row.aow_name.is_none())
    );
}

#[test]
fn native_skill_uses_the_profile_ash_name_when_localized_name_is_missing() {
    let data = load_convergence_data();
    let weapon = data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Dueling Shield" && weapon.affinity == "Standard")
        .unwrap();
    assert!(weapon.native_skill_name.is_none());
    let choice = native_skill_choice_for_weapon(weapon, &data).unwrap();
    assert_eq!(choice.skill_name, Some("Shield Strike"));
    let mut request = base_request();
    request.character_level = 80;
    request.weapon_name = Some(weapon.name.clone());
    request.affinity = Some(weapon.affinity.clone());
    request.aow_name = Some("Shield Strike".into());
    request.standard_max_upgrade = 15;
    request.somber_max_upgrade = 15;
    request.exact_upgrade = true;
    use_profile_class(&mut request, &data);
    let rows = optimize(&request, &data).unwrap();
    assert!(!rows.is_empty());
    assert!(rows.iter().all(|row| row.aow_id == Some(8000)
        && row.aow_name.as_deref() == Some("Shield Strike")));
}

#[test]
fn scaling_overrides_control_active_stats_for_ar_and_skills() {
    let mut data = load_data();
    let mut weapon = data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Smithscript Axe" && weapon.affinity == "Flame Art")
        .unwrap()
        .clone();
    let physical = DamageType::Physical.as_index();
    weapon.base = [100.0, 0.0, 0.0, 0.0, 0.0];
    weapon.scaling[STAT_INT] = 0.0;
    let mut attack = data
        .aow_attack_rows
        .values()
        .flatten()
        .find(|row| row.aow_name == "Spinning Slash" && row.motion_values[physical] > 0.0)
        .unwrap()
        .clone();
    attack.overwrite_attack_element_correct_id = None;
    attack.attack_base = [0.0; crate::model::DAMAGE_TYPE_COUNT];
    attack.motion_values = [100.0, 0.0, 0.0, 0.0, 0.0];
    assert!(weapon_stat_can_increase_ar(&weapon, &data, STAT_INT));
    assert!(attack_row_stat_can_increase_damage(
        &weapon, &attack, &data, STAT_INT
    ));

    weapon.scaling[STAT_INT] = 1.0;
    data.attack_element_correct_ext
        .get_mut(&weapon.attack_element_correct_id)
        .unwrap()
        .overwrite[STAT_INT][physical] = Some(0.0);
    assert!(!weapon_stat_can_increase_ar(&weapon, &data, STAT_INT));
    assert!(!attack_row_stat_can_increase_damage(
        &weapon, &attack, &data, STAT_INT
    ));
}

#[test]
fn mist_status_overlap_is_explicitly_unmodeled() {
    let data = load_data();
    for skill in ["Chilling Mist", "Poisonous Mist"] {
        let mut request = base_request();
        request.weapon_name = Some("Uchigatana".into());
        request.affinity = Some("Standard".into());
        request.aow_name = Some(skill.into());
        request.exact_upgrade = true;
        request.top_k = 1;
        let rows = optimize(&request, &data).unwrap();
        assert_eq!((rows[0].frost_buildup, rows[0].poison_buildup), (0.0, 0.0));
        assert!(
            rows[0]
                .aow_route
                .as_ref()
                .unwrap()
                .actions
                .iter()
                .flat_map(|action| &action.hits)
                .all(|hit| hit
                    .warnings
                    .iter()
                    .any(|warning| warning.contains("buff status increment is not modeled")))
        );
        for objective in [
            OptimizeObjective::AowFirstHit,
            OptimizeObjective::AowFullSequence,
        ] {
            request.objective = objective;
            assert!(optimize(&request, &data).unwrap().is_empty());
        }
    }
}

#[test]
fn transferable_skills_exclude_unique_weapon_hits() {
    let data = load_data();
    for (name, affinity, skill, combat, hit_count, expected) in [
        (
            "Battle Axe",
            "Magic",
            "Spinning Weapon",
            [15, 60, 80, 20, 30],
            7,
            3071.5261,
        ),
        (
            "Bastard Sword",
            "Cold",
            "Spinning Slash",
            [45, 70, 20, 30, 50],
            3,
            1914.1928,
        ),
    ] {
        let mut request = base_request();
        request.class_name = "Wretch".into();
        request.current_stats = Stats {
            vig: 10,
            mnd: 10,
            end: 10,
            str: combat[0],
            dex: combat[1],
            int: combat[2],
            fai: combat[3],
            arc: combat[4],
        };
        request.character_level = request.current_stats.sum_all_8() - 79;
        request.locked_combat_stats = combat.map(Some);
        request.weapon_name = Some(name.into());
        request.affinity = Some(affinity.into());
        request.aow_name = Some(skill.into());
        request.exact_upgrade = true;
        request.top_k = 1;
        for two_handing in [false, true] {
            request.two_handing = two_handing;
            let rows = optimize(&request, &data).unwrap();
            let route = rows[0].aow_route.as_ref().unwrap();
            assert_eq!(
                route
                    .actions
                    .iter()
                    .map(|action| action.hits.len())
                    .sum::<usize>(),
                hit_count
            );
            assert!(
                (route.total_damage.total() - expected).abs() < 0.01,
                "{name}"
            );
        }
    }
}

#[test]
fn fixed_native_skill_keeps_its_persistent_buff_effects() {
    let data = load_data();
    let weapon = data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Inseparable Sword" && weapon.affinity == "Standard")
        .expect("Inseparable Sword");

    let choice = native_skill_choice_for_weapon(weapon, &data).expect("native Sacred Blade choice");

    assert_eq!(choice.skill_name, Some("Sacred Blade"));
    assert!(
        choice
            .aow
            .is_some_and(|aow| aow.buff_attack_power[DamageType::Holy.as_index()] > 0.0)
    );
}

#[test]
fn bow_family_uses_legal_two_handed_strength_evaluation() {
    let data = load_data();
    let mut request = broad_request();
    request.weapon_name = Some("Serpent Bow".to_string());
    request.affinity = Some("Standard".to_string());
    request.exact_upgrade = true;
    request.two_handing = false;

    let implicit = optimize(&request, &data).expect("forced two-handed bow search");
    request.two_handing = true;
    let explicit = optimize(&request, &data).expect("explicit two-handed bow search");

    assert_eq!(
        implicit[0].stats.combat_array(),
        explicit[0].stats.combat_array()
    );
    assert_eq!(implicit[0].ar.total(), explicit[0].ar.total());
}

#[test]
fn serpent_bow_preserves_its_poison_curve() {
    let data = load_data();
    let weapon = data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Serpent Bow" && weapon.affinity == "Standard")
        .expect("Serpent Bow");

    assert_eq!(weapon.status_curve_ids.poison, 5);
    assert_eq!(weapon.status_curve_ids.blood, 6);
}

#[test]
fn exact_route_order_uses_exact_primary_and_secondary_metrics() {
    let route = |id: &str, first_hit_damage, total| AowRouteResult {
        route_id: id.to_string(),
        route_label: id.to_string(),
        route_priority: 0,
        buff_activation_action_id: None,
        actions: Vec::new(),
        first_hit_damage,
        total_damage: DamageBreakdown {
            physical: total,
            ..DamageBreakdown::default()
        },
        total_poise_damage: 0.0,
        total_status_buildup: StatusBuildup::default(),
        total_stamina_cost: 0.0,
    };
    let select_exact = |routes: Vec<AowRouteResult>, objective| {
        routes
            .into_iter()
            .max_by(|left, right| {
                let (left_primary, left_secondary) = match objective {
                    OptimizeObjective::AowFirstHit => {
                        (left.first_hit_damage, left.total_damage.total())
                    }
                    OptimizeObjective::AowFullSequence => {
                        (left.total_damage.total(), left.first_hit_damage)
                    }
                    _ => unreachable!("fixture only covers AoW objectives"),
                };
                let (right_primary, right_secondary) = match objective {
                    OptimizeObjective::AowFirstHit => {
                        (right.first_hit_damage, right.total_damage.total())
                    }
                    OptimizeObjective::AowFullSequence => {
                        (right.total_damage.total(), right.first_hit_damage)
                    }
                    _ => unreachable!("fixture only covers AoW objectives"),
                };
                model_coefficient(left_primary)
                    .expect("finite route metric")
                    .cmp(&model_coefficient(right_primary).expect("finite route metric"))
                    .then_with(|| {
                        model_coefficient(left_secondary)
                            .expect("finite route metric")
                            .cmp(&model_coefficient(right_secondary).expect("finite route metric"))
                    })
            })
            .expect("fixture route")
    };
    let routes = vec![route("burst", 100.0, 150.0), route("chain", 80.0, 300.0)];

    let first = select_exact(routes.clone(), OptimizeObjective::AowFirstHit);
    let full = select_exact(routes, OptimizeObjective::AowFullSequence);

    assert_eq!(first.route_id, "burst");
    assert_eq!(first.total_damage.total(), 150.0);
    assert_eq!(full.route_id, "chain");
    assert_eq!(full.first_hit_damage, 80.0);

    let first_tie = vec![route("short", 100.0, 150.0), route("long", 100.0, 300.0)];
    assert_eq!(
        select_exact(first_tie, OptimizeObjective::AowFirstHit).route_id,
        "long"
    );
    let full_tie = vec![route("slow", 80.0, 300.0), route("fast", 100.0, 300.0)];
    assert_eq!(
        select_exact(full_tie, OptimizeObjective::AowFullSequence).route_id,
        "fast"
    );

    // The fixture above captures the exact tie order. Exercise the production
    // route choice too, using the same exact allocation comparator as the DP.
    let data = load_data();
    for (objective, weapon, affinity, aow_name) in [
        (
            OptimizeObjective::AowFirstHit,
            "Uchigatana",
            "Keen",
            "Unsheathe",
        ),
        (
            OptimizeObjective::AowFullSequence,
            "Claymore",
            "Standard",
            "Wild Strikes",
        ),
    ] {
        let mut request = broad_request();
        request.weapon_name = Some(weapon.to_string());
        request.affinity = Some(affinity.to_string());
        request.aow_name = Some(aow_name.to_string());
        request.objective = objective;
        let plan = prepare_search(&request, &data).expect("exact route choice plan");
        let group = plan.groups.first().expect("exact route choice group");
        let prepared = &plan.weapons[group.prepared_idx];
        let aow_idx = plan.group_aow_indices(group)[0] as usize;
        let choice = &prepared.aow_choices[aow_idx];
        let rows = data.search_index().row_set_rows(choice.row_set_id, &data);
        let routes = prepare_scalar_aow_routes(&rows, &data)
            .expect("compile exact routes")
            .expect("routes supported");
        let stats = stats_with_combat(request.current_stats, group.search.mins);
        let expected = routes
            .iter()
            .map(|route| {
                evaluate_objective_allocation(
                    stats.combat_array(),
                    &request,
                    prepared,
                    choice,
                    prepared.upgrades[0],
                    Some(route.into()),
                    &data,
                )
                .expect("exact route allocation")
            })
            .reduce(|left, right| {
                if better_objective_allocation(&right, &left) {
                    right
                } else {
                    left
                }
            })
            .expect("expected exact route allocation");
        let actual = exact_candidate(
            &request,
            &data,
            &plan.weapons,
            group.prepared_idx,
            aow_idx,
            prepared.upgrades[0],
            stats,
        )
        .expect("exact candidate route choice");
        assert_eq!(actual.route_id.as_deref(), expected.route_id.as_deref());
        assert_eq!(actual.key, expected.key);
    }
}

fn test_result(
    weapon_id: u32,
    upgrade: u8,
    physical_ar: f32,
    bleed_buildup: f32,
) -> OptimizeResult {
    let exact_key = ObjectiveKey {
        score: model_coefficient(bleed_buildup).expect("finite test score"),
        ar_total: model_coefficient(physical_ar).expect("finite test AR"),
        bleed: model_coefficient(bleed_buildup).expect("finite test bleed"),
        ..ObjectiveKey::default()
    };
    OptimizeResult {
        exact_key,
        weapon_id,
        weapon_name: format!("Test Weapon {weapon_id}"),
        weapon_type_name: "Test Weapon Type".to_string(),
        affinity: "Standard".to_string(),
        is_somber: false,
        upgrade,
        stats: Stats {
            vig: 10,
            mnd: 10,
            end: 10,
            str: 10,
            dex: 10,
            int: 10,
            fai: 10,
            arc: 10,
        },
        requirements: [0; COMBAT_STAT_COUNT],
        effective_scaling: [0.0; COMBAT_STAT_COUNT],
        ar: DamageBreakdown {
            physical: physical_ar,
            magic: 0.0,
            fire: 0.0,
            lightning: 0.0,
            holy: 0.0,
        },
        aow_id: None,
        aow_name: None,
        bleed_buildup,
        bleed_buildup_add: 0.0,
        frost_buildup: 0.0,
        poison_buildup: 0.0,
        scarlet_rot_buildup: 0.0,
        sleep_buildup: 0.0,
        madness_buildup: 0.0,
        death_buildup: 0.0,
        aow_first_hit_damage: 0.0,
        aow_full_sequence_damage: 0.0,
        aow_route: None,
        score: bleed_buildup,
        one_handed_stance: [None; crate::model::STANCE_MOVE_COUNT],
        two_handed_stance: [None; crate::model::STANCE_MOVE_COUNT],
    }
}

fn scored_candidate(
    prepared_idx: usize,
    aow_idx: usize,
    upgrade: u8,
    stats: Stats,
    score: f32,
) -> ScoredCandidate {
    ScoredCandidate {
        prepared_idx,
        aow_idx,
        upgrade,
        stats,
        key: ObjectiveKey {
            score: model_coefficient(score).expect("finite test score"),
            ..ObjectiveKey::default()
        },
        route_id: None,
        metric: CandidateMetric {
            score,
            ar: DamageBreakdown::default(),
            aow_first_hit_damage: 0.0,
            aow_full_sequence_damage: 0.0,
        },
    }
}

fn materialize_with_ranked_insertion(
    request: &OptimizeRequest,
    data: &GameData,
    weapons: &[PreparedWeapon<'_>],
    candidates: &[ScoredCandidate],
    group_mode: ResultGroupMode,
) -> Vec<OptimizeResult> {
    // Independent of the production top-K: keep each group's best materialized row, then
    // order every group's best by the final result order.
    let mut rows: Vec<OptimizeResult> = Vec::new();
    for candidate in candidates {
        let row = materialize_scored_candidate(
            candidate.clone(),
            request,
            data,
            weapons,
            request.damage_multiplier(),
            &mut || true,
        )
        .expect("reference candidate materialization");
        let same_group = |other: &OptimizeResult| match group_mode {
            ResultGroupMode::WeaponOnly => row.weapon_name.eq_ignore_ascii_case(&other.weapon_name),
            ResultGroupMode::Loadout => {
                row.weapon_id == other.weapon_id
                    && row.upgrade == other.upgrade
                    && row.aow_id == other.aow_id
            }
        };
        match rows.iter().position(same_group) {
            Some(index) if better_result(&row, &rows[index]) => rows[index] = row,
            Some(_) => {}
            None => rows.push(row),
        }
    }
    rows.sort_by(|left, right| {
        if better_result(left, right) {
            std::cmp::Ordering::Less
        } else if better_result(right, left) {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Equal
        }
    });
    rows.truncate(request.top_k);
    rows
}

/// Vanilla template classes are not mod classes; keep the same budget as Custom stats.
fn use_profile_class(request: &mut OptimizeRequest, data: &GameData) {
    if data.class_by_name(&request.class_name).is_none() {
        let class =
            crate::math::class_by_name(&request.class_name).expect("Vanilla template class");
        request.character_level += class.base_total - class.base_level;
        request.class_name = CUSTOM_STATS_CLASS_NAME.to_string();
    }
}

fn base_request() -> OptimizeRequest {
    OptimizeRequest {
        class_name: "Samurai".to_string(),
        character_level: 9,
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
        standard_max_upgrade: 25,
        somber_max_upgrade: 10,
        exact_upgrade: false,
        two_handing: false,
        dlc_scaling: false,
        scadutree_level: 0,
        weapon_name: Some("Uchigatana".to_string()),
        affinity: Some("Keen".to_string()),
        aow_name: None,
        weapon_type_key: None,
        somber_filter: SomberFilter::All,
        filters: Vec::new(),
        result_grouping: ResultGrouping::Automatic,
        objective: OptimizeObjective::MaxAr,
        top_k: 3,
        requirements: SearchRequirements::default(),
    }
}

#[test]
fn bloodfiend_bleed_boundaries_match_reference_in_both_handling_modes() {
    let data = load_data();
    // Independent calculator values for the 32 failures in the regulation sweep.
    let cases = [
        ("Heavy", 14, 99, 69.0),
        ("Keen", 23, 99, 72.0),
        ("Quality", 7, 99, 66.0),
        ("Fire", 1, 99, 63.0),
        ("Flame Art", 7, 45, 62.0),
        ("Lightning", 14, 99, 69.0),
        ("Sacred", 23, 99, 72.0),
        ("Magic", 7, 99, 66.0),
    ];
    for (affinity, other_upgrade, other_arc, other_bleed) in cases {
        for (upgrade, arc, expected) in [(25, 50, 68.0), (other_upgrade, other_arc, other_bleed)] {
            for two_handing in [false, true] {
                let mut request = base_request();
                request.class_name = "Wretch".into();
                request.current_stats = Stats {
                    vig: 10,
                    mnd: 10,
                    end: 10,
                    str: 99,
                    dex: 99,
                    int: 99,
                    fai: 99,
                    arc,
                };
                request.character_level = request.current_stats.sum_all_8() - 79;
                request.locked_combat_stats = request.current_stats.combat_array().map(Some);
                request.weapon_name = Some("Bloodfiend's Fork".into());
                request.affinity = Some(affinity.into());
                request.aow_name = Some("Impaling Thrust".into());
                request.standard_max_upgrade = upgrade;
                request.exact_upgrade = true;
                request.two_handing = two_handing;
                request.objective = OptimizeObjective::BleedThenAr;
                request.top_k = 1;
                let rows = optimize(&request, &data).unwrap();
                assert_eq!(rows.len(), 1, "{affinity}+{upgrade} ARC{arc}");
                assert_eq!(
                    rows[0].bleed_buildup, expected,
                    "{affinity}+{upgrade} ARC{arc} two_handing={two_handing}"
                );
            }
        }
    }
}

#[test]
fn bloodfiend_bleed_boundary_changes_the_preferred_allocation() {
    let data = load_data();
    let mut request = base_request();
    request.class_name = "Wretch".into();
    request.character_level = 45;
    request.current_stats = Stats {
        vig: 10,
        mnd: 10,
        end: 10,
        str: 14,
        dex: 10,
        int: 10,
        fai: 10,
        arc: 49,
    };
    request.locked_combat_stats = [None, Some(10), Some(10), Some(10), None];
    request.weapon_name = Some("Bloodfiend's Fork".into());
    request.affinity = Some("Heavy".into());
    request.aow_name = Some("Impaling Thrust".into());
    request.exact_upgrade = true;
    request.objective = OptimizeObjective::BleedThenAr;
    request.top_k = 1;
    let rows = optimize(&request, &data).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].stats.combat_array(), [14, 10, 10, 10, 50]);
    assert_eq!(rows[0].bleed_buildup, 68.0);
}

fn broad_request() -> OptimizeRequest {
    OptimizeRequest {
        class_name: "Samurai".to_string(),
        character_level: 150,
        current_stats: Stats {
            vig: 40,
            mnd: 20,
            end: 20,
            str: 20,
            dex: 20,
            int: 20,
            fai: 20,
            arc: 20,
        },
        min_combat_stats: [0, 0, 0, 0, 0],
        locked_combat_stats: [None, None, None, None, None],
        standard_max_upgrade: 25,
        somber_max_upgrade: 10,
        exact_upgrade: true,
        two_handing: false,
        dlc_scaling: false,
        scadutree_level: 0,
        weapon_name: None,
        affinity: None,
        aow_name: None,
        weapon_type_key: None,
        somber_filter: SomberFilter::All,
        filters: Vec::new(),
        result_grouping: ResultGrouping::Automatic,
        objective: OptimizeObjective::MaxAr,
        top_k: 3,
        requirements: SearchRequirements::default(),
    }
}

fn active_mask_for(
    game_data: &GameData,
    weapon_name: &str,
    affinity: &str,
    objective: OptimizeObjective,
    aow_name: Option<&str>,
) -> [bool; COMBAT_STAT_COUNT] {
    let mut request = broad_request();
    request.weapon_name = Some(weapon_name.to_string());
    request.affinity = Some(affinity.to_string());
    request.aow_name = aow_name.map(str::to_string);
    request.objective = objective;
    let constraints = build_combat_constraints(&request, game_data).expect("constraints failed");
    let prepared_weapons =
        prepare_weapons(&request, game_data, constraints).expect("prepare failed");
    let prepared = prepared_weapons.first().expect("expected prepared weapon");
    active_stats_for_choice(
        prepared,
        prepared.aow_choices.first().expect("expected AoW choice"),
        game_data,
    )
}

#[test]
fn optimize_returns_sorted_top_results_for_locked_weapon() {
    let game_data = load_data();
    let request = base_request();
    let results = optimize(&request, &game_data).expect("optimizer failed");

    assert!(!results.is_empty());
    assert!(
        results
            .windows(2)
            .all(|pair| pair[0].exact_key >= pair[1].exact_key)
    );
    assert!(
        results
            .iter()
            .all(|result| result.weapon_name == "Uchigatana")
    );
    assert!(results.iter().all(|result| result.affinity == "Keen"));
    assert!(results.iter().all(|result| result.upgrade <= 25));
}

#[test]
fn shared_primary_frontiers_match_independent_dp_including_all_ties() {
    for data in [load_data(), load_convergence_data()] {
        for weapon in ["Uchigatana", "Dueling Shield"] {
            for free in [0, 3, 40] {
                let mut request = base_request();
                request.weapon_name = Some(weapon.to_string());
                request.affinity = Some("Standard".to_string());
                request.current_stats = stats_with_combat(request.current_stats, [50; 5]);
                request.character_level = 9 + request.current_stats.sum_all_8() - 88 + free;
                request.standard_max_upgrade = data.rules.standard_max_upgrade;
                request.somber_max_upgrade = data.rules.somber_max_upgrade;
                request.exact_upgrade = true;
                use_profile_class(&mut request, &data);
                for objective in [
                    OptimizeObjective::MaxAr,
                    OptimizeObjective::MaxPhysicalAr,
                    OptimizeObjective::BleedThenAr,
                ] {
                    request.objective = objective;
                    let plan = prepare_search(&request, &data).unwrap();
                    let mut progress = SerialSearchProgress::new(0, 0, |_| {}, || true);
                    for group in &plan.groups {
                        let prepared = &plan.weapons[group.prepared_idx];
                        for upgrade in [0, request.standard_max_upgrade] {
                            let mut shared = HashMap::new();
                            for &index in plan.group_aow_indices(group) {
                                let choice = &prepared.aow_choices[index as usize];
                                let rows =
                                    data.search_index().row_set_rows(choice.row_set_id, &data);
                                let Some(routes) = prepare_scalar_aow_routes(&rows, &data).unwrap()
                                else {
                                    continue;
                                };
                                let key = primary_effect_key(choice);
                                let primary = shared.entry(key).or_insert_with(|| {
                                    prepare_primary_allocations(
                                        &group.search,
                                        &group.search,
                                        &request,
                                        prepared,
                                        choice,
                                        upgrade,
                                        &data,
                                        &mut progress,
                                        0,
                                        key,
                                        None,
                                    )
                                    .unwrap()
                                });
                                for route in std::iter::once(None)
                                    .chain(routes.iter().map(|r| Some(r.into())))
                                {
                                    let original = best_objective_allocation(
                                        &group.search,
                                        &group.search,
                                        &request,
                                        prepared,
                                        choice,
                                        upgrade,
                                        route,
                                        &data,
                                        &mut progress,
                                        None,
                                        None,
                                        0,
                                        0,
                                        &mut None,
                                    )
                                    .unwrap();
                                    let cached = best_objective_allocation(
                                        &group.search,
                                        &group.search,
                                        &request,
                                        prepared,
                                        choice,
                                        upgrade,
                                        route,
                                        &data,
                                        &mut progress,
                                        Some(primary),
                                        None,
                                        0,
                                        0,
                                        &mut None,
                                    )
                                    .unwrap();
                                    assert_eq!(
                                        cached.key, original.key,
                                        "{} {weapon} {free} {objective:?} {upgrade} {:?}",
                                        data.profile_id, choice.skill_name
                                    );
                                    assert_eq!(cached.combat, original.combat);
                                    assert_eq!(cached.route_id, original.route_id);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn grouped_shared_primary_pruning_matches_independent_search() {
    let data = load_data();
    let mut request = base_request();
    request.character_level = 18;
    request.standard_max_upgrade = 0;
    request.somber_max_upgrade = 0;
    request.exact_upgrade = true;
    request.result_grouping = ResultGrouping::Weapon;
    request.aow_name = None;
    request.top_k = 1;

    for objective in [
        OptimizeObjective::MaxAr,
        OptimizeObjective::MaxPhysicalAr,
        OptimizeObjective::BleedThenAr,
    ] {
        request.objective = objective;
        let plan = prepare_search(&request, &data).expect("grouped exact comparison plan");
        let (unit_idx, unit) = plan
            .serial_work_units
            .iter()
            .enumerate()
            .find(|(_, unit)| unit.aow_end - unit.aow_start > 1)
            .map(|(index, unit)| (index, *unit))
            .expect("expected a grouped unit with multiple AoWs");
        let group = &plan.groups[unit.group_idx];
        assert_eq!(result_group_mode(&request), ResultGroupMode::WeaponOnly);
        assert!(unit.aow_end <= plan.group_aow_indices(group).len());

        let mut dynamic_progress =
            SerialSearchProgress::new(unit.candidate_count, 0, |_| {}, || true);
        let dynamic = search_dp_work_unit(
            &plan,
            unit,
            ResultGroupMode::WeaponOnly,
            &mut dynamic_progress,
            None,
            None,
        )
        .expect("grouped exact search");
        let mut exhaustive_progress =
            SerialSearchProgress::new(unit.candidate_count, 0, |_| {}, || true);
        let exhaustive = search_work_unit_exhaustive(
            &plan,
            unit,
            ResultGroupMode::WeaponOnly,
            &mut exhaustive_progress,
        )
        .expect("independent exhaustive search");

        assert_eq!(
            dynamic.len(),
            exhaustive.len(),
            "grouped work unit {unit_idx} objective={objective:?}"
        );
        assert_eq!(
            format!("{dynamic:?}"),
            format!("{exhaustive:?}"),
            "grouped fingerprint objective={objective:?}"
        );
    }
}

#[test]
fn grouped_score_cutoff_preserves_full_fingerprint_before_global_top_k_is_full() {
    let data = load_data();
    let mut request = base_request();
    request.character_level = 18;
    request.standard_max_upgrade = 0;
    request.somber_max_upgrade = 0;
    request.exact_upgrade = true;
    request.weapon_name = Some("Uchigatana".to_string());
    request.affinity = None;
    request.aow_name = None;
    request.result_grouping = ResultGrouping::Weapon;
    request.top_k = 25;

    for objective in [OptimizeObjective::MaxAr, OptimizeObjective::MaxPhysicalAr] {
        request.objective = objective;
        let plan = prepare_search(&request, &data).expect("grouped cutoff plan");
        let group_mode = result_group_mode(&request);
        assert_eq!(group_mode, ResultGroupMode::WeaponOnly);
        assert!(
            plan.serial_work_units.len() > 1,
            "cutoff fixture needs multiple grouped work units"
        );

        let total = plan
            .serial_work_units
            .iter()
            .map(|unit| unit.candidate_count)
            .sum();
        let mut pruned_progress = SerialSearchProgress::new(total, 0, |_| {}, || true);
        let pruned = score_serial(
            &plan,
            &plan.serial_work_units,
            group_mode,
            &mut pruned_progress,
            None,
            None,
        )
        .expect("grouped cutoff search");

        let mut unpruned_progress = SerialSearchProgress::new(total, 0, |_| {}, || true);
        let mut unpruned = Vec::<ScoredCandidate>::with_capacity(request.top_k);
        let mut saw_incomplete_group_cutoff = false;
        for unit in &plan.serial_work_units {
            let weapon = plan.weapons[plan.groups[unit.group_idx].prepared_idx]
                .weapon
                .name
                .as_str();
            if unpruned.len() < request.top_k
                && unpruned.iter().any(|candidate| {
                    plan.weapons[candidate.prepared_idx]
                        .weapon
                        .name
                        .eq_ignore_ascii_case(weapon)
                })
            {
                saw_incomplete_group_cutoff = true;
            }
            let mut unit_results =
                search_work_unit_exhaustive(&plan, *unit, group_mode, &mut unpruned_progress)
                    .expect("unpruned grouped search");
            merge_scored_top_k(
                &mut unpruned,
                unit_results.drain(..),
                &plan.weapons,
                group_mode,
                request.top_k,
            );
        }
        assert!(
            saw_incomplete_group_cutoff,
            "fixture must exercise a same-weapon cutoff while global top_k is incomplete"
        );

        assert_eq!(
            format!("{pruned:?}"),
            format!("{unpruned:?}"),
            "scored full fingerprint objective={objective:?}"
        );
        let pruned_rows = materialize_scored_candidates(&request, &data, &plan.weapons, pruned)
            .expect("materialize grouped cutoff search");
        let unpruned_rows = materialize_scored_candidates(&request, &data, &plan.weapons, unpruned)
            .expect("materialize unpruned grouped search");
        assert_eq!(
            format!("{pruned_rows:?}"),
            format!("{unpruned_rows:?}"),
            "materialized full fingerprint objective={objective:?}"
        );
    }
}

#[test]
fn exact_cutoff_preserves_the_winner_at_equal_score() {
    let data = load_data();
    let mut request = base_request();
    request.character_level = 9;
    request.standard_max_upgrade = 0;
    request.somber_max_upgrade = 0;
    request.exact_upgrade = true;
    request.aow_name = Some("Seppuku".to_string());
    request.affinity = Some("Blood".to_string());
    request.top_k = 1;
    let plan = prepare_search(&request, &data).expect("exact cutoff plan");
    let unit = *plan.serial_work_units.first().expect("exact cutoff unit");
    let group_mode = result_group_mode(&request);

    let mut unpruned_progress = SerialSearchProgress::new(unit.candidate_count, 0, |_| {}, || true);
    let unpruned = search_dp_work_unit(&plan, unit, group_mode, &mut unpruned_progress, None, None)
        .expect("unpruned exact search");
    let winner = unpruned.first().expect("unpruned winner");

    let mut equal_progress = SerialSearchProgress::new(unit.candidate_count, 0, |_| {}, || true);
    let equal_cutoff = search_dp_work_unit(
        &plan,
        unit,
        group_mode,
        &mut equal_progress,
        Some(&winner.key),
        None,
    )
    .expect("equal-score cutoff search");
    assert_eq!(equal_cutoff.len(), unpruned.len());
    assert_eq!(equal_cutoff[0].key, winner.key);
    assert_eq!(
        equal_cutoff[0].stats.combat_array(),
        winner.stats.combat_array()
    );

    let mut above_score = winner.key.clone();
    above_score.score =
        &winner.key.score + model_coefficient(1.0).expect("finite cutoff increment");
    let mut above_progress = SerialSearchProgress::new(unit.candidate_count, 0, |_| {}, || true);
    let above_cutoff = search_dp_work_unit(
        &plan,
        unit,
        group_mode,
        &mut above_progress,
        Some(&above_score),
        None,
    )
    .expect("above-score cutoff search");
    assert!(above_cutoff.is_empty());
}

#[test]
fn unique_primary_backtrack_rejects_a_tie_at_an_earlier_stage() {
    let search = RelevantStatSearch {
        mins: [0; COMBAT_STAT_COUNT],
        maxs: [2, 2, 2, 0, 0],
        active: [true, true, true, false, false],
        remaining_free: 2,
        candidate_count: 1,
    };
    let mut additions: DpAdditions = std::array::from_fn(|_| StatAdditions::Empty);
    additions[STAT_STR] = StatAdditions::Sparse(vec![vec![0], vec![], vec![]]);
    additions[STAT_DEX] = StatAdditions::Sparse(vec![vec![], vec![0, 1], vec![]]);
    additions[STAT_INT] = StatAdditions::Sparse(vec![vec![], vec![], vec![1]]);

    assert_eq!(
        unique_primary_combat(&search, &additions, &[STAT_STR, STAT_DEX, STAT_INT], 2),
        None
    );
}

#[test]
fn unique_primary_allocation_ignores_ties_in_losing_spends() {
    let search = RelevantStatSearch {
        mins: [0; COMBAT_STAT_COUNT],
        maxs: [2, 2, 2, 2, 0],
        active: [true, true, true, false, false],
        remaining_free: 2,
        candidate_count: 1,
    };
    let mut additions: DpAdditions = std::array::from_fn(|_| StatAdditions::Empty);
    additions[STAT_STR] = StatAdditions::Sparse(vec![vec![0], vec![], vec![]]);
    additions[STAT_DEX] = StatAdditions::Sparse(vec![vec![0], vec![1], vec![]]);
    additions[STAT_INT] = StatAdditions::Sparse(vec![vec![0], vec![0], vec![2]]);
    let ranks = vec![Some(0), Some(0), Some(1)];
    let mut progress = SerialSearchProgress::new(0, 0, |_| {}, || true);

    assert_eq!(
        exact_unique_primary_allocation(&search, &mut progress, &ranks, &additions).unwrap(),
        Some([0, 0, 2, 0, 0])
    );
}

#[test]
fn convergence_custom_stats_accepts_all_eight_stats_at_99() {
    let data = load_convergence_data();
    let mut request = base_request();
    request.class_name = CUSTOM_STATS_CLASS_NAME.to_string();
    request.character_level = 8 * 99;
    request.current_stats = Stats {
        vig: 99,
        mnd: 99,
        end: 99,
        str: 99,
        dex: 99,
        int: 99,
        fai: 99,
        arc: 99,
    };
    request.standard_max_upgrade = 15;
    request.somber_max_upgrade = 15;
    request.exact_upgrade = true;
    request.weapon_name = Some("Galvanic Culling Blade [Twinblade]".to_string());
    request.affinity = Some("Standard".to_string());

    let rows = optimize(&request, &data)
        .expect("Convergence custom stats should support the full eight-stat range");
    let best = rows.first().expect("full-range Convergence result");
    assert_eq!(best.stats, request.current_stats);

    request.character_level += 1;
    let error = optimize(&request, &data).expect_err("793 must exceed the custom-stats domain");
    assert!(error.contains("792 or lower"));
}

#[test]
fn dynamic_search_matches_exhaustive_search_for_every_objective() {
    for game_data in [load_data(), load_convergence_data()] {
        let cases = if game_data.profile_id == "vanilla" {
            vec![
                (
                    OptimizeObjective::MaxAr,
                    "Uchigatana",
                    "Blood",
                    Some("Seppuku"),
                ),
                (
                    OptimizeObjective::MaxPhysicalAr,
                    "Uchigatana",
                    "Blood",
                    Some("Seppuku"),
                ),
                (
                    OptimizeObjective::BleedThenAr,
                    "Uchigatana",
                    "Blood",
                    Some("Seppuku"),
                ),
                (
                    OptimizeObjective::AowFirstHit,
                    "Uchigatana",
                    "Keen",
                    Some("Unsheathe"),
                ),
                (
                    OptimizeObjective::AowFullSequence,
                    "Uchigatana",
                    "Keen",
                    Some("Unsheathe"),
                ),
                (
                    OptimizeObjective::AowFullSequence,
                    "Claymore",
                    "Standard",
                    Some("Wild Strikes"),
                ),
                (
                    OptimizeObjective::AowFirstHit,
                    "Claymore",
                    "Heavy",
                    Some("War Cry"),
                ),
                (
                    OptimizeObjective::AowFullSequence,
                    "Claymore",
                    "Heavy",
                    Some("War Cry"),
                ),
                (
                    OptimizeObjective::AowFullSequence,
                    "Claymore",
                    "Fire",
                    Some("Flaming Strike"),
                ),
                (
                    OptimizeObjective::AowFullSequence,
                    "Claymore",
                    "Flame Art",
                    Some("Flame Skewer"),
                ),
                (
                    OptimizeObjective::AowFullSequence,
                    "Uchigatana",
                    "Keen",
                    Some("Double Slash"),
                ),
                (
                    OptimizeObjective::AowFullSequence,
                    "Uchigatana",
                    "Keen",
                    Some("Storm Blade"),
                ),
                (
                    OptimizeObjective::AowFirstHit,
                    "Caestus",
                    "Occult",
                    Some("Lifesteal Fist"),
                ),
                (
                    OptimizeObjective::AowFullSequence,
                    "Caestus",
                    "Occult",
                    Some("Lifesteal Fist"),
                ),
                (
                    OptimizeObjective::MaxAr,
                    "Caestus",
                    "Occult",
                    Some("Lifesteal Fist"),
                ),
            ]
        } else {
            vec![
                (OptimizeObjective::MaxAr, "Uchigatana", "Mystic", None),
                (
                    OptimizeObjective::MaxPhysicalAr,
                    "Uchigatana",
                    "Mystic",
                    None,
                ),
                (OptimizeObjective::BleedThenAr, "Uchigatana", "Mystic", None),
            ]
        };
        for (objective, weapon, affinity, aow_name) in cases {
            let mut request = base_request();
            request.character_level = 18;
            request.weapon_name = Some(weapon.to_string());
            request.affinity = Some(affinity.to_string());
            request.aow_name = aow_name.map(str::to_string);
            request.standard_max_upgrade = game_data.rules.standard_max_upgrade.min(18);
            request.somber_max_upgrade = game_data.rules.somber_max_upgrade.min(18);
            request.exact_upgrade = true;
            request.objective = objective;
            request.top_k = 5;
            use_profile_class(&mut request, &game_data);
            let plan = prepare_search(&request, &game_data).expect("prepare exact comparison");
            let unit = *plan.serial_work_units.first().expect("exact work unit");
            let mut dynamic_progress =
                SerialSearchProgress::new(unit.candidate_count, 0, |_| {}, || true);
            let dynamic = search_dp_work_unit(
                &plan,
                unit,
                result_group_mode(&request),
                &mut dynamic_progress,
                None,
                None,
            )
            .expect("exact dynamic search");
            let mut exhaustive_progress =
                SerialSearchProgress::new(unit.candidate_count, 0, |_| {}, || true);
            let exhaustive = search_work_unit_exhaustive(
                &plan,
                unit,
                result_group_mode(&request),
                &mut exhaustive_progress,
            )
            .expect("exact exhaustive search");

            assert_eq!(dynamic.len(), exhaustive.len());
            for (fast, reference) in dynamic.iter().zip(exhaustive.iter()) {
                assert_eq!(fast.upgrade, reference.upgrade);
                assert_eq!(fast.stats.combat_array(), reference.stats.combat_array());
                assert_eq!(fast.key, reference.key);
                assert_eq!(fast.route_id, reference.route_id);
            }
            assert_eq!(
                format!(
                    "{:?}",
                    materialize_scored_candidates(&request, &game_data, &plan.weapons, dynamic)
                        .unwrap()
                ),
                format!(
                    "{:?}",
                    materialize_scored_candidates(&request, &game_data, &plan.weapons, exhaustive)
                        .unwrap()
                ),
                "complete ranked output {weapon}/{aow_name:?}/{objective:?}"
            );
        }
    }
}

#[test]
fn zero_budget_dynamic_search_matches_exhaustive_search_for_every_objective() {
    let data = load_data();
    let mut request = base_request();
    request.character_level = 93;
    request.current_stats = Stats {
        vig: 12,
        mnd: 11,
        end: 13,
        str: 96,
        dex: 15,
        int: 9,
        fai: 8,
        arc: 8,
    };
    request.weapon_name = Some("Giant-Crusher".to_string());
    request.affinity = Some("Heavy".to_string());
    request.exact_upgrade = false;
    request.standard_max_upgrade = data.rules.standard_max_upgrade;
    request.somber_max_upgrade = data.rules.somber_max_upgrade;
    request.top_k = 25;

    for objective in [
        OptimizeObjective::MaxAr,
        OptimizeObjective::MaxPhysicalAr,
        OptimizeObjective::BleedThenAr,
        OptimizeObjective::AowFirstHit,
        OptimizeObjective::AowFullSequence,
    ] {
        request.objective = objective;
        let plan = prepare_search(&request, &data).expect("zero-budget comparison plan");
        assert!(
            plan.groups
                .iter()
                .all(|group| group.search.remaining_free == 0),
            "{objective:?} unexpectedly has a stat budget"
        );
        for unit in &plan.serial_work_units {
            let mut dynamic_progress =
                SerialSearchProgress::new(unit.candidate_count, 0, |_| {}, || true);
            let dynamic = search_dp_work_unit(
                &plan,
                *unit,
                result_group_mode(&request),
                &mut dynamic_progress,
                None,
                None,
            )
            .expect("zero-budget dynamic search");
            let mut exhaustive_progress =
                SerialSearchProgress::new(unit.candidate_count, 0, |_| {}, || true);
            let exhaustive = search_work_unit_exhaustive(
                &plan,
                *unit,
                result_group_mode(&request),
                &mut exhaustive_progress,
            )
            .expect("zero-budget exhaustive search");

            assert_eq!(dynamic.len(), exhaustive.len());
            for (fast, reference) in dynamic.iter().zip(exhaustive.iter()) {
                assert_eq!(fast.upgrade, reference.upgrade);
                assert_eq!(fast.stats.combat_array(), reference.stats.combat_array());
                assert_eq!(fast.key, reference.key);
                assert_eq!(fast.route_id, reference.route_id);
            }
        }
    }
}

// Deliberately independent of RelevantStatSearch, its mask, counter, and inactive fill.
fn all_five_allocations(
    mins: [u8; COMBAT_STAT_COUNT],
    maxs: [u8; COMBAT_STAT_COUNT],
    budget: u16,
) -> Vec<[u8; COMBAT_STAT_COUNT]> {
    fn visit(
        current: &mut [u8; COMBAT_STAT_COUNT],
        maxs: &[u8; COMBAT_STAT_COUNT],
        index: usize,
        left: u16,
        out: &mut Vec<[u8; COMBAT_STAT_COUNT]>,
    ) {
        if index == COMBAT_STAT_COUNT {
            if left == 0 {
                out.push(*current);
            }
            return;
        }
        let minimum = current[index];
        for add in 0..=left.min(u16::from(maxs[index] - minimum)) {
            current[index] = minimum + add as u8;
            visit(current, maxs, index + 1, left - add, out);
        }
        current[index] = minimum;
    }
    let mut result = Vec::new();
    let mut current = mins;
    visit(&mut current, &maxs, 0, budget, &mut result);
    result
}

fn exact_key_components(key: &ObjectiveKey) -> [num_rational::BigRational; 5] {
    key.components().map(|value| value.to_big())
}

#[test]
fn independent_all_five_oracle_checks_relevance_and_exact_winners() {
    for data in [load_data(), load_convergence_data()] {
        let cases = if data.profile_id == "vanilla" {
            vec![
                ("Uchigatana", "Blood", Some("Seppuku")),
                ("Uchigatana", "Keen", Some("Unsheathe")),
                ("Claymore", "Standard", Some("Wild Strikes")),
                ("Claymore", "Sacred", Some("Sacred Blade")),
                ("Giant-Crusher", "Heavy", Some("Prelate's Charge")),
                ("Iron Ball", "Heavy", None),
                ("Longbow", "Standard", None),
            ]
        } else {
            vec![("Uchigatana", "Mystic", None)]
        };
        for (weapon, affinity, aow) in cases {
            for objective in [
                OptimizeObjective::MaxAr,
                OptimizeObjective::MaxPhysicalAr,
                OptimizeObjective::BleedThenAr,
                OptimizeObjective::AowFirstHit,
                OptimizeObjective::AowFullSequence,
            ] {
                if (data.profile_id != "vanilla" || aow.is_none() || aow == Some("Seppuku"))
                    && matches!(
                        objective,
                        OptimizeObjective::AowFirstHit | OptimizeObjective::AowFullSequence
                    )
                {
                    continue;
                }
                for (strength, locked) in [(67, false), (98, true)] {
                    let mut request = base_request();
                    request.current_stats =
                        stats_with_combat(request.current_stats, [strength, 40, 35, 35, 35]);
                    request.character_level = 9 + request.current_stats.sum_all_8() - 88 + 3;
                    request.weapon_name = Some(weapon.to_string());
                    request.affinity = Some(affinity.to_string());
                    request.aow_name = aow.map(str::to_string);
                    request.objective = objective;
                    request.exact_upgrade = true;
                    request.standard_max_upgrade = data.rules.standard_max_upgrade;
                    request.somber_max_upgrade = data.rules.somber_max_upgrade;
                    request.two_handing = true;
                    if locked {
                        request.locked_combat_stats[STAT_INT] = Some(35);
                        request.min_combat_stats[STAT_FAI] = 36;
                    }
                    use_profile_class(&mut request, &data);
                    let plan = prepare_search(&request, &data).expect("oracle request");
                    let group = plan.groups.first().unwrap_or_else(|| {
                        panic!(
                            "no oracle group: {} {weapon}/{affinity} {aow:?} {objective:?}",
                            data.profile_id
                        )
                    });
                    let prepared = &plan.weapons[group.prepared_idx];
                    let choice = &prepared.aow_choices[plan.group_aow_indices(group)[0] as usize];
                    let rows = data.search_index().row_set_rows(choice.row_set_id, &data);
                    let routes = prepare_scalar_aow_routes(&rows, &data).unwrap().unwrap();
                    let routes: Vec<_> = if routes.is_empty() {
                        vec![None]
                    } else {
                        routes.iter().map(|r| Some(r.into())).collect()
                    };
                    let search = &group.search;
                    let upgrade = prepared.upgrades[0];
                    let all = all_five_allocations(search.mins, search.maxs, search.remaining_free);
                    assert!(!all.is_empty());
                    let mut reduced = Vec::new();
                    let mut current = search.mins;
                    search.visit(&mut current, |combat| {
                        reduced.push(*combat);
                        true
                    });
                    for route in routes {
                        let evaluate = |combat| {
                            evaluate_objective_allocation(
                                combat, &request, prepared, choice, upgrade, route, &data,
                            )
                            .unwrap()
                        };
                        let best = |candidates: &[[u8; COMBAT_STAT_COUNT]]| {
                            candidates
                                .iter()
                                .copied()
                                .map(evaluate)
                                .reduce(|a, b| {
                                    if better_objective_allocation(&b, &a) {
                                        b
                                    } else {
                                        a
                                    }
                                })
                                .unwrap()
                        };
                        let reference = best(&all);
                        let pruned = best(&reduced);
                        let context = format!(
                            "{} {weapon}/{affinity} {objective:?} STR={strength} route={:?}",
                            data.profile_id,
                            route.map(|r: ScalarRouteRef<'_, '_>| r.route_id())
                        );
                        assert_eq!(
                            pruned.combat, reference.combat,
                            "active-set reduction: {context}"
                        );
                        assert_eq!(
                            exact_key_components(&pruned.key),
                            exact_key_components(&reference.key),
                            "active-set metrics: {context}"
                        );
                        let baseline = exact_key_components(&evaluate(search.mins).key);
                        for stat in 0..COMBAT_STAT_COUNT {
                            if search.active[stat] {
                                continue;
                            }
                            for value in search.mins[stat]..=search.maxs[stat] {
                                let mut combat = search.mins;
                                combat[stat] = value;
                                assert_eq!(
                                    exact_key_components(&evaluate(combat).key),
                                    baseline,
                                    "inactive stat {stat}={value}: {context}"
                                );
                            }
                        }
                        let mut progress = SerialSearchProgress::new(0, 0, |_| {}, || true);
                        let dynamic = best_objective_allocation(
                            search,
                            search,
                            &request,
                            prepared,
                            choice,
                            upgrade,
                            route,
                            &data,
                            &mut progress,
                            None,
                            None,
                            0,
                            0,
                            &mut None,
                        )
                        .unwrap();
                        // Exact-key agreement is distinct from stat-vector canonical tie
                        // agreement; both are required by the optimizer contract.
                        assert_eq!(
                            exact_key_components(&dynamic.key),
                            exact_key_components(&reference.key),
                            "DP metrics: {context}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn exact_dp_matches_exhaustive_on_the_former_f32_counterexample() {
    let data = load_convergence_data();
    let mut request = base_request();
    request.current_stats = stats_with_combat(request.current_stats, [67, 40, 35, 35, 35]);
    request.character_level = 9 + request.current_stats.sum_all_8() - 88 + 3;
    request.affinity = Some("Mystic".to_string());
    request.standard_max_upgrade = 15;
    request.somber_max_upgrade = 15;
    request.exact_upgrade = true;
    request.two_handing = true;
    use_profile_class(&mut request, &data);
    let plan = prepare_search(&request, &data).unwrap();
    let group = &plan.groups[0];
    let prepared = &plan.weapons[group.prepared_idx];
    let choice = &prepared.aow_choices[plan.group_aow_indices(group)[0] as usize];
    let evaluate = |combat| {
        evaluate_objective_allocation(combat, &request, prepared, choice, 15, None, &data).unwrap()
    };
    let reference = all_five_allocations(
        group.search.mins,
        group.search.maxs,
        group.search.remaining_free,
    )
    .into_iter()
    .map(evaluate)
    .reduce(|a, b| {
        if better_objective_allocation(&b, &a) {
            b
        } else {
            a
        }
    })
    .unwrap();
    let mut progress = SerialSearchProgress::new(0, 0, |_| {}, || true);
    let dynamic = best_objective_allocation(
        &group.search,
        &group.search,
        &request,
        prepared,
        choice,
        15,
        None,
        &data,
        &mut progress,
        None,
        None,
        0,
        0,
        &mut None,
    )
    .unwrap();
    // The old f32 DP rounded these two allocations into a tie and retained
    // the non-canonical vector. Exact keys make the DP and exhaustive oracle
    // agree on both the complete ranking key and canonical stats.
    assert_eq!(dynamic.key, reference.key);
    assert_eq!(dynamic.combat, reference.combat);
}

#[test]
fn exact_completion_preserves_sub_ulp_order() {
    let preferred_stats = ObjectiveAllocation {
        key: ObjectiveKey {
            score: model_coefficient(1.0).expect("finite test score"),
            ..Default::default()
        },
        ar: DamageBreakdown::default(),
        combat: [10, 11, 10, 10, 10],
        route_id: None,
    };
    let slightly_higher = ObjectiveAllocation {
        key: ObjectiveKey {
            score: model_coefficient(f32::from_bits(1.0_f32.to_bits() + 1))
                .expect("finite test score"),
            ..Default::default()
        },
        combat: [11, 10, 10, 10, 10],
        route_id: None,
        ..preferred_stats.clone()
    };
    assert!(better_objective_allocation(
        &slightly_higher,
        &preferred_stats
    ));
    let completion = ObjectiveKey {
        score: model_coefficient(4.0).expect("finite test score"),
        ..Default::default()
    };
    let complete = |mut allocation: ObjectiveAllocation| {
        allocation.key = add_objective_key(&allocation.key, &completion);
        allocation
    };
    assert!(
        complete(preferred_stats.clone()).key.score < complete(slightly_higher.clone()).key.score
    );
    assert!(better_objective_allocation(
        &complete(slightly_higher),
        &complete(preferred_stats)
    ));
}

#[test]
fn exact_dp_honors_cancellation_during_a_small_domain_scan() {
    let zero = ObjectiveKey::default().components();
    let deltas = std::array::from_fn(|_| vec![zero.clone(), zero.clone(), zero.clone()]);
    let mut callback_count = 0;
    let error = super::exact_dp::solve_exact(
        &zero,
        &deltas,
        [0; COMBAT_STAT_COUNT],
        [true; COMBAT_STAT_COUNT],
        2,
        false,
        None,
        &mut || {
            callback_count += 1;
            callback_count < 2
        },
    )
    .expect_err("exact DP must stop when cancelled");
    assert_eq!(error, SearchError::Cancelled);
    assert!(callback_count >= 2);
}

#[test]
fn shipped_scalar_coefficients_preserve_hit_positivity() {
    let nonnegative = |values: &[f32]| values.iter().all(|x| x.is_finite() && *x >= 0.0);
    for data in [load_data(), load_convergence_data()] {
        for weapon in &data.weapons {
            assert!(
                nonnegative(&weapon.base) && nonnegative(&weapon.scaling),
                "{}",
                weapon.name
            );
        }
        for reinforce in data.reinforce.iter().flatten().flatten() {
            assert!(nonnegative(&reinforce.damage_mult));
            assert!(nonnegative(&reinforce.scaling_mult));
            assert!(nonnegative(&[reinforce.base_attack_mult]));
        }
        for (id, curve) in data.calc_correct.iter().enumerate() {
            if let Some(curve) = curve {
                for (stat, value) in curve.iter().enumerate() {
                    if let Some(value) = value {
                        assert!(
                            nonnegative(&[*value]),
                            "{} curve={id} stat={stat}",
                            data.profile_id
                        );
                    }
                }
            }
        }
        for (id, correction) in &data.attack_element_correct_ext {
            for stat in 0..COMBAT_STAT_COUNT {
                assert!(nonnegative(&correction.influence[stat]), "override {id}");
                for rate in correction.overwrite[stat].iter().flatten() {
                    assert!(nonnegative(&[*rate]), "override {id}");
                }
            }
        }
        for aow in &data.aows {
            assert!(nonnegative(&aow.buff_attack_power), "{}", aow.name);
        }
        for row in data
            .aow_attack_rows
            .values()
            .chain(data.native_skill_attack_rows.values())
            .flatten()
        {
            assert!(
                nonnegative(&row.motion_values)
                    && nonnegative(&row.attack_base)
                    && nonnegative(&[row.weapon_buff_mv]),
                "{} row={}",
                row.raw_name,
                row.sheet_row
            );
        }
    }
}

#[test]
fn compiled_routes_preserve_first_hit_and_per_hit_separability() {
    let data = load_data();
    let close = |left: f32, right: f32| {
        assert!(
            (left - right).abs() <= 32.0 * f32::EPSILON * left.abs().max(right.abs()).max(1.0),
            "{left} != {right}"
        );
    };
    let mut route_count = 0;
    for (weapon, affinity, aow) in [
        ("Uchigatana", "Keen", "Unsheathe"),
        ("Claymore", "Standard", "Wild Strikes"),
        ("Claymore", "Sacred", "Sacred Blade"),
        ("Claymore", "Fire", "Flaming Strike"),
        ("Giant-Crusher", "Heavy", "Prelate's Charge"),
        ("Iron Ball", "Cold", "Hoarfrost Stomp"),
    ] {
        let mut request = broad_request();
        request.weapon_name = Some(weapon.to_string());
        request.affinity = Some(affinity.to_string());
        request.aow_name = Some(aow.to_string());
        request.objective = OptimizeObjective::AowFullSequence;
        let plan = prepare_search(&request, &data).unwrap();
        let group = plan
            .groups
            .first()
            .unwrap_or_else(|| panic!("no routes for {weapon}/{aow}"));
        let prepared = &plan.weapons[group.prepared_idx];
        let choice = &prepared.aow_choices[plan.group_aow_indices(group)[0] as usize];
        let rows = data.search_index().row_set_rows(choice.row_set_id, &data);
        let routes = prepare_scalar_aow_routes(&rows, &data).unwrap().unwrap();
        assert!(!routes.is_empty(), "{weapon}/{aow}");
        for upgrade in [0, prepared.upgrades[0]] {
            for two_handing in [false, true] {
                request.two_handing = two_handing;
                let evaluate = |combat| {
                    let stats = stats_with_combat(request.current_stats, combat);
                    calculate_aow_routes(
                        prepared.weapon,
                        &rows,
                        upgrade,
                        &stats,
                        effective_str_for_weapon(&request, prepared.weapon, stats.str),
                        &data,
                    )
                    .unwrap()
                };
                let minimum = group.search.mins;
                let base = evaluate(minimum);
                let mut samples = all_five_allocations(minimum, [99; COMBAT_STAT_COUNT], 2);
                // Include soft caps and every reachable effective STR, not just low-budget moves.
                for stat in 0..COMBAT_STAT_COUNT {
                    for value in minimum[stat]..=99 {
                        let mut combat = minimum;
                        combat[stat] = value;
                        samples.push(combat);
                    }
                }
                samples.extend([[99; COMBAT_STAT_COUNT], [80; COMBAT_STAT_COUNT]]);
                for route in &routes {
                    route_count += 1;
                    let base_route = base.iter().find(|r| r.route_id == route.route_id).unwrap();
                    let base_hits: Vec<_> =
                        base_route.actions.iter().flat_map(|a| &a.hits).collect();
                    let first = base_hits.iter().position(|hit| hit.damage.total() > 0.0);
                    for combat in &samples {
                        let actual = evaluate(*combat);
                        let actual = actual
                            .iter()
                            .find(|r| r.route_id == route.route_id)
                            .unwrap();
                        let hits: Vec<_> = actual.actions.iter().flat_map(|a| &a.hits).collect();
                        assert_eq!(hits.len(), base_hits.len());
                        assert_eq!(
                            hits.iter().position(|h| h.damage.total() > 0.0),
                            first,
                            "{weapon}/{aow}/{}",
                            route.route_id
                        );
                        let stats = stats_with_combat(request.current_stats, *combat);
                        for multiplier in [1.0, 2.05] {
                            let scalar = evaluate_scalar_aow_route(
                                route,
                                prepared.weapon,
                                upgrade,
                                &stats,
                                effective_str_for_weapon(&request, prepared.weapon, stats.str),
                                multiplier,
                                &data,
                            )
                            .unwrap();
                            close(
                                scalar.first_hit_damage,
                                actual.first_hit_damage * multiplier,
                            );
                            close(
                                scalar.full_sequence_damage,
                                actual.total_damage.total() * multiplier,
                            );
                        }
                        let single_stat_routes: Vec<_> = (0..COMBAT_STAT_COUNT)
                            .map(|stat| {
                                let mut single = minimum;
                                single[stat] = combat[stat];
                                evaluate(single)
                                    .into_iter()
                                    .find(|r| r.route_id == route.route_id)
                                    .unwrap()
                            })
                            .collect();
                        for (index, hit) in hits.iter().enumerate() {
                            let mut reconstructed = f64::from(base_hits[index].damage.total());
                            for single in &single_stat_routes {
                                let single_hit = single
                                    .actions
                                    .iter()
                                    .flat_map(|a| &a.hits)
                                    .nth(index)
                                    .unwrap();
                                assert_eq!(single_hit.sheet_row, hit.sheet_row);
                                assert_eq!(single_hit.buff_active, hit.buff_active);
                                reconstructed += f64::from(single_hit.damage.total())
                                    - f64::from(base_hits[index].damage.total());
                            }
                            close(hit.damage.total(), reconstructed as f32);
                        }
                    }
                }
            }
        }
    }
    assert!(route_count > 24, "include branching routes");
}

#[test]
fn compiled_first_hit_skips_zero_damage_activation() {
    let mut data = load_data();
    let aow = data
        .aows
        .iter_mut()
        .find(|a| a.name == "Flaming Strike")
        .unwrap();
    // Synthetic activation-before-hit case, not a claim about real Flaming Strike timing.
    aow.buff_activation_action_id = Some("activation".to_string());
    aow.buff_attack_power = [0.0, 0.0, 90.0, 0.0, 0.0];
    let aow_id = aow.aow_id;
    let row = data
        .aow_attack_rows
        .get_mut(&aow_id)
        .unwrap()
        .iter_mut()
        .find(|r| r.sheet_row == 1305)
        .unwrap();
    // Keep the activation row but make its damage zero.
    row.motion_values = [0.0; 5];
    row.attack_base = [0.0; 5];
    let mut request = broad_request();
    request.weapon_name = Some("Claymore".to_string());
    request.affinity = Some("Fire".to_string());
    request.aow_name = Some("Flaming Strike".to_string());
    request.objective = OptimizeObjective::AowFirstHit;
    let plan = prepare_search(&request, &data).unwrap();
    let group = &plan.groups[0];
    let prepared = &plan.weapons[group.prepared_idx];
    let choice = &prepared.aow_choices[plan.group_aow_indices(group)[0] as usize];
    let rows = data.search_index().row_set_rows(choice.row_set_id, &data);
    let routes = prepare_scalar_aow_routes(&rows, &data).unwrap().unwrap();
    assert!(!routes.is_empty());
    let mut samples = all_five_allocations(group.search.mins, [99; COMBAT_STAT_COUNT], 2);
    samples.extend([group.search.mins, [99; COMBAT_STAT_COUNT]]);
    for combat in samples {
        let stats = stats_with_combat(request.current_stats, combat);
        let strength = effective_str_for_weapon(&request, prepared.weapon, stats.str);
        let displayed =
            calculate_aow_routes(prepared.weapon, &rows, 25, &stats, strength, &data).unwrap();
        for route in &routes {
            let displayed = displayed
                .iter()
                .find(|r| r.route_id == route.route_id)
                .unwrap();
            let hits: Vec<_> = displayed.actions.iter().flat_map(|a| &a.hits).collect();
            assert_eq!(hits[0].damage.total(), 0.0);
            let first = hits.iter().find(|h| h.damage.total() > 0.0).unwrap();
            assert_eq!(first.sheet_row, 1306);
            assert!(first.buff_active);
            let scalar =
                evaluate_scalar_aow_route(route, prepared.weapon, 25, &stats, strength, 1.0, &data)
                    .unwrap();
            assert_eq!(scalar.first_hit_damage, first.damage.total());
        }
    }
}

#[test]
fn sole_scaling_aow_shortcut_respects_plateaus_and_nonmonotonic_curves() {
    let mut data = load_data();
    let curve = data.calc_curve_mut(1).expect("physical curve 1");
    // The best value is a plateau before the terminal point, with a dip in
    // between. A single-stat shortcut must defer to the exact DP here.
    curve[12] = Some(1.0);
    curve[13] = Some(4.0);
    curve[14] = Some(4.0);
    curve[15] = Some(2.0);
    curve[16] = Some(3.0);

    let mut request = base_request();
    request.character_level = 13;
    request.weapon_name = Some("Mace".to_string());
    request.affinity = Some("Heavy".to_string());
    request.aow_name = Some("Wild Strikes".to_string());
    request.standard_max_upgrade = 0;
    request.somber_max_upgrade = 0;
    request.exact_upgrade = true;

    for objective in [
        OptimizeObjective::AowFirstHit,
        OptimizeObjective::AowFullSequence,
    ] {
        request.objective = objective;
        let plan = prepare_search(&request, &data).expect("sole-scaling AoW plan");
        let group = plan.groups.first().expect("sole-scaling AoW group");
        let prepared = &plan.weapons[group.prepared_idx];
        let choice = &prepared.aow_choices[plan.group_aow_indices(group)[0] as usize];
        let rows = data.search_index().row_set_rows(choice.row_set_id, &data);
        let routes = prepare_scalar_aow_routes(&rows, &data)
            .expect("compile sole-scaling AoW routes")
            .expect("sole-scaling AoW routes are supported");
        assert!(!routes.is_empty());

        for route in &routes {
            let formula = crate::math::exact::compile_scalar_route_formula(
                route,
                prepared.weapon,
                prepared.upgrades[0],
                request.damage_multiplier(),
                &data,
                formula_max_stats(&group.search, &request, prepared.weapon),
            )
            .expect("compile sole-scaling AoW formula");
            assert_eq!(
                formula.sole_scaling_stat(objective == OptimizeObjective::AowFirstHit),
                Some(STAT_STR),
                "fixture must exercise the single-stat shortcut"
            );

            let reference = all_five_allocations(
                group.search.mins,
                group.search.maxs,
                group.search.remaining_free,
            )
            .into_iter()
            .map(|combat| {
                evaluate_objective_allocation(
                    combat,
                    &request,
                    prepared,
                    choice,
                    prepared.upgrades[0],
                    Some(route.into()),
                    &data,
                )
                .expect("evaluate exhaustive sole-scaling AoW allocation")
            })
            .reduce(|left, right| {
                if better_objective_allocation(&right, &left) {
                    right
                } else {
                    left
                }
            })
            .expect("exhaustive sole-scaling AoW allocation");

            let mut progress = SerialSearchProgress::new(0, 0, |_| {}, || true);
            let actual = best_objective_allocation(
                &group.search,
                &group.search,
                &request,
                prepared,
                choice,
                prepared.upgrades[0],
                Some(route.into()),
                &data,
                &mut progress,
                None,
                None,
                0,
                0,
                &mut None,
            )
            .expect("exact sole-scaling AoW allocation");
            assert_eq!(actual.key, reference.key, "objective={objective:?}");
            assert_eq!(actual.combat, reference.combat, "objective={objective:?}");
            assert_ne!(
                actual.combat[STAT_STR], group.search.maxs[STAT_STR],
                "the terminal STR must not win the plateau fixture"
            );
        }
    }
}

#[test]
fn dynamic_ar_search_checks_every_feasible_active_spend() {
    for (values, expected_str) in [
        ([0.0, 1.0, 0.5], 13),
        ([0.0, 0.5, 1.0], 14),
        ([1.0, 0.5, 0.0], 12),
    ] {
        let mut game_data = load_data();
        let curve = game_data.calc_curve_mut(1).expect("physical curve 1");
        for (stat, value) in (12_usize..=14).zip(values) {
            curve[stat] = Some(value);
        }

        let mut request = base_request();
        request.character_level = 11;
        request.weapon_name = Some("Club".to_string());
        request.affinity = Some("Heavy".to_string());
        request.top_k = 1;
        let plan = prepare_search(&request, &game_data).expect("prepare spend comparison");
        let unit = *plan.serial_work_units.first().expect("AR work unit");
        let mut dynamic_progress =
            SerialSearchProgress::new(unit.candidate_count, 0, |_| {}, || true);
        let dynamic = search_dp_work_unit(
            &plan,
            unit,
            result_group_mode(&request),
            &mut dynamic_progress,
            None,
            None,
        )
        .expect("dynamic AR search");
        let mut exhaustive_progress =
            SerialSearchProgress::new(unit.candidate_count, 0, |_| {}, || true);
        let exhaustive = search_work_unit_exhaustive(
            &plan,
            unit,
            result_group_mode(&request),
            &mut exhaustive_progress,
        )
        .expect("exhaustive AR search");

        assert_eq!(dynamic[0].key, exhaustive[0].key);
        assert_eq!(
            dynamic[0].stats.combat_array(),
            exhaustive[0].stats.combat_array()
        );
        assert_eq!(dynamic[0].stats.str, expected_str);
    }
}

#[test]
fn vanilla_export_sized_search_handles_unsupported_utility_effect_rows() {
    let game_data = load_data();
    let mut request = broad_request();
    request.character_level = 180;
    request.two_handing = true;
    request.top_k = 500;

    let rows = optimize(&request, &game_data).expect("top-500 Vanilla export search");
    assert!(!rows.is_empty());
    assert!(rows.len() <= 500);
}

#[test]
fn profiled_optimizer_preserves_results_and_reports_all_phases() {
    let game_data = load_data();
    let request = base_request();
    let expected = optimize(&request, &game_data).expect("ordinary optimizer succeeds");
    let profiled = optimize_profiled(&request, &game_data).expect("profiled optimizer succeeds");

    assert_eq!(profiled.rows.len(), expected.len());
    assert_eq!(profiled.estimate.weapon_candidates, 1);
    for (actual, expected) in profiled.rows.iter().zip(expected.iter()) {
        assert_eq!(actual.weapon_id, expected.weapon_id);
        assert_eq!(actual.aow_id, expected.aow_id);
        assert_eq!(actual.upgrade, expected.upgrade);
        assert_eq!(actual.stats, expected.stats);
        assert_eq!(actual.exact_key, expected.exact_key);
        assert!((actual.score - expected.score).abs() < 0.001);
    }
    assert!(profiled.timings.preparation > Duration::ZERO);
    assert!(profiled.timings.scoring > Duration::ZERO);
    assert!(profiled.timings.materialization > Duration::ZERO);
}

#[test]
fn level_range_matches_independent_exact_searches() {
    let game_data = load_data();
    let mut request = base_request();
    request.top_k = 1;
    request.exact_upgrade = true;
    let levels = [12, 9, 10, 12];
    let mut completed = Vec::new();
    let ranged = optimize_level_range_with_progress(
        &request,
        &levels,
        &game_data,
        |level| {
            completed.push(level);
            true
        },
        || true,
    )
    .expect("level range succeeds");

    assert_eq!(completed, vec![9, 10, 12]);
    assert_eq!(
        ranged.iter().map(|entry| entry.level).collect::<Vec<_>>(),
        vec![9, 10, 12]
    );
    for entry in ranged {
        let mut independent_request = request.clone();
        independent_request.character_level = entry.level;
        let expected =
            optimize(&independent_request, &game_data).expect("independent level succeeds");
        assert_eq!(entry.rows.len(), expected.len());
        for (actual, expected) in entry.rows.iter().zip(expected.iter()) {
            assert_eq!(actual.weapon_id, expected.weapon_id);
            assert_eq!(actual.affinity, expected.affinity);
            assert_eq!(actual.upgrade, expected.upgrade);
            assert_eq!(actual.stats.combat_array(), expected.stats.combat_array());
            assert_eq!(actual.exact_key, expected.exact_key);
            assert!((actual.score - expected.score).abs() < 0.001);
        }
    }
}

fn assert_level_range_matches_independent_searches(
    request: &OptimizeRequest,
    levels: &[u16],
    game_data: &GameData,
) {
    let mut ordered_levels = levels.to_vec();
    ordered_levels.sort_unstable();
    ordered_levels.dedup();
    let ranged = optimize_level_range_with_progress(request, levels, game_data, |_| true, || true)
        .expect("fixed loadout range succeeds");
    let independent = ordered_levels
        .iter()
        .map(|level| {
            let mut level_request = request.clone();
            level_request.character_level = *level;
            optimize(&level_request, game_data).map(|rows| LevelOptimizeResult {
                level: *level,
                rows,
            })
        })
        .collect::<Result<Vec<_>, _>>()
        .expect("fixed loadout independent searches succeed");

    assert_eq!(format!("{ranged:?}"), format!("{independent:?}"));
}

#[test]
fn fixed_loadout_level_range_reuse_preserves_objectives_and_budget_edges() {
    let game_data = load_data();
    for objective in [
        OptimizeObjective::MaxAr,
        OptimizeObjective::MaxPhysicalAr,
        OptimizeObjective::BleedThenAr,
    ] {
        let mut request = base_request();
        request.character_level = 80;
        request.affinity = Some("Blood".to_string());
        request.aow_name = Some("Seppuku".to_string());
        request.exact_upgrade = true;
        request.top_k = 1;
        request.objective = objective;
        assert_level_range_matches_independent_searches(
            &request,
            &[100, 80, 90, 81, 100],
            &game_data,
        );
        let mut any_ash = request.clone();
        any_ash.aow_name = None;
        assert!(level_range_reuse_enabled(&any_ash));
        assert_level_range_matches_independent_searches(
            &any_ash,
            &[100, 80, 90, 81, 100],
            &game_data,
        );

        let active = active_mask_for(
            &game_data,
            "Uchigatana",
            "Blood",
            objective,
            Some("Seppuku"),
        );
        let inactive = active
            .iter()
            .enumerate()
            .filter_map(|(index, is_active)| (!is_active).then_some(index))
            .collect::<Vec<_>>();
        assert!(
            inactive.len() >= 2,
            "fixture needs two inactive combat stats"
        );
        let mut constrained = request.clone();
        let current = constrained.current_stats.combat_array();
        constrained.min_combat_stats[inactive[0]] = current[inactive[0]] + 2;
        constrained.locked_combat_stats[inactive[1]] = Some(current[inactive[1]] + 3);
        assert_level_range_matches_independent_searches(
            &constrained,
            &[100, 80, 90, 80, 100],
            &game_data,
        );
        constrained.two_handing = true;
        constrained.dlc_scaling = true;
        constrained.scadutree_level = 12;
        constrained.locked_combat_stats[0] = Some(20);
        assert_level_range_matches_independent_searches(
            &constrained,
            &[80, 81, 99, 200],
            &game_data,
        );
    }

    let mut threshold = base_request();
    threshold.affinity = Some("Blood".to_string());
    threshold.aow_name = Some("Seppuku".to_string());
    threshold.exact_upgrade = true;
    threshold.top_k = 1;
    threshold.weapon_name = Some("Bastard Sword".to_string());
    assert_level_range_matches_independent_searches(&threshold, &[30, 9, 20, 12, 30], &game_data);
}

#[test]
fn level_range_reuse_depends_on_the_pinned_loadout_not_the_objective() {
    let mut request = base_request();
    request.affinity = Some("Blood".to_string());
    request.exact_upgrade = true;
    request.top_k = 1;
    for objective in OptimizeObjective::ALL {
        request.objective = objective;
        assert!(level_range_reuse_enabled(&request));
    }
    let mut unpinned = request.clone();
    unpinned.weapon_name = None;
    assert!(!level_range_reuse_enabled(&unpinned));
    unpinned = request.clone();
    unpinned.affinity = None;
    assert!(!level_range_reuse_enabled(&unpinned));
    unpinned = request.clone();
    unpinned.exact_upgrade = false;
    assert!(!level_range_reuse_enabled(&unpinned));
    unpinned.exact_upgrade = true;
    unpinned.top_k = 2;
    assert!(!level_range_reuse_enabled(&unpinned));
}

#[test]
fn fixed_loadout_skill_range_reuse_matches_independent_searches() {
    for (game_data, affinity, skill) in [
        (load_data(), "Blood", Some("Seppuku")),
        (load_data(), "Keen", Some("Unsheathe")),
        (load_data(), "Standard", None),
        (load_convergence_data(), "Standard", None),
    ] {
        for threads in [1, rayon::current_num_threads()] {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap()
                .install(|| {
                    for objective in [
                        OptimizeObjective::AowFirstHit,
                        OptimizeObjective::AowFullSequence,
                    ] {
                        let mut request = base_request();
                        request.character_level = 80;
                        request.affinity = Some(affinity.to_string());
                        request.aow_name = skill.map(str::to_string);
                        request.exact_upgrade = true;
                        request.standard_max_upgrade = game_data.rules.standard_max_upgrade;
                        request.somber_max_upgrade = game_data.rules.somber_max_upgrade;
                        request.top_k = 1;
                        request.objective = objective;
                        use_profile_class(&mut request, &game_data);
                        assert!(level_range_reuse_enabled(&request));
                        let start = request.character_level;
                        let levels = [start + 20, start, start + 10, start + 1, start + 20];
                        assert_level_range_matches_independent_searches(
                            &request, &levels, &game_data,
                        );
                        let mut constrained = request.clone();
                        constrained.min_combat_stats[STAT_DEX] += 2;
                        constrained.locked_combat_stats[STAT_INT] =
                            Some(constrained.current_stats.int + 3);
                        constrained.two_handing = true;
                        assert_level_range_matches_independent_searches(
                            &constrained,
                            &levels,
                            &game_data,
                        );
                    }
                });
        }
    }
}

#[test]
fn lower_level_plans_match_plans_built_for_that_level() {
    let game_data = load_data();
    let mut open = base_request();
    open.weapon_name = None;
    open.affinity = None;
    open.objective = OptimizeObjective::AowFirstHit;
    let mut constrained = open.clone();
    constrained.two_handing = true;
    constrained.min_combat_stats[STAT_DEX] = 20;
    constrained.locked_combat_stats[STAT_INT] = Some(12);
    // Level 9 leaves no free points, so weapons whose requirements need raises drop out.
    for (request, levels) in [(&open, [9, 10, 25, 40]), (&constrained, [21, 22, 30, 60])] {
        let mut max_request = request.clone();
        max_request.character_level = levels[3];
        let constraints = build_combat_constraints(&max_request, &game_data).unwrap();
        let weapons: Arc<[PreparedWeapon<'_>]> = Arc::from(
            prepare_weapons_with_cancel(&max_request, &game_data, Some(constraints), &mut || true)
                .unwrap()
                .into_boxed_slice(),
        );
        let max_plan = build_prepared_plan(
            &max_request,
            &game_data,
            constraints,
            Arc::clone(&weapons),
            true,
            &mut || true,
        )
        .unwrap();
        let mut dropped = false;
        for level in levels {
            let mut level_request = request.clone();
            level_request.character_level = level;
            let constraints = build_combat_constraints(&level_request, &game_data).unwrap();
            let built = build_prepared_plan(
                &level_request,
                &game_data,
                constraints,
                Arc::clone(&weapons),
                true,
                &mut || true,
            )
            .unwrap();
            let derived =
                level_plan_from(&max_plan, &level_request, constraints, &mut || true).unwrap();
            dropped |= built.groups.len() < max_plan.groups.len();
            let semantic_groups = |plan: &PreparedSearchPlan<'_>| {
                plan.groups
                    .iter()
                    .map(|g| (g.prepared_idx, g.search, plan.group_aow_indices(g).to_vec()))
                    .collect::<Vec<_>>()
            };
            assert_eq!(semantic_groups(&derived), semantic_groups(&built));
            let unit_set = |units: &[SearchWorkUnit]| {
                let mut set = units
                    .iter()
                    .map(|u| (u.group_idx, u.aow_start, u.aow_end, u.candidate_count))
                    .collect::<Vec<_>>();
                set.sort_unstable();
                set
            };
            assert_eq!(
                unit_set(&derived.fine_work_units),
                unit_set(&built.fine_work_units)
            );
            assert_eq!(
                unit_set(&derived.serial_work_units),
                unit_set(&built.serial_work_units)
            );
            assert_eq!(
                format!("{:?}", derived.estimate),
                format!("{:?}", built.estimate)
            );
        }
        assert!(dropped, "fixture should drop weapons at its lowest level");
    }
}

#[test]
fn skill_level_ranges_match_independent_searches() {
    let game_data = load_data();
    let mut request = base_request();
    request.character_level = 80;
    request.weapon_name = None;
    request.affinity = None;
    request.weapon_type_key = Some("katana".to_string());
    request.top_k = 3;
    let levels = [110, 80, 81, 95, 80];
    for threads in [1, rayon::current_num_threads()] {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| {
                for objective in [
                    OptimizeObjective::AowFirstHit,
                    OptimizeObjective::AowFullSequence,
                ] {
                    for grouping in [ResultGrouping::Weapon, ResultGrouping::Loadout] {
                        let mut request = request.clone();
                        request.objective = objective;
                        request.result_grouping = grouping;
                        assert_level_range_matches_independent_searches(
                            &request, &levels, &game_data,
                        );
                    }
                }
            });
    }
    let mut constrained = request.clone();
    constrained.objective = OptimizeObjective::AowFirstHit;
    constrained.two_handing = true;
    constrained.min_combat_stats[STAT_ARC] = 25;
    constrained.locked_combat_stats[STAT_FAI] = Some(10);
    assert_level_range_matches_independent_searches(&constrained, &[80, 82, 120], &game_data);

    // Floors the lowest level cannot afford fail there, as its own search does, although
    // the highest level is solved first.
    let mut floors = request.clone();
    floors.min_combat_stats[STAT_STR] = 60;
    floors.character_level = 9;
    let mut lowest = floors.clone();
    lowest.character_level = 40;
    let expected = optimize(&lowest, &game_data).unwrap_err();
    let error =
        optimize_level_range_with_progress(&floors, &[40, 200], &game_data, |_| true, || true)
            .unwrap_err();
    assert_eq!(error, expected);
}

#[test]
fn cached_primary_preparation_remains_cancellable() {
    let data = load_data();
    let mut request = base_request();
    request.character_level = 80;
    request.affinity = Some("Blood".to_string());
    request.aow_name = Some("Seppuku".to_string());
    request.exact_upgrade = true;
    request.top_k = 1;
    let plan = prepare_search(&request, &data).unwrap();
    let reuse = DpReuse::from_plan(&plan);
    optimize_prepared(&plan, 1, &|| true, |_| {}, Some(&reuse)).unwrap();
    assert!(!locked(&reuse.primary_prep).unwrap().is_empty());
    let group = &plan.groups[0];
    let prepared = &plan.weapons[group.prepared_idx];
    let aow_idx = plan.group_aow_indices(group)[0];
    // Enter the populated cache, then cancel at the first winner/tie scan poll.
    let polls = Cell::new(0);
    let mut progress = SerialSearchProgress::new(
        0,
        1,
        |_| {},
        || {
            polls.set(polls.get() + 1);
            polls.get() < 2
        },
    );
    let error = prepare_primary_allocations(
        &group.search,
        &group.search,
        &request,
        prepared,
        &prepared.aow_choices[aow_idx as usize],
        prepared.upgrades[0],
        &data,
        &mut progress,
        group.prepared_idx,
        primary_effect_key(&prepared.aow_choices[aow_idx as usize]),
        Some(&reuse),
    )
    .unwrap_err();
    assert_eq!(error, SearchError::Cancelled);
}

#[test]
fn level_range_rejects_the_same_invalid_profile_requests_as_single_search() {
    for data in [load_data(), load_convergence_data()] {
        let mut valid = base_request();
        valid.standard_max_upgrade = data.rules.standard_max_upgrade;
        valid.somber_max_upgrade = data.rules.somber_max_upgrade;
        let mut invalid = Vec::new();
        for objective in [
            OptimizeObjective::AowFirstHit,
            OptimizeObjective::AowFullSequence,
        ] {
            if !data.capabilities.aow_damage {
                let mut request = valid.clone();
                request.objective = objective;
                invalid.push(request);
            }
        }
        let mut request = valid.clone();
        request.standard_max_upgrade += 1;
        invalid.push(request);
        let mut request = valid.clone();
        request.somber_max_upgrade += 1;
        invalid.push(request);
        let mut request = valid.clone();
        request.scadutree_level = 21;
        invalid.push(request);
        if !data.rules.scadutree_scaling {
            let mut request = valid.clone();
            request.dlc_scaling = true;
            invalid.push(request);
        }
        for mut request in invalid {
            for top_k in [0, 1] {
                request.top_k = top_k;
                let expected = optimize(&request, &data).unwrap_err();
                let actual = optimize_level_range_with_progress(
                    &request,
                    &[request.character_level],
                    &data,
                    |_| true,
                    || true,
                )
                .unwrap_err();
                assert_eq!(actual, expected);
            }
        }
        valid.top_k = 0;
        let invalid_level = if data.capabilities.class_budget {
            714
        } else {
            793
        };
        let mut independent = valid.clone();
        independent.character_level = invalid_level;
        assert_eq!(
            optimize_level_range_with_progress(&valid, &[invalid_level], &data, |_| true, || true)
                .unwrap_err(),
            optimize(&independent, &data).unwrap_err(),
        );
    }
}

#[test]
fn level_ranges_stop_siblings_after_a_genuine_error() {
    let game_data = load_data();
    let mut failing = base_request();
    failing.scadutree_level = 21;
    let mut long = base_request();
    long.top_k = 1;
    let levels: Vec<u16> = (9..=200).collect();
    // Rayon starts the first request on the calling thread, so it fails before the long
    // range can finish its 192 levels.
    let results = optimize_level_ranges_with_progress(
        &[failing.clone(), long],
        &levels,
        &game_data,
        |_, _| true,
        || true,
    );
    assert_eq!(
        results[0].as_ref().unwrap_err(),
        &optimize(&failing, &game_data).unwrap_err()
    );
    assert_eq!(results[1].as_ref().unwrap_err(), &SearchError::Cancelled);
}

#[test]
fn level_range_honors_cancellation_before_preparation() {
    let game_data = load_data();
    let error = optimize_level_range_with_progress(
        &base_request(),
        &[9, 10],
        &game_data,
        |_| true,
        || false,
    )
    .expect_err("cancelled range must fail closed");
    assert_eq!(error, SearchError::Cancelled);
}

#[test]
fn reusable_loadout_evaluator_matches_independent_exact_search() {
    let game_data = load_data();
    let mut template = base_request();
    template.character_level = 12;
    template.exact_upgrade = true;
    template.top_k = 1;
    let evaluator = prepare_loadout_evaluator_with_cancel(&template, &game_data, || true)
        .expect("loadout preparation succeeds");

    let mut exact = template.clone();
    exact.locked_combat_stats = [Some(12), Some(18), Some(9), Some(8), Some(8)];
    let reused = evaluator
        .evaluate_with_cancel(&exact, || true)
        .expect("reused evaluation succeeds");
    let independent = optimize(&exact, &game_data).expect("independent evaluation succeeds");

    assert_eq!(
        format!("{reused:?}"),
        format!("{independent:?}"),
        "prepared fixed-lock result fingerprint must match independent search"
    );
}

#[test]
fn reusable_evaluators_keep_weapons_for_later_stat_budgets() {
    let data = load_data();
    let mut template = base_request();
    template.class_name = "Wretch".into();
    template.character_level = 1;
    template.current_stats = data.class_by_name("Wretch").unwrap().base_stats;
    template.weapon_name = Some("Starscourge Greatsword".into());
    template.affinity = Some("Standard".into());
    template.standard_max_upgrade = 0;
    template.somber_max_upgrade = 0;
    template.exact_upgrade = true;
    template.top_k = 1;
    let evaluator = prepare_loadout_evaluator_with_cancel(&template, &data, || true).unwrap();

    let mut later = template.clone();
    later.character_level = 36;
    later.locked_combat_stats = [Some(38), Some(12), Some(15), Some(10), Some(10)];
    let expected = optimize(&later, &data).unwrap();
    assert_eq!(expected.len(), 1);
    let locked = evaluator.evaluate_with_cancel(&later, || true);
    let frontier = evaluator
        .evaluate_ar_bleed_frontier_with_cancel(&later, || true)
        .map(|points| points.into_iter().map(|point| point.result).collect());
    let mut unlocked = later.clone();
    unlocked.locked_combat_stats = [None; COMBAT_STAT_COUNT];
    let unlocked = evaluator.evaluate_with_cancel(&unlocked, || true);

    template.exact_upgrade = false;
    later.exact_upgrade = false;
    let series = prepare_upgrade_series_evaluator_with_cancel(&template, &data, || true).unwrap();
    let series = series.evaluate_with_cancel(&later, 0, || true);
    let evaluations = [locked, frontier, unlocked, series];
    assert_eq!(
        evaluations
            .iter()
            .map(|result| result.as_ref().ok().map(Vec::len))
            .collect::<Vec<_>>(),
        [Some(1); 4],
        "locked, frontier, unlocked, and upgrade-series evaluations must retain the loadout"
    );
    for actual in evaluations {
        assert_eq!(format!("{:?}", actual.unwrap()), format!("{expected:?}"));
    }
}

#[test]
fn reusable_loadout_evaluator_cancels_an_empty_fully_locked_search() {
    let data = load_data();
    let mut request = base_request();
    request.weapon_name = Some("Starscourge Greatsword".into());
    request.affinity = Some("Standard".into());
    request.exact_upgrade = true;
    request.somber_filter = SomberFilter::StandardOnly;
    request.top_k = 1;
    request.locked_combat_stats = request.current_stats.combat_array().map(Some);
    let evaluator = prepare_loadout_evaluator_with_cancel(&request, &data, || true).unwrap();
    let error = evaluator
        .evaluate_with_cancel(&request, || false)
        .unwrap_err();
    assert_eq!(error, SearchError::Cancelled);
}

#[test]
fn reusable_loadout_evaluator_matches_invalid_budget_and_requirement_results() {
    let game_data = load_data();

    let mut template = base_request();
    template.exact_upgrade = true;
    template.top_k = 1;
    let evaluator = prepare_loadout_evaluator_with_cancel(&template, &game_data, || true)
        .expect("loadout preparation succeeds");

    let mut insufficient_budget = template.clone();
    insufficient_budget.character_level = 10;
    insufficient_budget.locked_combat_stats = [Some(12), Some(15), Some(9), Some(8), Some(8)];
    let expected_error = optimize(&insufficient_budget, &game_data)
        .expect_err("independent search must reject unallocatable locked budget");
    let actual_error = evaluator
        .evaluate_with_cancel(&insufficient_budget, || true)
        .expect_err("prepared evaluator must reject unallocatable locked budget");
    assert_eq!(actual_error, expected_error);

    let mut requirement = base_request();
    requirement.class_name = "Wretch".to_string();
    requirement.weapon_name = Some("Starscourge Greatsword".to_string());
    requirement.affinity = Some("Standard".to_string());
    requirement.character_level = 24;
    requirement.current_stats = Stats {
        vig: 10,
        mnd: 10,
        end: 10,
        str: 26,
        dex: 12,
        int: 15,
        fai: 10,
        arc: 10,
    };
    requirement.standard_max_upgrade = 10;
    requirement.somber_max_upgrade = 10;
    requirement.exact_upgrade = true;
    requirement.locked_combat_stats = [Some(26), Some(12), Some(15), Some(10), Some(10)];
    requirement.two_handing = true;
    requirement.top_k = 1;

    let requirement_evaluator =
        prepare_loadout_evaluator_with_cancel(&requirement, &game_data, || true)
            .expect("requirement loadout preparation succeeds");
    let expected = optimize(&requirement, &game_data).expect("independent requirement search");
    let actual = requirement_evaluator
        .evaluate_with_cancel(&requirement, || true)
        .expect("prepared requirement evaluation");
    assert!(
        expected.is_empty(),
        "fixture must fail the weapon requirement"
    );
    assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
}

#[test]
fn ar_bleed_frontier_matches_repeated_locked_arc_solves_and_preserves_ties() {
    let mut game_data = load_data();
    let weapon = game_data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Uchigatana" && weapon.affinity == "Blood")
        .expect("blood Uchigatana")
        .clone();
    for curve_id in [weapon.damage_curve_ids[0], weapon.status_curve_ids.blood] {
        let curve = game_data.calc_curve_mut(curve_id).expect("curve exists");
        curve[8] = Some(1.0);
        curve[9] = Some(4.0);
        curve[10] = Some(2.0);
    }

    let mut request = base_request();
    request.character_level = 96;
    request.current_stats.dex = 99;
    request.weapon_name = Some("Uchigatana".to_string());
    request.affinity = Some("Blood".to_string());
    request.aow_name = Some("Seppuku".to_string());
    request.standard_max_upgrade = 0;
    request.somber_max_upgrade = 0;
    request.exact_upgrade = true;
    request.min_combat_stats = [12, 16, 9, 8, 8];
    request.min_combat_stats[STAT_DEX] = 99;
    request.locked_combat_stats[STAT_STR] = Some(12);
    request.locked_combat_stats[STAT_INT] = Some(9);
    request.two_handing = true;
    request.top_k = 1;

    let evaluator = prepare_loadout_evaluator_with_cancel(&request, &game_data, || true)
        .expect("frontier evaluator preparation succeeds");
    let frontier = evaluator
        .evaluate_ar_bleed_frontier_with_cancel(&request, || true)
        .expect("frontier evaluation succeeds");
    assert!(!frontier.is_empty());
    assert!(frontier.windows(2).all(|pair| {
        pair[0].result.bleed_buildup <= pair[1].result.bleed_buildup
            && pair[0].result.ar.total() >= pair[1].result.ar.total()
    }));

    let constraints = build_combat_constraints(&request, &game_data).expect("frontier constraints");
    for point in &frontier {
        let mut locked = request.clone();
        locked.locked_combat_stats[STAT_ARC] = Some(point.result.stats.arc);
        let expected = optimize(&locked, &game_data)
            .expect("locked ARC solve")
            .into_iter()
            .next()
            .expect("locked ARC result");
        assert_eq!(point.result.exact_key, expected.exact_key);
        assert_eq!(point.result.weapon_id, expected.weapon_id);
        assert_eq!(point.result.aow_id, expected.aow_id);
    }
    assert!(frontier.iter().all(|point| {
        point.result.stats.arc >= constraints.mins[STAT_ARC]
            && point.result.stats.arc <= constraints.maxs[STAT_ARC]
    }));
}

#[test]
fn ar_bleed_frontier_matches_complete_all_five_stat_enumeration() {
    let mut data = load_data();
    for (affinity, skill, flat_curves) in [
        ("Blood", "Seppuku", false),
        ("Occult", "Bloody Slash", false),
        ("Keen", "Unsheathe", false),
        ("Blood", "Seppuku", true),
    ] {
        let mut request = base_request();
        request.affinity = Some(affinity.into());
        request.aow_name = Some(skill.into());
        request.objective = OptimizeObjective::MaxAr;
        request.character_level = 14;
        request.exact_upgrade = true;
        request.two_handing = true;
        request.top_k = 1;
        request.min_combat_stats[STAT_DEX] = 16;
        request.locked_combat_stats[STAT_INT] = Some(9);
        if flat_curves {
            // AR plateaus force secondary skill metrics and canonical stat ties;
            // the bleed curve remains free to vary independently.
            let weapon = data
                .weapons
                .iter()
                .find(|w| w.name == "Uchigatana" && w.affinity == affinity)
                .unwrap();
            for id in weapon.damage_curve_ids {
                if let Some(curve) = data.calc_curve_mut(id) {
                    for value in curve.iter_mut().flatten() {
                        *value = 1.0;
                    }
                }
            }
        }
        let evaluator = prepare_loadout_evaluator_with_cancel(&request, &data, || true).unwrap();
        let plan = prepare_search(&request, &data).unwrap();
        let search = &plan.groups[0].search;
        let upgrade = evaluator.weapons[0].upgrades[0];
        let all = all_five_allocations(search.mins, search.maxs, search.remaining_free)
            .into_iter()
            .map(|combat| {
                evaluate_fixed_loadout_upgrade(
                    &request,
                    &data,
                    &evaluator.weapons,
                    upgrade,
                    stats_with_combat(request.current_stats, combat),
                    &mut || true,
                )
                .unwrap()
                .unwrap()
            })
            .collect::<Vec<_>>();
        let mut expected = all
            .iter()
            .filter(|candidate| {
                !all.iter().any(|other| {
                    let a = &candidate.exact_key;
                    let b = &other.exact_key;
                    b.ar_total >= a.ar_total
                        && b.bleed >= a.bleed
                        && (b.ar_total > a.ar_total
                            || b.bleed > a.bleed
                            || better_result(other, candidate))
                })
            })
            .collect::<Vec<_>>();
        expected.sort_by(|a, b| b.exact_key.ar_total.cmp(&a.exact_key.ar_total));
        let actual = evaluator
            .evaluate_ar_bleed_frontier_with_cancel(&request, || true)
            .unwrap();
        assert_eq!(
            format!("{:?}", actual.iter().map(|p| &p.result).collect::<Vec<_>>()),
            format!("{expected:?}"),
            "{affinity} / {skill} plateau={flat_curves}"
        );
    }
}

#[test]
fn ar_bleed_frontier_honors_cancellation() {
    let game_data = load_data();
    let mut request = base_request();
    request.exact_upgrade = true;
    request.character_level = 80;
    request.affinity = Some("Blood".into());
    request.aow_name = Some("Seppuku".into());
    let evaluator = prepare_loadout_evaluator_with_cancel(&request, &game_data, || true)
        .expect("frontier evaluator preparation succeeds");
    assert_eq!(
        evaluator
            .evaluate_ar_bleed_frontier_with_cancel(&request, || false)
            .expect_err("cancelled frontier must fail closed"),
        SearchError::Cancelled
    );
    let polls = AtomicU64::new(0);
    assert_eq!(
        evaluator
            .evaluate_ar_bleed_frontier_with_cancel(&request, || {
                polls.fetch_add(1, Ordering::Relaxed) < 19
            })
            .expect_err("cancellation during calculation must discard the frontier"),
        SearchError::Cancelled
    );
}

#[test]
fn arc_frontier_reuse_matches_every_independently_enumerated_winner() {
    for threads in [1, rayon::current_num_threads()] {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| {
                for mut data in [load_data(), load_convergence_data()] {
                    let cases = if data.profile_id == "vanilla" {
                        vec![
                            ("Blood", Some("Seppuku")),
                            ("Occult", Some("Bloody Slash")),
                            ("Keen", Some("Unsheathe")),
                        ]
                    } else {
                        vec![("Standard", None)]
                    };
                    for (affinity, skill) in cases {
                        for plateau in [false, true] {
                            let mut request = base_request();
                            request.affinity = Some(affinity.into());
                            request.aow_name = skill.map(str::to_string);
                            request.exact_upgrade = true;
                            request.standard_max_upgrade = data.rules.standard_max_upgrade;
                            request.somber_max_upgrade = data.rules.somber_max_upgrade;
                            request.character_level = 14;
                            request.min_combat_stats[STAT_DEX] = 16;
                            request.locked_combat_stats[STAT_INT] = Some(9);
                            request.two_handing = true;
                            request.result_grouping = ResultGrouping::Loadout;
                            request.top_k = 1;
                            use_profile_class(&mut request, &data);
                            if plateau {
                                let ids = data
                                    .weapons
                                    .iter()
                                    .find(|w| w.name == "Uchigatana" && w.affinity == affinity)
                                    .unwrap()
                                    .damage_curve_ids;
                                for id in ids {
                                    if let Some(curve) = data.calc_curve_mut(id) {
                                        for value in curve.iter_mut().flatten() {
                                            *value = 1.0;
                                        }
                                    }
                                }
                            }
                            let mut evaluator =
                                prepare_loadout_evaluator_with_cancel(&request, &data, || true)
                                    .unwrap();
                            if skill.is_none() {
                                let mut weapons = evaluator.weapons.to_vec();
                                weapons[0]
                                    .aow_choices
                                    .retain(|c| c.no_applied_ash || c.skill_name.is_none());
                                evaluator.weapons = Arc::from(weapons);
                            }
                            let constraints = build_combat_constraints(&request, &data).unwrap();
                            let mut expected = std::collections::BTreeMap::new();
                            for combat in all_five_allocations(
                                constraints.mins,
                                constraints.maxs,
                                constraints.remaining_free,
                            ) {
                                if let Some(row) = evaluate_fixed_loadout_upgrade(
                                    &request,
                                    &data,
                                    &evaluator.weapons,
                                    evaluator.weapons[0].upgrades[0],
                                    stats_with_combat(request.current_stats, combat),
                                    &mut || true,
                                )
                                .unwrap()
                                {
                                    let best = expected
                                        .entry(combat[STAT_ARC])
                                        .or_insert_with(|| row.clone());
                                    if better_result(&row, best) {
                                        *best = row;
                                    }
                                }
                            }
                            let actual =
                                ar_bleed_candidates_with_reuse(&evaluator, &request, &mut || true)
                                    .unwrap()
                                    .expect("additive fixture reuses DP");
                            assert!(!expected.is_empty());
                            assert_eq!(
                                format!("{actual:?}"),
                                format!("{:?}", expected.into_values().collect::<Vec<_>>()),
                                "{} {affinity} {skill:?} plateau={plateau} threads={threads}",
                                data.profile_id
                            );
                        }
                    }
                }
            });
    }
}

#[test]
fn coupled_route_allocation_matches_enumerating_every_stat() {
    let data = load_data();
    let mut compared = 0;
    let mut saw_coupled_and_separable = false;
    for affinity in [
        "Standard", "Heavy", "Keen", "Quality", "Poison", "Blood", "Occult",
    ] {
        for (level, two_handing) in [(15, false), (22, true)] {
            for objective in [
                OptimizeObjective::MaxAr,
                OptimizeObjective::BleedThenAr,
                OptimizeObjective::AowFirstHit,
                OptimizeObjective::AowFullSequence,
            ] {
                let mut request = base_request();
                request.character_level = level;
                request.two_handing = two_handing;
                request.weapon_name = Some("Caestus".into());
                request.affinity = Some(affinity.into());
                request.aow_name = Some("Lifesteal Fist".into());
                request.objective = objective;
                request.exact_upgrade = true;
                let plan = prepare_search(&request, &data).unwrap();
                for group in &plan.groups {
                    let prepared = &plan.weapons[group.prepared_idx];
                    let search = &group.search;
                    let index = data.search_index();
                    for &aow_idx in plan.group_aow_indices(group) {
                        let choice = &prepared.aow_choices[aow_idx as usize];
                        let two_handed = weapon_uses_two_handing(&request, prepared.weapon);
                        let routes = handled_route_set(choice, index, &data, two_handed)
                            .unwrap()
                            .unwrap();
                        for route in routes
                            .iter()
                            .filter(|route| !route.is_additive(routes.source_rows, &data))
                        {
                            let route_ref = routes.view(route);
                            let coupled = route_ref.coupled_stats(&data, search.active);
                            saw_coupled_and_separable |= coupled.iter().filter(|&&c| c).count() > 1
                                && (0..COMBAT_STAT_COUNT).any(|s| search.active[s] && !coupled[s]);
                            for &upgrade in &prepared.upgrades {
                                let mut progress = SerialSearchProgress::new(0, 0, |_| {}, || true);
                                let fast = coupled_route_allocation(
                                    search,
                                    &request,
                                    prepared,
                                    choice,
                                    upgrade,
                                    route_ref,
                                    &data,
                                    &mut progress,
                                )
                                .unwrap();
                                let mut reference: Option<ObjectiveAllocation> = None;
                                let mut combat = search.mins;
                                search.visit(&mut combat, |combat| {
                                    let candidate = evaluate_objective_allocation(
                                        *combat,
                                        &request,
                                        prepared,
                                        choice,
                                        upgrade,
                                        Some(route_ref),
                                        &data,
                                    )
                                    .unwrap();
                                    if reference.as_ref().is_none_or(|current| {
                                        better_objective_allocation(&candidate, current)
                                    }) {
                                        reference = Some(candidate);
                                    }
                                    true
                                });
                                assert_eq!(
                                    format!("{fast:?}"),
                                    format!("{:?}", reference.unwrap()),
                                    "{affinity} L{level} {objective:?} {}",
                                    route.route_id
                                );
                                compared += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(compared > 0);
    assert!(saw_coupled_and_separable);
}

#[test]
fn arc_frontier_reuse_preserves_non_additive_fallback_and_cancellation() {
    let data = load_data();
    let mut request = base_request();
    request.character_level = 12;
    request.affinity = Some("Blood".into());
    request.aow_name = Some("Seppuku".into());
    request.exact_upgrade = true;
    request.result_grouping = ResultGrouping::Loadout;
    request.top_k = 1;
    let evaluator = prepare_loadout_evaluator_with_cancel(&request, &data, || true).unwrap();
    let mut polls = 0;
    ar_bleed_candidates_with_reuse(&evaluator, &request, &mut || {
        polls += 1;
        true
    })
    .unwrap()
    .unwrap();
    for stop in 1..=polls {
        let mut seen = 0;
        assert_eq!(
            ar_bleed_candidates_with_reuse(&evaluator, &request, &mut || {
                seen += 1;
                seen < stop
            })
            .unwrap_err(),
            SearchError::Cancelled,
            "checkpoint {stop}/{polls}"
        );
    }
    request.weapon_name = Some("Caestus".into());
    request.aow_name = Some("Lifesteal Fist".into());
    let evaluator = prepare_loadout_evaluator_with_cancel(&request, &data, || true).unwrap();
    let index = data.search_index();
    let routes = handled_route_set(
        &evaluator.weapons[0].aow_choices[0],
        index,
        &data,
        weapon_uses_two_handing(&request, evaluator.weapons[0].weapon),
    )
    .unwrap()
    .unwrap();
    assert!(
        routes
            .iter()
            .any(|r| !r.is_additive(routes.source_rows, &data))
    );
    assert!(
        ar_bleed_candidates_with_reuse(&evaluator, &request, &mut || true)
            .unwrap()
            .is_none()
    );
}

fn independent_arc_winners(
    evaluator: &PreparedLoadoutEvaluator<'_>,
    request: &OptimizeRequest,
) -> Vec<OptimizeResult> {
    let constraints = build_combat_constraints(request, evaluator.data).unwrap();
    let other_capacity: u16 = (0..COMBAT_STAT_COUNT)
        .filter(|&s| s != STAT_ARC)
        .map(|s| u16::from(constraints.maxs[s] - constraints.mins[s]))
        .sum();
    let mut rows = Vec::new();
    for spent in constraints.remaining_free.saturating_sub(other_capacity)
        ..=constraints.remaining_free.min(u16::from(
            constraints.maxs[STAT_ARC] - constraints.mins[STAT_ARC],
        ))
    {
        let mut locked = request.clone();
        locked.locked_combat_stats[STAT_ARC] = Some(constraints.mins[STAT_ARC] + spent as u8);
        rows.extend(evaluator.evaluate_with_cancel(&locked, || true).unwrap());
    }
    rows
}

#[test]
fn arc_frontier_reuse_matches_locked_solves_at_caps_and_large_budgets() {
    let mut data = load_data();
    let weapon = data
        .weapons
        .iter()
        .find(|w| w.name == "Uchigatana" && w.affinity == "Blood")
        .unwrap()
        .clone();
    for curve_id in [weapon.damage_curve_ids[0], weapon.status_curve_ids.blood] {
        let curve = data.calc_curve_mut(curve_id).unwrap();
        curve[8] = Some(1.0);
        curve[9] = Some(4.0);
        curve[10] = Some(2.0);
    }
    for (budget, dex, arc_lock) in [
        (0, 15, None),
        (3, 99, None),
        (150, 15, None),
        (10, 15, Some(10)),
    ] {
        let mut request = base_request();
        request.current_stats.dex = dex;
        request.character_level = 9 + request.current_stats.sum_all_8() - 88 + budget;
        request.affinity = Some("Blood".into());
        request.aow_name = Some("Seppuku".into());
        request.exact_upgrade = true;
        request.locked_combat_stats = [Some(12), None, Some(9), Some(8), arc_lock];
        request.result_grouping = ResultGrouping::Loadout;
        request.top_k = 1;
        let evaluator = prepare_loadout_evaluator_with_cancel(&request, &data, || true).unwrap();
        let actual = ar_bleed_candidates_with_reuse(&evaluator, &request, &mut || true)
            .unwrap()
            .unwrap();
        assert_eq!(
            format!("{actual:?}"),
            format!("{:?}", independent_arc_winners(&evaluator, &request)),
            "budget={budget} dex={dex} arc={arc_lock:?}"
        );
        let constraints = build_combat_constraints(&request, &data).unwrap();
        let mut enumerated = std::collections::BTreeMap::new();
        for combat in all_five_allocations(
            constraints.mins,
            constraints.maxs,
            constraints.remaining_free,
        ) {
            let row = evaluate_fixed_loadout_upgrade(
                &request,
                &data,
                &evaluator.weapons,
                evaluator.weapons[0].upgrades[0],
                stats_with_combat(request.current_stats, combat),
                &mut || true,
            )
            .unwrap()
            .unwrap();
            let best = enumerated
                .entry(combat[STAT_ARC])
                .or_insert_with(|| row.clone());
            if better_result(&row, best) {
                *best = row;
            }
        }
        assert_eq!(
            format!("{actual:?}"),
            format!("{:?}", enumerated.into_values().collect::<Vec<_>>())
        );
    }
    data.weapons
        .iter_mut()
        .find(|w| w.name == "Uchigatana" && w.affinity == "Blood")
        .unwrap()
        .requirements[STAT_ARC] = 10;
    let mut request = base_request();
    request.character_level = 14;
    request.affinity = Some("Blood".into());
    request.aow_name = Some("Seppuku".into());
    request.exact_upgrade = true;
    request.result_grouping = ResultGrouping::Loadout;
    request.top_k = 1;
    let evaluator = prepare_loadout_evaluator_with_cancel(&request, &data, || true).unwrap();
    let rows = ar_bleed_candidates_with_reuse(&evaluator, &request, &mut || true)
        .unwrap()
        .unwrap();
    assert!(rows.iter().all(|row| row.stats.arc >= 10));
    assert_eq!(
        format!("{rows:?}"),
        format!("{:?}", independent_arc_winners(&evaluator, &request))
    );
    request.character_level = 9;
    assert!(
        ar_bleed_candidates_with_reuse(&evaluator, &request, &mut || true)
            .unwrap()
            .unwrap()
            .is_empty()
    );
    assert!(
        evaluator
            .evaluate_with_cancel(&request, || true)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn ar_bleed_frontier_loss_basis_points_round_up_at_exact_boundaries() {
    let max_ar = ExactRational::new(
        num_bigint::BigInt::from(100_u8),
        num_bigint::BigInt::from(1_u8),
    );
    let zero = ExactRational::zero();
    let half_basis_point = ExactRational::new(
        num_bigint::BigInt::from(1_u8),
        num_bigint::BigInt::from(200_u16),
    );
    let ninety_nine_percent = ExactRational::new(
        num_bigint::BigInt::from(99_u8),
        num_bigint::BigInt::from(1_u8),
    );
    let just_over_ninety_nine_percent = ExactRational::new(
        num_bigint::BigInt::from(9_901_u16),
        num_bigint::BigInt::from(100_u8),
    );

    assert_eq!(minimum_ar_loss_bps(&zero, &max_ar).unwrap(), 0);
    assert_eq!(minimum_ar_loss_bps(&half_basis_point, &max_ar).unwrap(), 1);
    assert_eq!(
        minimum_ar_loss_bps(&ninety_nine_percent, &max_ar).unwrap(),
        9_900
    );
    assert_eq!(
        minimum_ar_loss_bps(&just_over_ninety_nine_percent, &max_ar).unwrap(),
        9_901
    );
    assert_eq!(minimum_ar_loss_bps(&zero, &zero).unwrap(), 0);
}

#[test]
fn reusable_loadout_evaluator_rejects_loadout_drift() {
    let game_data = load_data();
    let mut template = base_request();
    template.exact_upgrade = true;
    let evaluator = prepare_loadout_evaluator_with_cancel(&template, &game_data, || true)
        .expect("loadout preparation succeeds");
    let mut changed = template;
    changed.affinity = Some("Heavy".to_string());

    assert_eq!(
        evaluator
            .evaluate_with_cancel(&changed, || true)
            .expect_err("loadout drift must fail"),
        SearchError::from("request does not match the prepared loadout evaluator")
    );
}

#[test]
fn reusable_evaluators_reject_invalid_profile_levels_like_independent_searches() {
    for (game_data, max_level) in [(load_data(), 713_u16), (load_convergence_data(), 8 * 99)] {
        let mut loadout_request = base_request();
        loadout_request.standard_max_upgrade = game_data.rules.standard_max_upgrade;
        loadout_request.somber_max_upgrade = game_data.rules.somber_max_upgrade;
        loadout_request.exact_upgrade = true;
        use_profile_class(&mut loadout_request, &game_data);
        let profile_level = loadout_request.character_level;
        loadout_request.character_level = max_level + 1;
        let expected = optimize(&loadout_request, &game_data)
            .expect_err("independent loadout evaluation must reject the profile level");
        {
            let mut preparation_request = loadout_request.clone();
            preparation_request.character_level = profile_level;
            let evaluator =
                prepare_loadout_evaluator_with_cancel(&preparation_request, &game_data, || true)
                    .expect("loadout preparation succeeds at the profile level");
            assert_eq!(
                evaluator
                    .evaluate_with_cancel(&loadout_request, || true)
                    .expect_err("reused loadout evaluation must reject the profile level"),
                expected
            );
        }

        let mut series_request = base_request();
        series_request.standard_max_upgrade = game_data.rules.standard_max_upgrade;
        series_request.somber_max_upgrade = game_data.rules.somber_max_upgrade;
        use_profile_class(&mut series_request, &game_data);
        let profile_level = series_request.character_level;
        series_request.character_level = max_level + 1;
        let stats = series_request.current_stats;
        lock_request_to_combat_stats(&mut series_request, stats);
        let expected = optimize(&series_request, &game_data)
            .expect_err("independent upgrade evaluation must reject the profile level");
        {
            let mut preparation_request = series_request.clone();
            preparation_request.character_level = profile_level;
            let evaluator = prepare_upgrade_series_evaluator_with_cancel(
                &preparation_request,
                &game_data,
                || true,
            )
            .expect("upgrade-series preparation succeeds at the profile level");
            assert_eq!(
                evaluator
                    .evaluate_with_cancel(&series_request, 15, || true)
                    .expect_err("reused upgrade evaluation must reject the profile level"),
                expected
            );
        }
    }
}

fn lock_request_to_combat_stats(request: &mut OptimizeRequest, stats: Stats) {
    request.min_combat_stats = [0; COMBAT_STAT_COUNT];
    request.locked_combat_stats = stats.combat_array().map(Some);
}

fn assert_upgrade_series_matches_independent_searches(
    request: &OptimizeRequest,
    game_data: &GameData,
    expected_upgrades: &[u8],
) {
    let evaluator = prepare_upgrade_series_evaluator_with_cancel(request, game_data, || true)
        .expect("upgrade-series preparation succeeds");
    let rows = evaluator
        .evaluate_with_cancel(request, 25, || true)
        .expect("upgrade-series evaluation succeeds");
    assert_eq!(
        rows.iter().map(|row| row.upgrade).collect::<Vec<_>>(),
        expected_upgrades
    );
    for row in rows {
        let mut independent_request = request.clone();
        independent_request.exact_upgrade = true;
        if row.is_somber {
            independent_request.somber_max_upgrade = row.upgrade;
        } else {
            independent_request.standard_max_upgrade = row.upgrade;
        }
        let expected = optimize(&independent_request, game_data)
            .expect("independent upgrade succeeds")
            .pop()
            .expect("independent upgrade returns a row");
        assert_eq!(row.weapon_id, expected.weapon_id);
        assert_eq!(row.aow_id, expected.aow_id);
        assert_eq!(row.upgrade, expected.upgrade);
        assert_eq!(row.stats, expected.stats);
        assert_eq!(row.exact_key, expected.exact_key);
        assert!((row.score - expected.score).abs() < 0.001);
        assert!((row.ar.total() - expected.ar.total()).abs() < 0.001);
    }
}

#[test]
fn direct_standard_upgrade_series_matches_independent_searches() {
    let game_data = load_data();
    let mut request = base_request();
    request.exact_upgrade = false;
    request.top_k = 1;
    let stats = request.current_stats;
    lock_request_to_combat_stats(&mut request, stats);
    assert_upgrade_series_matches_independent_searches(
        &request,
        &game_data,
        &(0_u8..=25).collect::<Vec<_>>(),
    );
}

#[test]
fn direct_upgrade_series_preserves_sparse_reinforcement_levels() {
    let mut game_data = load_data();
    let mut request = base_request();
    request.exact_upgrade = false;
    request.top_k = 1;
    let stats = request.current_stats;
    lock_request_to_combat_stats(&mut request, stats);
    let reinforce_type = game_data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Uchigatana" && weapon.affinity == "Keen")
        .expect("test weapon exists")
        .reinforce_type;
    game_data.reinforce[usize::from(reinforce_type)][7] = None;
    let expected = (0_u8..=25)
        .filter(|upgrade| *upgrade != 7)
        .collect::<Vec<_>>();
    assert_upgrade_series_matches_independent_searches(&request, &game_data, &expected);
}

#[test]
fn direct_somber_native_skill_series_matches_independent_searches() {
    let game_data = load_data();
    let mut request = broad_request();
    request.weapon_name = Some("Bloodhound's Fang".to_string());
    request.affinity = Some("Standard".to_string());
    request.aow_name = Some("Bloodhound's Finesse".to_string());
    request.objective = OptimizeObjective::AowFullSequence;
    request.somber_max_upgrade = 10;
    request.exact_upgrade = true;
    request.top_k = 1;
    let solved = optimize(&request, &game_data)
        .expect("somber seed search succeeds")
        .pop()
        .expect("somber seed row exists");
    request.exact_upgrade = false;
    lock_request_to_combat_stats(&mut request, solved.stats);
    assert_upgrade_series_matches_independent_searches(
        &request,
        &game_data,
        &(0_u8..=10).collect::<Vec<_>>(),
    );
}

#[test]
fn direct_upgrade_series_honors_cancellation_and_rejects_identity_drift() {
    let game_data = load_data();
    let mut request = base_request();
    request.exact_upgrade = false;
    request.top_k = 1;
    let stats = request.current_stats;
    lock_request_to_combat_stats(&mut request, stats);
    let evaluator = prepare_upgrade_series_evaluator_with_cancel(&request, &game_data, || true)
        .expect("upgrade-series preparation succeeds");
    assert_eq!(
        evaluator
            .evaluate_with_cancel(&request, 25, || false)
            .expect_err("cancelled series must fail closed"),
        SearchError::Cancelled
    );

    let mut changed = request;
    changed.objective = OptimizeObjective::MaxPhysicalAr;
    assert_eq!(
        evaluator
            .evaluate_with_cancel(&changed, 25, || true)
            .expect_err("identity drift must fail closed"),
        SearchError::from("request does not match the prepared loadout evaluator")
    );
}

#[test]
fn distribution_counter_matches_brute_force_property_corpus() {
    fn brute(caps: &[u8], index: usize, remaining: u16) -> u64 {
        if index == caps.len() {
            return u64::from(remaining == 0);
        }
        (0..=u16::from(caps[index]).min(remaining))
            .map(|value| brute(caps, index + 1, remaining - value))
            .sum()
    }

    for seed in 0_u16..192 {
        let caps = [
            (seed % 7) as u8,
            (seed.wrapping_mul(3) % 8) as u8,
            (seed.wrapping_mul(5) % 6) as u8,
            (seed.wrapping_mul(7) % 5) as u8,
            (seed.wrapping_mul(11) % 4) as u8,
        ];
        let capacity = caps.iter().map(|value| u16::from(*value)).sum::<u16>();
        let remaining = if capacity == 0 {
            0
        } else {
            seed % (capacity + 1)
        };
        let actual = count_distributions(&caps, 0, remaining, &mut HashMap::new());
        assert_eq!(actual, brute(&caps, 0, remaining), "seed {seed}");
    }
}

#[test]
fn relevant_search_counts_and_visits_the_full_feasible_spend_range() {
    fn collect(
        mins: [u8; COMBAT_STAT_COUNT],
        maxs: [u8; COMBAT_STAT_COUNT],
        active: [bool; COMBAT_STAT_COUNT],
        remaining_free: u16,
    ) -> Vec<[u8; COMBAT_STAT_COUNT]> {
        let candidate_count = crate::optimizer::counting::count_relevant_distributions(
            &mins,
            &maxs,
            &active,
            remaining_free,
        );
        let search = RelevantStatSearch {
            mins,
            maxs,
            active,
            remaining_free,
            candidate_count,
        };
        let mut current = mins;
        let mut candidates = Vec::new();
        search.visit(&mut current, |combat| {
            candidates.push(*combat);
            true
        });
        assert_eq!(candidate_count, candidates.len() as u64);
        candidates
    }

    let mins = [10; COMBAT_STAT_COUNT];
    let mut active = [false; COMBAT_STAT_COUNT];
    active[STAT_STR] = true;

    let mut maxs = mins;
    maxs[STAT_STR] = 12;
    maxs[STAT_DEX] = 12;
    maxs[STAT_ARC] = 12;
    let candidates = collect(mins, maxs, active, 2);
    assert_eq!(candidates.len(), 3);
    assert_eq!(candidates[0], [10, 10, 10, 10, 12]);
    assert_eq!(candidates[1], [11, 10, 10, 10, 11]);
    assert_eq!(candidates[2], [12, 10, 10, 10, 10]);

    maxs[STAT_DEX] = 10;
    maxs[STAT_ARC] = 11;
    assert_eq!(collect(mins, maxs, active, 2).len(), 2);

    maxs[STAT_ARC] = 10;
    assert_eq!(collect(mins, maxs, active, 2).len(), 1);

    maxs[STAT_STR] = 10;
    maxs[STAT_ARC] = 12;
    assert_eq!(collect(mins, maxs, active, 2), [[10, 10, 10, 10, 12]]);
}

#[test]
fn inactive_fill_precedes_the_terminal_stat_vector_tie_break() {
    let mins = [10; COMBAT_STAT_COUNT];
    let mut maxs = mins;
    maxs[STAT_STR] = 12;
    maxs[STAT_ARC] = 12;
    let mut active = [false; COMBAT_STAT_COUNT];
    active[STAT_ARC] = true;
    let search = RelevantStatSearch {
        mins,
        maxs,
        active,
        remaining_free: 2,
        candidate_count: 3,
    };
    let mut inactive = ObjectiveAllocation {
        key: ObjectiveKey {
            score: model_coefficient(1.0).expect("finite test score"),
            ar_total: model_coefficient(1.0).expect("finite test AR"),
            ..Default::default()
        },
        ar: DamageBreakdown::default(),
        combat: mins,
        route_id: None,
    };
    fill_inactive_stats(&search, &mut inactive.combat, 2);
    let mut active = inactive.clone();
    active.combat = mins;
    active.combat[STAT_ARC] = 12;

    assert_eq!(inactive.combat, [12, 10, 10, 10, 10]);
    assert_eq!(active.combat, [10, 10, 10, 10, 12]);
    assert!(better_objective_allocation(&active, &inactive));
}

#[test]
fn exhaustive_objectives_visit_both_ends_of_the_feasible_spend_range() {
    let game_data = load_data();
    for (objective, affinity, aow_name) in [
        (OptimizeObjective::BleedThenAr, "Blood", "Seppuku"),
        (OptimizeObjective::AowFirstHit, "Keen", "Unsheathe"),
        (OptimizeObjective::AowFullSequence, "Keen", "Unsheathe"),
    ] {
        let mut request = base_request();
        request.character_level = 11;
        request.affinity = Some(affinity.to_string());
        request.aow_name = Some(aow_name.to_string());
        request.objective = objective;
        let plan = prepare_search(&request, &game_data).expect("prepare exhaustive objective");
        let search = plan.groups.first().expect("search group").search;
        let mut current = search.mins;
        let mut spends = HashSet::new();
        search.visit(&mut current, |combat| {
            let spend = (0..COMBAT_STAT_COUNT)
                .filter(|idx| search.active[*idx])
                .map(|idx| u16::from(combat[idx] - search.mins[idx]))
                .sum::<u16>();
            spends.insert(spend);
            true
        });
        assert!(spends.contains(&search.min_active_spend()));
        assert!(spends.contains(&search.max_active_spend()));
    }
}

#[test]
fn grouped_top_k_remains_bounded_unique_and_sorted() {
    let game_data = load_data();
    let mut request = base_request();
    request.weapon_name = None;
    request.affinity = Some("Standard".to_string());
    let constraints = build_combat_constraints(&request, &game_data).expect("constraints failed");
    let weapons = prepare_weapons(&request, &game_data, constraints).expect("prepare failed");
    assert!(weapons.len() >= 17);
    let mut rows = Vec::new();
    for index in 0_u32..500 {
        let score = ((index.wrapping_mul(37)) % 101) as f32;
        push_scored_top_k(
            &mut rows,
            scored_candidate(
                (index % 17) as usize,
                0,
                (index % 26) as u8,
                request.current_stats,
                score,
            ),
            &weapons,
            ResultGroupMode::WeaponOnly,
            9,
        );
        assert!(rows.len() <= 9);
    }
    assert!(rows.windows(2).all(|pair| {
        compare_scored_candidates(&pair[0], &pair[1], &weapons) == std::cmp::Ordering::Greater
    }));
    let unique = rows
        .iter()
        .map(|row| weapons[row.prepared_idx].weapon.name.to_ascii_lowercase())
        .collect::<HashSet<_>>();
    assert_eq!(unique.len(), rows.len());
}

#[test]
fn max_physical_ar_scores_the_physical_ar_component() {
    let game_data = load_data();
    let mut request = base_request();
    request.objective = OptimizeObjective::MaxPhysicalAr;
    request.affinity = Some("Heavy".to_string());
    request.aow_name = Some("Seppuku".to_string());
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;
    request.exact_upgrade = true;

    let results = optimize(&request, &game_data).expect("optimizer failed");
    assert!(!results.is_empty());
    assert!((results[0].score - results[0].ar.physical).abs() < 0.001);
}

#[test]
fn scadutree_scaling_multiplies_outgoing_damage_only() {
    let game_data = load_data();
    let mut base = base_request();
    base.affinity = Some("Blood".to_string());
    base.aow_name = Some("Seppuku".to_string());
    base.standard_max_upgrade = 25;
    base.somber_max_upgrade = 10;
    base.exact_upgrade = true;
    base.top_k = 1;

    let mut scaled = base.clone();
    scaled.dlc_scaling = true;
    scaled.scadutree_level = 20;

    let base_result = optimize(&base, &game_data)
        .expect("base optimizer failed")
        .pop()
        .expect("expected base result");
    let scaled_result = optimize(&scaled, &game_data)
        .expect("scaled optimizer failed")
        .pop()
        .expect("expected scaled result");

    assert!((scaled_result.ar.total() - base_result.ar.total() * 2.05).abs() < 0.1);
    assert!(
        (scaled_result.aow_first_hit_damage - base_result.aow_first_hit_damage * 2.05).abs() < 0.1
    );
    assert!((scaled_result.bleed_buildup - base_result.bleed_buildup).abs() < 0.001);
}

#[test]
fn scadutree_curve_uses_patch_1122_values() {
    assert!((crate::math::scadutree_attack_multiplier(true, 1) - 1.10).abs() < f32::EPSILON);
    assert!((crate::math::scadutree_attack_multiplier(true, 12) - 1.85).abs() < f32::EPSILON);
    assert!((crate::math::scadutree_attack_multiplier(true, 20) - 2.05).abs() < f32::EPSILON);
    assert!((crate::math::scadutree_attack_multiplier(false, 20) - 1.0).abs() < f32::EPSILON);
}

#[test]
fn optimize_errors_when_stats_exceed_level_budget() {
    let game_data = load_data();
    let mut request = base_request();
    request.current_stats.str = 40;
    request.current_stats.dex = 40;

    let err = optimize(&request, &game_data).expect_err("expected budget error");
    assert!(err.contains("level budget"));
}

#[test]
fn optimize_respects_weapon_type_filter() {
    let game_data = load_data();
    let mut request = base_request();
    request.weapon_name = None;
    request.affinity = None;
    request.weapon_type_key = Some("Katana".to_string());
    request.top_k = 10;

    let results = optimize(&request, &game_data).expect("optimizer failed");
    assert!(!results.is_empty());
    for result in &results {
        let weapon = game_data
            .weapons
            .iter()
            .find(|weapon| {
                weapon.weapon_id == result.weapon_id && weapon.affinity == result.affinity
            })
            .expect("missing weapon");
        assert!(weapon.weapon_type_name.eq_ignore_ascii_case("Katana"));
    }
}

#[test]
fn open_weapon_search_returns_one_result_per_weapon() {
    let game_data = load_data();
    let mut request = base_request();
    request.weapon_name = None;
    request.affinity = None;
    request.aow_name = None;
    request.weapon_type_key = Some("Katana".to_string());
    request.top_k = 10;

    let results = optimize(&request, &game_data).expect("optimizer failed");

    assert!(!results.is_empty());
    let unique_weapon_names = results
        .iter()
        .map(|result| result.weapon_name.to_ascii_lowercase())
        .collect::<HashSet<_>>();
    assert_eq!(unique_weapon_names.len(), results.len());
    assert_eq!(
        results
            .iter()
            .filter(|result| result.weapon_name == "Uchigatana")
            .count(),
        1
    );
}

#[test]
fn stable_weapon_family_filter_uses_catalog_id() {
    let game_data = load_data();
    let family_id = game_data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Uchigatana")
        .expect("missing Uchigatana")
        .family_filter_id();
    let mut request = broad_request();
    request.filters.push(StableFilter {
        dimension: FilterDimension::WeaponFamily,
        id: family_id.clone(),
        mode: FilterMode::Include,
    });
    request.top_k = 20;

    let results = optimize(&request, &game_data).expect("optimizer failed");

    assert!(!results.is_empty());
    assert!(results.iter().all(|result| {
        game_data
            .weapons
            .iter()
            .find(|weapon| {
                weapon.weapon_id == result.weapon_id && weapon.affinity == result.affinity
            })
            .is_some_and(|weapon| weapon.family_filter_id() == family_id)
    }));
}

#[test]
fn family_filters_cover_all_affinities_and_preserve_standard_forms() {
    for (data, count) in [(load_data(), 13), (load_convergence_data(), 22)] {
        let mut request = base_request();
        request.weapon_name = None;
        request.affinity = None;
        request.standard_max_upgrade = data.rules.standard_max_upgrade;
        request.somber_max_upgrade = data.rules.somber_max_upgrade;
        request.filters = vec![StableFilter {
            dimension: FilterDimension::WeaponFamily,
            id: "weapon:1000000".to_string(),
            mode: FilterMode::Include,
        }];
        let matching = data
            .weapons
            .iter()
            .filter(|w| weapon_matches_request(w, &request, &data))
            .collect::<Vec<_>>();
        assert_eq!(matching.len(), count);
        assert!(matching.iter().all(|w| w.name == "Dagger"));
        request.filters[0].mode = FilterMode::Exclude;
        assert!(
            data.weapons
                .iter()
                .filter(|w| w.name == "Dagger")
                .all(|w| !weapon_matches_request(w, &request, &data))
        );
        for old_id in ["weapon:1001000", "weapon:1002000"] {
            request.filters[0].id = old_id.to_owned();
            assert!(
                optimize(&request, &data)
                    .unwrap_err()
                    .contains("reselect the weapon family")
            );
        }
        let forms = data
            .weapons
            .iter()
            .filter(|w| w.name.starts_with("Tricia's Pomander"))
            .collect::<Vec<_>>();
        for form in &forms {
            request.filters[0].id = form.family_filter_id();
            request.filters[0].mode = FilterMode::Include;
            let matching = forms
                .iter()
                .filter(|w| weapon_matches_request(w, &request, &data))
                .collect::<Vec<_>>();
            assert_eq!(matching.len(), 1);
            assert_eq!(matching[0].name, form.name);
        }
    }
}

#[test]
fn included_weapon_types_and_affinities_are_or_within_and_across_dimensions() {
    let game_data = load_data();
    let mut request = broad_request();
    let selected_types = ["Axe", "Greatsword", "Colossal Sword"];
    let selected_affinities = ["Fire", "Cold"];
    for name in selected_types {
        let id = game_data
            .weapons
            .iter()
            .find(|weapon| weapon.weapon_type_name == name)
            .unwrap_or_else(|| panic!("missing weapon type: {name}"))
            .type_filter_id();
        request.filters.push(StableFilter {
            dimension: FilterDimension::WeaponType,
            id,
            mode: FilterMode::Include,
        });
    }
    for name in selected_affinities {
        let id = game_data
            .weapons
            .iter()
            .find(|weapon| weapon.affinity == name)
            .unwrap_or_else(|| panic!("missing affinity: {name}"))
            .affinity_filter_id();
        request.filters.push(StableFilter {
            dimension: FilterDimension::Affinity,
            id,
            mode: FilterMode::Include,
        });
    }

    let matching = game_data
        .weapons
        .iter()
        .filter(|weapon| weapon_matches_request(weapon, &request, &game_data))
        .collect::<Vec<_>>();

    assert!(!matching.is_empty());
    assert_eq!(
        matching
            .iter()
            .map(|weapon| weapon.weapon_type_name.as_str())
            .collect::<HashSet<_>>(),
        HashSet::from(selected_types)
    );
    assert_eq!(
        matching
            .iter()
            .map(|weapon| weapon.affinity.as_str())
            .collect::<HashSet<_>>(),
        HashSet::from(selected_affinities)
    );
}

#[test]
fn affinity_filters_keep_every_profile_affinity_distinct() {
    for data in [load_data(), load_convergence_data()] {
        let mut ids = HashMap::new();
        for weapon in &data.weapons {
            let id = weapon.affinity_filter_id();
            if let Some(previous) = ids.insert(id, weapon.affinity.as_str()) {
                assert_eq!(
                    previous, weapon.affinity,
                    "{}: affinity ID collision",
                    data.profile_id
                );
            }
        }
        for (id, affinity) in ids {
            let mut request = base_request();
            request.weapon_name = None;
            request.affinity = None;
            request.filters = vec![StableFilter {
                dimension: FilterDimension::Affinity,
                id,
                mode: FilterMode::Include,
            }];
            for weapon in &data.weapons {
                if data.weapon_ar_supported(weapon) {
                    assert_eq!(
                        weapon_matches_request(weapon, &request, &data),
                        weapon.affinity == affinity,
                        "{}: {} / {} filtered as {affinity}",
                        data.profile_id,
                        weapon.name,
                        weapon.affinity
                    );
                }
            }
        }
    }
}

#[test]
fn explicit_result_grouping_overrides_automatic_mode() {
    let mut request = broad_request();
    request.result_grouping = ResultGrouping::Weapon;
    assert_eq!(result_group_mode(&request), ResultGroupMode::WeaponOnly);
    request.result_grouping = ResultGrouping::Loadout;
    assert_eq!(result_group_mode(&request), ResultGroupMode::Loadout);
}

#[test]
fn prepare_weapons_polls_cancellation_before_each_chunk() {
    let game_data = load_data();
    let request = base_request();
    let mut polls = 0;
    let completed = prepare_weapons_with_cancel(&request, &game_data, None, &mut || {
        polls += 1;
        true
    });
    assert!(completed.is_ok());
    assert!(polls >= 1, "weapon preparation polled {polls} times");
    for stop_at in [1, polls] {
        let mut seen = 0;
        let stopped = prepare_weapons_with_cancel(&request, &game_data, None, &mut || {
            seen += 1;
            seen < stop_at
        });
        assert_eq!(
            stopped.err(),
            Some(SearchError::Cancelled),
            "stop at poll {stop_at}"
        );
        assert_eq!(seen, stop_at);
    }
    let error = prepare_weapons_with_cancel(&request, &game_data, None, &mut || false)
        .expect_err("preparation must stop when cancelled");
    assert_eq!(error, SearchError::Cancelled);
}

#[test]
fn unmodeled_attack_power_drops_ash_choices_for_every_objective() {
    let mut game_data = load_data();
    let weapon_id = game_data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Uchigatana" && weapon.affinity == "Blood")
        .expect("Blood Uchigatana")
        .weapon_id;
    let weapon = |data: &GameData| {
        data.weapons
            .iter()
            .find(|w| w.weapon_id == weapon_id)
            .unwrap()
            .clone()
    };
    let (target, key, before_len) = {
        let blood = weapon(&game_data);
        let before = resolve_aow_choices(&blood, &base_request(), &game_data)
            .unwrap()
            .expect("open Ashes");
        let index = game_data.search_index();
        let (target, key) = before
            .iter()
            .find_map(|choice| {
                let rows = index.row_set_rows(choice.row_set_id, &game_data);
                let row = rows.iter().find(|row| !row.is_lacking_fp)?;
                Some((choice.skill_name?.to_string(), (row.aow_id, row.sheet_row)))
            })
            .expect("an Ash with attack rows");
        (target, key, before.len())
    };
    game_data
        .aow_effects
        .entry(key)
        .or_default()
        .push(AowEffect {
            record_id: 0,
            aow_id: key.0,
            sheet_row: key.1,
            effect_id: 0,
            effect_name: "synthetic".to_string(),
            role: AowEffectRole::PerHitAttackPower,
            activation_action_id: String::new(),
            activation_timing: String::new(),
            is_canonical: None,
            is_supported: true,
            reason: String::new(),
            attack_power: [0.0; 5],
            status_buildup: Default::default(),
            uses_status_correction: false,
        });
    game_data.search_index = Default::default();
    let weapon = weapon(&game_data);
    for objective in OptimizeObjective::ALL {
        let mut request = base_request();
        request.objective = objective;
        let choices = resolve_aow_choices(&weapon, &request, &game_data)
            .expect("unmodeled Ash is skipped, not an error")
            .expect("other Ashes remain");
        assert!(
            choices
                .iter()
                .all(|choice| choice.skill_name != Some(target.as_str()))
        );
        assert!(choices.len() < before_len);
    }
}

#[test]
fn open_ar_search_keeps_compatible_aows_for_ranking_ties() {
    let game_data = load_data();
    let request = base_request();
    let weapon = game_data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Uchigatana" && weapon.affinity == "Blood")
        .expect("missing blood Uchigatana");

    let choices = resolve_aow_choices(weapon, &request, &game_data)
        .expect("AoW resolution failed")
        .expect("expected open AoW choices");
    let names = choices
        .iter()
        .filter_map(|choice| choice.skill_name)
        .collect::<HashSet<_>>();

    assert!(names.contains("Seppuku"));
    assert!(names.contains("Double Slash"));
    assert!(choices.iter().all(|choice| !choice.no_applied_ash));
}

#[test]
fn locked_weapon_search_keeps_multiple_loadouts_for_that_weapon() {
    let game_data = load_data();
    let mut request = base_request();
    request.affinity = None;
    request.aow_name = None;
    request.top_k = 10;

    let results = optimize(&request, &game_data).expect("optimizer failed");

    assert!(results.len() > 1);
    assert!(
        results
            .iter()
            .all(|result| result.weapon_name == "Uchigatana")
    );
    let unique_loadouts = results
        .iter()
        .map(|result| (result.upgrade, result.aow_id))
        .collect::<HashSet<_>>();
    assert!(unique_loadouts.len() > 1);
}

#[test]
fn optimize_accepts_normalized_weapon_type_filter_names() {
    let game_data = load_data();
    let mut request = base_request();
    request.weapon_name = None;
    request.affinity = None;
    request.weapon_type_key = Some("Hand-to-Hand Arts".to_string());
    request.top_k = 10;

    let results = optimize(&request, &game_data).expect("optimizer failed");
    assert!(!results.is_empty());
    for result in &results {
        let weapon = game_data
            .weapons
            .iter()
            .find(|weapon| {
                weapon.weapon_id == result.weapon_id && weapon.affinity == result.affinity
            })
            .expect("missing weapon");
        assert!(weapon.weapon_type_name.eq_ignore_ascii_case("Hand-to-Hand"));
    }
}

#[test]
fn parallel_search_matches_serial_results() {
    let game_data = load_data();
    let mut request = base_request();
    request.character_level = 46;
    request.current_stats = Stats {
        vig: 12,
        mnd: 11,
        end: 13,
        str: 12,
        dex: 15,
        int: 9,
        fai: 8,
        arc: 45,
    };
    request.weapon_name = None;
    request.affinity = None;
    request.weapon_type_key = Some("Katana".to_string());
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;
    request.exact_upgrade = true;
    request.top_k = 5;

    let plan = prepare_search(&request, &game_data).expect("prepare failed");
    let work_units = build_search_work_units(&plan, true, &mut || true).expect("fine work units");
    let total = work_units
        .iter()
        .map(|unit| unit.candidate_count)
        .sum::<u64>();

    let mut serial_progress = SerialSearchProgress::new(total, 0, |_| {}, || true);
    let serial = optimize_serial(
        &plan,
        &work_units,
        result_group_mode(&request),
        &mut serial_progress,
    )
    .expect("serial search failed");
    let parallel = optimize_parallel(
        &plan,
        &work_units,
        result_group_mode(&request),
        total,
        0,
        |_| {},
    )
    .expect("parallel search failed");

    assert_eq!(serial.len(), parallel.len());
    for (left, right) in serial.iter().zip(parallel.iter()) {
        assert_eq!(left.weapon_id, right.weapon_id);
        assert_eq!(left.aow_id, right.aow_id);
        assert_eq!(left.upgrade, right.upgrade);
        assert_eq!(left.stats, right.stats);
        assert_eq!(left.exact_key, right.exact_key);
        assert!((left.score - right.score).abs() < 0.001);
    }
    assert_eq!(format!("{serial:?}"), format!("{parallel:?}"));
}

#[test]
fn parallel_results_do_not_depend_on_pool_size_or_scheduling() {
    let game_data = load_data();
    let mut request = base_request();
    request.character_level = 46;
    request.current_stats.arc = 45;
    request.weapon_name = None;
    request.affinity = None;
    request.weapon_type_key = Some("Katana".to_string());
    request.exact_upgrade = true;
    for objective in [OptimizeObjective::MaxAr, OptimizeObjective::BleedThenAr] {
        for grouping in [ResultGrouping::Weapon, ResultGrouping::Loadout] {
            for top_k in [1, 2, 5] {
                request.objective = objective;
                request.result_grouping = grouping;
                request.top_k = top_k;
                let plan = prepare_search(&request, &game_data).expect("prepare failed");
                let units = &plan.fine_work_units;
                let total = units.iter().map(|unit| unit.candidate_count).sum::<u64>();
                let group_mode = result_group_mode(&request);
                let mut serial_progress = SerialSearchProgress::new(total, 0, |_| {}, || true);
                let serial = format!(
                    "{:?}",
                    optimize_serial(&plan, units, group_mode, &mut serial_progress).unwrap()
                );
                for threads in [1, 2, 7] {
                    let pool = rayon::ThreadPoolBuilder::new()
                        .num_threads(threads)
                        .build()
                        .unwrap();
                    for _ in 0..2 {
                        let parallel = pool.install(|| {
                            optimize_parallel(&plan, units, group_mode, total, 0, |_| {}).unwrap()
                        });
                        assert_eq!(
                            format!("{parallel:?}"),
                            serial,
                            "{objective:?} {grouping:?} top_k={top_k} threads={threads}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn split_aow_units_preserve_grouped_results_across_serial_and_parallel_search() {
    let game_data = load_data();
    let mut request = base_request();
    request.character_level = 18;
    request.standard_max_upgrade = 0;
    request.somber_max_upgrade = 0;
    request.exact_upgrade = true;
    request.aow_name = None;
    request.weapon_name = None;
    request.affinity = None;
    request.weapon_type_key = Some("Katana".to_string());
    request.result_grouping = ResultGrouping::Weapon;
    request.objective = OptimizeObjective::AowFirstHit;
    request.top_k = 2;

    let plan = prepare_search(&request, &game_data).expect("prepare failed");
    assert!(
        plan.fine_work_units.len() > plan.serial_work_units.len(),
        "the fixture must split AoWs for fine-grained workers"
    );
    let total = plan
        .serial_work_units
        .iter()
        .map(|unit| unit.candidate_count)
        .sum::<u64>();
    assert_eq!(
        total,
        plan.fine_work_units
            .iter()
            .map(|unit| unit.candidate_count)
            .sum::<u64>()
    );

    let group_mode = result_group_mode(&request);
    let mut serial_progress = SerialSearchProgress::new(total, 0, |_| {}, || true);
    let serial = optimize_serial(
        &plan,
        &plan.serial_work_units,
        group_mode,
        &mut serial_progress,
    )
    .expect("grouped serial search failed");
    let parallel = optimize_parallel(&plan, &plan.fine_work_units, group_mode, total, 0, |_| {})
        .expect("split parallel search failed");

    assert_eq!(serial.len(), 2);
    assert!(
        !serial[0]
            .weapon_name
            .eq_ignore_ascii_case(&serial[1].weapon_name)
    );
    assert_eq!(format!("{serial:?}"), format!("{parallel:?}"));
}

#[test]
fn parallel_threshold_accepts_medium_searches_when_threads_are_available() {
    let thread_count = rayon::current_num_threads();
    assert!(!should_use_parallel_search(
        PARALLEL_SEARCH_MIN_COMBINATIONS - 1,
        PARALLEL_SEARCH_MIN_WORK_UNITS - 1
    ));
    assert_eq!(
        should_use_parallel_search(1, PARALLEL_SEARCH_MIN_WORK_UNITS),
        thread_count > 1
    );
    assert!(!should_use_parallel_search(
        PARALLEL_SEARCH_MIN_COMBINATIONS,
        1
    ));
    if thread_count > 1 {
        assert!(should_use_parallel_search(
            PARALLEL_SEARCH_MIN_COMBINATIONS,
            thread_count.min(2)
        ));
    }
}

#[test]
fn primary_work_units_share_ashes_but_damage_work_units_stay_fine_grained() {
    let game_data = load_data();
    let mut request = base_request();
    request.aow_name = None;
    request.top_k = 5;

    let plan = prepare_search(&request, &game_data).expect("prepare failed");
    let fine = build_search_work_units(&plan, true, &mut || true).expect("fine work units");
    let grouped = build_search_work_units(&plan, false, &mut || true).expect("grouped work units");

    assert!(!fine.is_empty());
    assert!(fine.iter().any(|unit| unit.aow_end - unit.aow_start > 1));
    request.objective = OptimizeObjective::AowFirstHit;
    let damage = prepare_search(&request, &game_data).unwrap();
    assert!(
        build_search_work_units(&damage, true, &mut || true)
            .expect("damage work units")
            .iter()
            .all(|unit| unit.aow_end - unit.aow_start <= PARALLEL_SKILL_AOW_CHUNK_SIZE)
    );
    assert!(
        build_search_work_units(&damage, true, &mut || true)
            .expect("damage work units")
            .len()
            > build_search_work_units(&damage, false, &mut || true)
                .expect("grouped damage work units")
                .len()
    );
    assert_eq!(
        fine.iter().map(|unit| unit.candidate_count).sum::<u64>(),
        grouped.iter().map(|unit| unit.candidate_count).sum::<u64>()
    );
}

#[test]
fn prepared_plan_groups_aows_that_share_one_stat_search() {
    let game_data = load_data();
    let mut request = base_request();
    request.character_level = 46;
    request.current_stats.arc = 8;
    request.weapon_name = None;
    request.affinity = None;
    request.weapon_type_key = Some("Katana".to_string());
    request.exact_upgrade = true;
    request.objective = OptimizeObjective::BleedThenAr;
    request.top_k = 5;

    let plan = prepare_search(&request, &game_data).expect("prepare failed");
    assert!(
        plan.groups
            .iter()
            .any(|group| plan.group_aow_indices(group).len() > 1),
        "expected compatible AoWs with the same relevant-stat search to share a group"
    );
    let grouped = build_search_work_units(&plan, false, &mut || true).expect("grouped work units");
    assert!(grouped.iter().any(|unit| unit.aow_end - unit.aow_start > 1));
    assert_eq!(
        grouped.iter().map(|unit| unit.candidate_count).sum::<u64>(),
        plan.estimate().combinations
    );
    let rows =
        optimize_prepared_with_progress(&plan, 0, || true, |_| {}).expect("prepared search failed");
    assert!(!rows.is_empty());
}

#[test]
fn scored_top_k_hard_bounds_cutoff_score_ties_deterministically() {
    let game_data = load_data();
    let request = base_request();
    let constraints = build_combat_constraints(&request, &game_data).expect("constraints failed");
    let weapons = prepare_weapons(&request, &game_data, constraints).expect("prepare failed");
    let stats = request.current_stats;
    let mut candidates = Vec::new();

    for index in 0..10_000 {
        let upgrade = (index % 26) as u8;
        let mut stats = stats;
        stats.str = 12 + ((index / 26) % 8) as u8;
        push_scored_top_k(
            &mut candidates,
            scored_candidate(0, 0, upgrade, stats, 13.0),
            &weapons,
            ResultGroupMode::Loadout,
            1,
        );
        assert!(candidates.len() <= 1);
    }

    assert_eq!(candidates.len(), 1);
    assert_eq!(
        candidates
            .iter()
            .map(|candidate| candidate.upgrade)
            .collect::<Vec<_>>(),
        vec![25]
    );

    let mut reversed = Vec::new();
    for index in (0..10_000).rev() {
        let upgrade = (index % 26) as u8;
        let mut stats = stats;
        stats.str = 12 + ((index / 26) % 8) as u8;
        push_scored_top_k(
            &mut reversed,
            scored_candidate(0, 0, upgrade, stats, 13.0),
            &weapons,
            ResultGroupMode::Loadout,
            1,
        );
    }
    assert_eq!(
        candidates
            .iter()
            .map(|candidate| (candidate.upgrade, candidate.stats.combat_array()))
            .collect::<Vec<_>>(),
        reversed
            .iter()
            .map(|candidate| (candidate.upgrade, candidate.stats.combat_array()))
            .collect::<Vec<_>>()
    );
}

#[test]
fn scored_top_k_replaces_lower_score_for_same_loadout() {
    let game_data = load_data();
    let request = base_request();
    let constraints = build_combat_constraints(&request, &game_data).expect("constraints failed");
    let weapons = prepare_weapons(&request, &game_data, constraints).expect("prepare failed");
    let stats = request.current_stats;
    let mut candidates = Vec::new();

    push_scored_top_k(
        &mut candidates,
        scored_candidate(0, 0, 25, stats, 10.0),
        &weapons,
        ResultGroupMode::Loadout,
        3,
    );
    push_scored_top_k(
        &mut candidates,
        scored_candidate(0, 0, 25, stats, 20.0),
        &weapons,
        ResultGroupMode::Loadout,
        3,
    );

    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].metric.score, 20.0);
}

#[test]
fn scored_top_k_discards_equal_score_candidates_with_lower_known_ar() {
    let game_data = load_data();
    let request = base_request();
    let constraints = build_combat_constraints(&request, &game_data).expect("constraints failed");
    let weapons = prepare_weapons(&request, &game_data, constraints).expect("prepare failed");
    let stats = request.current_stats;
    let mut candidates = Vec::new();

    for physical in [100.0, 200.0, 150.0] {
        let mut candidate = scored_candidate(0, 0, 25, stats, 80.0);
        candidate.metric.ar = DamageBreakdown {
            physical,
            ..DamageBreakdown::default()
        };
        candidate.key.ar_total = model_coefficient(physical).expect("finite test AR");
        push_scored_top_k(
            &mut candidates,
            candidate,
            &weapons,
            ResultGroupMode::Loadout,
            3,
        );
    }

    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].metric.ar.physical, 200.0);
}

#[test]
fn scored_top_k_applies_final_tie_breaks_at_exact_limit() {
    let game_data = load_data();
    let mut request = base_request();
    request.top_k = 1;
    let constraints = build_combat_constraints(&request, &game_data).expect("constraints failed");
    let weapons = prepare_weapons(&request, &game_data, constraints).expect("prepare failed");
    let all_candidates = (0_u8..=9)
        .map(|upgrade| scored_candidate(0, 0, upgrade, request.current_stats, 100.0))
        .collect::<Vec<_>>();
    let mut retained = Vec::new();
    for candidate in &all_candidates {
        push_scored_top_k(
            &mut retained,
            candidate.clone(),
            &weapons,
            ResultGroupMode::Loadout,
            request.top_k,
        );
    }
    assert_eq!(retained.len(), 1);

    let bounded = materialize_scored_candidates(&request, &game_data, &weapons, retained)
        .expect("bounded candidates materialize");
    let exhaustive = materialize_with_ranked_insertion(
        &request,
        &game_data,
        &weapons,
        &all_candidates,
        ResultGroupMode::Loadout,
    );
    assert_eq!(bounded[0].upgrade, exhaustive[0].upgrade);
    assert_eq!(bounded[0].stats, exhaustive[0].stats);
    assert_eq!(bounded[0].exact_key, exhaustive[0].exact_key);
    assert!((bounded[0].ar.total() - exhaustive[0].ar.total()).abs() < 0.001);
    assert_eq!(format!("{bounded:?}"), format!("{exhaustive:?}"));
}

#[test]
fn ordered_materialization_matches_ranked_insertion_for_ties_groups_and_limits() {
    let data = load_data();
    let mut request = base_request();
    let template = data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Uchigatana" && weapon.affinity == "Keen")
        .expect("materialization fixture weapon");
    let mut fixtures = (0..503)
        .map(|index| {
            let mut weapon = template.clone();
            weapon.weapon_id = 1_000_000 + index;
            weapon.name = format!("Tie Weapon {index:03}");
            weapon.can_change_aow = false;
            weapon
        })
        .collect::<Vec<_>>();
    fixtures[502].name = fixtures[0].name.to_uppercase();
    let weapons = fixtures
        .iter()
        .enumerate()
        .map(|(weapon_ord, weapon)| PreparedWeapon {
            weapon_ord,
            weapon,
            aow_choices: [None, Some(11), Some(7)]
                .into_iter()
                .map(|skill_id| AowChoice {
                    no_applied_ash: true,
                    aow: None,
                    aow_ord: NO_AOW_ORD,
                    skill_id,
                    skill_name: skill_id.map(|_| "Tie Skill"),
                    row_set_id: NO_ROW_SET,
                })
                .collect(),
            upgrades: UpgradeList::from_vec(vec![0, 25]),
            inputs_dominated_by_next: DominatedFlags::Bits(0),
            arc_floor: 0,
        })
        .collect::<Vec<_>>();
    let mut all_candidates = (0..weapons.len())
        .map(|index| scored_candidate(index, 0, 0, request.current_stats, 100.0))
        .collect::<Vec<_>>();
    for prepared_idx in [0, 1] {
        for upgrade in [0, 25] {
            for aow_idx in 0..3 {
                for extra_strength in [1, 0] {
                    let mut stats = request.current_stats;
                    stats.str += extra_strength;
                    all_candidates.push(scored_candidate(
                        prepared_idx,
                        aow_idx,
                        upgrade,
                        stats,
                        100.0,
                    ));
                }
            }
        }
    }
    all_candidates.push(all_candidates[0].clone());
    all_candidates.push(scored_candidate(0, 0, 0, request.current_stats, 99.0));
    let tiny = ExactRational::new(BigInt::from(1_u8), BigInt::from(67_108_864_u64));
    for component in 0..5 {
        let prepared_idx = if component == 0 { 0 } else { component + 1 };
        let mut candidate = scored_candidate(prepared_idx, 0, 25, request.current_stats, 100.0);
        let key = match component {
            0 => &mut candidate.key.score,
            1 => &mut candidate.key.ar_total,
            2 => &mut candidate.key.aow_full,
            3 => &mut candidate.key.aow_first,
            _ => &mut candidate.key.bleed,
        };
        *key += &tiny;
        assert_eq!(
            project(&candidate.key.score).unwrap(),
            candidate.metric.score
        );
        all_candidates.push(candidate);
    }

    for group_mode in [ResultGroupMode::WeaponOnly, ResultGroupMode::Loadout] {
        for top_k in [0, 1, 25, 500] {
            request.top_k = top_k;
            for reversed in [false, true] {
                let mut candidates = all_candidates.clone();
                if reversed {
                    candidates.reverse();
                }
                let expected = materialize_with_ranked_insertion(
                    &request,
                    &data,
                    &weapons,
                    &candidates,
                    group_mode,
                );
                let mut retained = Vec::new();
                merge_scored_top_k(&mut retained, candidates, &weapons, group_mode, top_k);
                assert_eq!(retained.len(), top_k);
                let actual = materialize_scored_candidates(&request, &data, &weapons, retained)
                    .expect("ordered batch materialization");
                assert_eq!(
                    format!("{actual:?}"),
                    format!("{expected:?}"),
                    "group={group_mode:?} top_k={top_k} reversed={reversed}"
                );
                if let Some(best) = actual.first() {
                    assert_eq!(best.weapon_id, fixtures[0].weapon_id);
                    assert_eq!(best.upgrade, 25);
                    assert_eq!(best.aow_id, None);
                    assert_eq!(best.stats, request.current_stats);
                }
            }
        }
    }
}

#[test]
fn ordered_materialization_preserves_serial_and_populated_reuse_fingerprints() {
    let data = load_data();
    let mut request = base_request();
    request.character_level = 18;
    request.affinity = Some("Blood".to_string());
    request.aow_name = Some("Seppuku".to_string());
    request.exact_upgrade = true;
    request.top_k = 25;
    for grouping in [ResultGrouping::Weapon, ResultGrouping::Loadout] {
        request.result_grouping = grouping;
        let plan = prepare_search(&request, &data).expect("materialization score fixture");
        let group_mode = result_group_mode(&request);
        let total = plan
            .serial_work_units
            .iter()
            .map(|unit| unit.candidate_count)
            .sum();
        let reuse = DpReuse::from_plan(&plan);
        assert!(level_plan_can_reuse(&plan, &reuse));
        let mut fingerprints = Vec::new();
        for pass in 0..3 {
            if pass == 2 {
                assert!(
                    !locked(&reuse.primary_prep).unwrap().is_empty()
                        || !locked(&reuse.solved_primary).unwrap().is_empty()
                        || !locked(&reuse.solved_route).unwrap().is_empty()
                );
            }
            let mut progress = SerialSearchProgress::new(total, 0, |_| {}, || true);
            let candidates = score_serial(
                &plan,
                &plan.serial_work_units,
                group_mode,
                &mut progress,
                (pass > 0).then_some(&reuse),
                None,
            )
            .expect("serial and reused scoring");
            assert!(!candidates.is_empty());
            let expected = materialize_with_ranked_insertion(
                &request,
                &data,
                &plan.weapons,
                &candidates,
                group_mode,
            );
            let actual = materialize_scored_candidates(&request, &data, &plan.weapons, candidates)
                .expect("materialize serial and reused candidates");
            assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
            fingerprints.push(format!("{actual:?}"));
        }
        assert!(fingerprints.windows(2).all(|pair| pair[0] == pair[1]));
    }
}

#[test]
fn top_k_zero_short_circuits_without_progress_callbacks() {
    let game_data = load_data();
    let mut request = base_request();
    request.top_k = 0;
    let callback_count = AtomicU64::new(0);

    let results = optimize_with_cancel(&request, &game_data, || {
        callback_count.fetch_add(1, Ordering::Relaxed);
        true
    })
    .expect("optimizer failed");

    assert!(results.is_empty());
    assert_eq!(callback_count.into_inner(), 0);
}

#[test]
fn progress_emits_initial_and_final_snapshots() {
    let game_data = load_data();
    let request = base_request();
    let mut snapshots = Vec::new();

    let plan = prepare_search(&request, &game_data).expect("prepare failed");
    optimize_prepared_with_progress(
        &plan,
        u64::MAX,
        || true,
        |snapshot| {
            snapshots.push(snapshot);
        },
    )
    .expect("optimizer failed");

    // Timer-based heartbeats may arrive between the mandatory boundary snapshots.
    assert!(snapshots.len() >= 2);
    assert_eq!(snapshots[0].checked, 0);
    let last = snapshots.last().unwrap();
    assert_eq!(last.checked, last.total);
    assert!(
        snapshots
            .windows(2)
            .all(|pair| pair[0].checked <= pair[1].checked)
    );
}

#[test]
fn materialization_cancellation_after_scoring_discards_large_result_batch() {
    let game_data = load_data();
    let mut request = broad_request();
    request.character_level = 101;
    request.standard_max_upgrade = 0;
    request.somber_max_upgrade = 0;
    request.top_k = 128;
    request.result_grouping = ResultGrouping::Loadout;
    let stats = request.current_stats;
    lock_request_to_combat_stats(&mut request, stats);
    let plan = prepare_search(&request, &game_data).unwrap();
    let candidates = score_prepared_with_progress(&plan, 0, &|| true, |_| {}, None).unwrap();
    assert_eq!(candidates.len(), request.top_k);
    let expected =
        materialize_scored_candidates(&request, &game_data, &plan.weapons, candidates.clone())
            .unwrap();
    assert!(expected.iter().any(|row| row.aow_route.is_some()));
    let mut materialization_polls = 0;
    let actual = materialize_scored_candidates_with_cancel(
        &request,
        &game_data,
        &plan.weapons,
        candidates.clone(),
        &mut || {
            materialization_polls += 1;
            true
        },
    )
    .unwrap();
    assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
    let mut first_row_polls = 0;
    materialize_scored_candidate(
        candidates[0].clone(),
        &request,
        &game_data,
        &plan.weapons,
        request.damage_multiplier(),
        &mut || {
            first_row_polls += 1;
            true
        },
    )
    .unwrap();
    for stop_at in [first_row_polls + 1, materialization_polls] {
        let mut polls = 0;
        let result = materialize_scored_candidates_with_cancel(
            &request,
            &game_data,
            &plan.weapons,
            candidates.clone(),
            &mut || {
                polls += 1;
                polls < stop_at
            },
        );
        assert_eq!(result.err(), Some(SearchError::Cancelled));
        assert_eq!(polls, stop_at);
    }

    // Accept the final scoring check and one hydration checkpoint, then cancel.
    let scored = AtomicBool::new(false);
    let checks_after_scoring = AtomicU64::new(0);
    let result = optimize_prepared_with_progress(
        &plan,
        0,
        || {
            !scored.load(Ordering::Relaxed)
                || checks_after_scoring.fetch_add(1, Ordering::Relaxed) < 2
        },
        |snapshot| scored.store(snapshot.checked == snapshot.total, Ordering::Relaxed),
    );
    assert_eq!(result.err(), Some(SearchError::Cancelled));
    assert_eq!(checks_after_scoring.into_inner(), 3);
}

#[test]
fn materialization_cancellation_after_reused_scoring_discards_result() {
    let game_data = load_data();
    let mut request = base_request();
    request.exact_upgrade = true;
    request.top_k = 1;
    let plan = prepare_search(&request, &game_data).unwrap();
    let reuse = DpReuse::from_plan(&plan);
    assert!(level_plan_can_reuse(&plan, &reuse));
    let scored = AtomicBool::new(false);
    let checks_after_scoring = AtomicU64::new(0);
    let result = optimize_prepared(
        &plan,
        0,
        &|| {
            !scored.load(Ordering::Relaxed)
                || checks_after_scoring.fetch_add(1, Ordering::Relaxed) < 2
        },
        |snapshot| scored.store(snapshot.checked == snapshot.total, Ordering::Relaxed),
        Some(&reuse),
    );
    assert_eq!(result.err(), Some(SearchError::Cancelled));
    assert_eq!(checks_after_scoring.into_inner(), 3);
}

#[test]
fn materialization_cancellation_after_fixed_loadout_selection_discards_result() {
    let game_data = load_data();
    let mut request = broad_request();
    request.character_level = 101;
    request.weapon_name = Some("Claymore".into());
    request.affinity = Some("Standard".into());
    request.aow_name = Some("Wild Strikes".into());
    request.objective = OptimizeObjective::AowFullSequence;
    let stats = request.current_stats;
    lock_request_to_combat_stats(&mut request, stats);
    let plan = prepare_search(&request, &game_data).unwrap();
    assert_eq!(plan.weapons.len(), 1);
    assert_eq!(plan.weapons[0].aow_choices.len(), 1);
    // Selection polls once for the weapon and once for its Ash; cancellation
    // becomes visible only after the selected candidate starts hydration.
    let mut polls = 0;
    let result =
        evaluate_fixed_loadout_upgrade(&request, &game_data, &plan.weapons, 25, stats, &mut || {
            polls += 1;
            polls < 4
        });
    assert_eq!(result.err(), Some(SearchError::Cancelled));
    assert_eq!(polls, 4);
}

#[test]
fn selected_route_materialization_preserves_complete_payloads_and_optimizer_results() {
    let data = load_data();
    let mut saw_buff = false;
    let mut saw_warning = false;
    let mut saw_effect = false;
    let mut saw_status = false;
    let mut saw_multi_action = false;
    let mut saw_multi_hit = false;
    let mut saw_poise = false;
    let mut saw_stamina = false;
    for (weapon, affinity, skill, route_count) in [
        ("Battle Axe", "Blood", Some("Wild Strikes"), 2),
        ("Claymore", "Heavy", Some("War Cry"), 4),
        ("Claymore", "Fire", Some("Flame Skewer"), 1),
        ("Claymore", "Cold", Some("Ghostflame Call"), 2),
        ("Uchigatana", "Standard", Some("Chilling Mist"), 1),
        ("Moonveil", "Standard", None, 2),
    ] {
        let mut request = broad_request();
        request.current_stats = stats_with_combat(request.current_stats, [30; COMBAT_STAT_COUNT]);
        request.character_level = request.current_stats.sum_all_8() - 79;
        request.weapon_name = Some(weapon.into());
        request.affinity = Some(affinity.into());
        request.aow_name = skill.map(str::to_string);
        request.objective = if skill == Some("Chilling Mist") {
            OptimizeObjective::MaxAr
        } else {
            OptimizeObjective::AowFullSequence
        };
        request.top_k = 1;
        let stats = request.current_stats;
        lock_request_to_combat_stats(&mut request, stats);
        let plan = prepare_search(&request, &data).expect("selected-route fixture");
        assert_eq!(plan.weapons.len(), 1, "{weapon}/{skill:?}");
        let prepared = &plan.weapons[0];
        assert_eq!(prepared.aow_choices.len(), 1, "{weapon}/{skill:?}");
        let choice = &prepared.aow_choices[0];
        for (upgrade, combat, two_handing, multiplier) in [
            (0, [30; COMBAT_STAT_COUNT], false, 1.0),
            (prepared.upgrades[0], [40, 25, 30, 20, 20], true, 2.05),
        ] {
            let stats = stats_with_combat(request.current_stats, combat);
            request.two_handing = two_handing;
            let strength = effective_str_for_weapon(&request, prepared.weapon, stats.str);
            let rows = data.search_index().row_set_rows(choice.row_set_id, &data);
            let all = calculate_aow_routes_scaled_with_cancel(
                prepared.weapon,
                &rows,
                upgrade,
                &stats,
                strength,
                multiplier,
                &data,
                None,
                &mut || true,
            )
            .expect("all-route reference hydration");
            assert_eq!(all.len(), route_count, "{weapon}/{skill:?}");
            for route in &all {
                let selected = calculate_aow_routes_scaled_with_cancel(
                    prepared.weapon,
                    &rows,
                    upgrade,
                    &stats,
                    strength,
                    multiplier,
                    &data,
                    Some(&route.route_id),
                    &mut || true,
                )
                .expect("selected-route hydration");
                assert_eq!(
                    format!("{selected:?}"),
                    format!("{:?}", [route]),
                    "{weapon}/{skill:?}/{} upgrade={upgrade}",
                    route.route_id
                );
                saw_multi_action |= route.actions.len() > 1;
                saw_poise |= route.total_poise_damage > 0.0;
                saw_stamina |= route.total_stamina_cost > 0.0;
                for action in &route.actions {
                    saw_multi_hit |= action.hits.len() > 1;
                    for hit in &action.hits {
                        saw_buff |= hit.buff_active;
                        saw_warning |= !hit.warnings.is_empty();
                        saw_effect |= !hit.effects.is_empty();
                        saw_status |=
                            hit.status_buildup.bleed > 0.0 || hit.status_buildup.frost > 0.0;
                    }
                }
            }
        }
        // Rehydrate the scored winner through the all-route reference before
        // comparing the entire public optimizer result, not just route totals.
        let candidates = score_prepared_with_progress(&plan, 0, &|| true, |_| {}, None).unwrap();
        assert_eq!(candidates.len(), 1, "{weapon}/{skill:?}");
        let candidate = candidates[0].clone();
        let mut expected = materialize_scored_candidate(
            candidate.clone(),
            &plan.request,
            &data,
            &plan.weapons,
            plan.request.damage_multiplier(),
            &mut || true,
        )
        .unwrap();
        let rows = data.search_index().row_set_rows(choice.row_set_id, &data);
        let all = calculate_aow_routes_scaled_with_cancel(
            prepared.weapon,
            &rows,
            candidate.upgrade,
            &candidate.stats,
            effective_str_for_weapon(&plan.request, prepared.weapon, candidate.stats.str),
            plan.request.damage_multiplier(),
            &data,
            None,
            &mut || true,
        )
        .unwrap();
        expected.aow_route = Some(
            all.into_iter()
                .find(|route| Some(route.route_id.as_str()) == candidate.route_id.as_deref())
                .expect("scored route exists in full reference"),
        );
        let actual = optimize_prepared_with_progress(&plan, 0, || true, |_| {}).unwrap();
        assert_eq!(
            format!("{actual:?}"),
            format!("{:?}", [expected]),
            "{weapon}/{skill:?}"
        );
    }
    assert!(saw_buff && saw_warning && saw_effect && saw_status);
    assert!(saw_multi_action && saw_multi_hit && saw_poise && saw_stamina);
}

#[test]
fn selected_route_materialization_preserves_unselected_route_failures() {
    for fault in ["row-assignment", "buff-assignment", "route-overflow"] {
        let mut data = load_data();
        match fault {
            "row-assignment" => {
                assert!(data.aow_route_assignments.remove(&(110, 34)).is_some());
            }
            "buff-assignment" => {
                data.aows
                    .iter_mut()
                    .find(|aow| aow.aow_id == 110)
                    .unwrap()
                    .buff_activation_action_id = Some("r2".into());
                data.aow_route_assignments
                    .get_mut(&(110, 35))
                    .unwrap()
                    .iter_mut()
                    .find(|assignment| assignment.route_id == "r2")
                    .unwrap()
                    .action_order = 4;
                data.aow_attack_rows
                    .get_mut(&110)
                    .unwrap()
                    .iter_mut()
                    .find(|row| row.sheet_row == 35)
                    .unwrap()
                    .weapon_buff_mv = -1.0;
            }
            "route-overflow" => {
                for row in data
                    .aow_attack_rows
                    .get_mut(&110)
                    .unwrap()
                    .iter_mut()
                    .filter(|row| matches!(row.sheet_row, 34 | 35))
                {
                    row.atk_id = 300_000_682;
                    row.attack_base = [f32::MAX * 0.75, 0.0, 0.0, 0.0, 0.0];
                }
            }
            _ => unreachable!(),
        }
        let weapon = data
            .weapons
            .iter()
            .find(|weapon| weapon.name == "Battle Axe" && weapon.affinity == "Blood")
            .unwrap();
        let rows = data
            .aow_attack_rows(110)
            .iter()
            .filter(|row| row.variant_weapon_type == "Axe" && !row.is_lacking_fp)
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 6);
        let stats = broad_request().current_stats;
        let evaluate = |rows: &[&AowAttackRow], selected| {
            calculate_aow_routes_scaled_with_cancel(
                weapon,
                rows,
                25,
                &stats,
                u16::from(stats.str),
                1.0,
                &data,
                selected,
                &mut || true,
            )
        };
        if fault == "route-overflow" {
            // Each large hit is representable; only their unselected route sum overflows.
            for omitted in [34, 35] {
                let single_large_hit = rows
                    .iter()
                    .copied()
                    .filter(|row| row.sheet_row != omitted)
                    .collect::<Vec<_>>();
                assert!(evaluate(&single_large_hit, None).is_ok());
            }
        }
        let expected = evaluate(&rows, None).unwrap_err();
        let selected = evaluate(&rows, Some("r1")).unwrap_err();
        assert_eq!(selected, expected, "{fault}");
        let message = match fault {
            "row-assignment" => "missing AoW route assignment",
            "buff-assignment" => "weapon buff motion value",
            "route-overflow" => "exact score is outside the display range",
            _ => unreachable!(),
        };
        assert!(expected.contains(message), "{fault}: {expected}");
    }
}

#[test]
fn materialization_cancellation_inside_complex_routes_and_last_upgrade() {
    let game_data = load_data();
    let mut request = broad_request();
    request.character_level = 101;
    request.weapon_name = Some("Claymore".into());
    request.affinity = Some("Standard".into());
    request.aow_name = Some("Wild Strikes".into());
    request.objective = OptimizeObjective::AowFullSequence;
    request.exact_upgrade = false;
    let stats = request.current_stats;
    lock_request_to_combat_stats(&mut request, stats);
    let plan = prepare_search(&request, &game_data).unwrap();
    let prepared = &plan.weapons[0];
    let choice = &prepared.aow_choices[0];
    let rows = game_data
        .search_index()
        .row_set_rows(choice.row_set_id, &game_data);
    let mut route_polls = 0;
    let routes = calculate_aow_routes_scaled_with_cancel(
        prepared.weapon,
        &rows,
        25,
        &stats,
        effective_str_for_weapon(&request, prepared.weapon, stats.str),
        request.damage_multiplier(),
        &game_data,
        None,
        &mut || {
            route_polls += 1;
            true
        },
    )
    .unwrap();
    assert!(routes.len() > 1);
    assert!(routes.iter().any(|route| route.actions.len() > 1));
    assert!(
        routes
            .iter()
            .flat_map(|route| &route.actions)
            .any(|action| action.hits.len() > 1)
    );
    // Exercise every interruption point, including row expansion, assignments,
    // action/hit reduction and the final check after route sorting.
    assert!(route_polls > rows.len());
    for stop_at in 1..=route_polls {
        let mut polls = 0;
        let result = calculate_aow_routes_scaled_with_cancel(
            prepared.weapon,
            &rows,
            25,
            &stats,
            effective_str_for_weapon(&request, prepared.weapon, stats.str),
            request.damage_multiplier(),
            &game_data,
            None,
            &mut || {
                polls += 1;
                polls < stop_at
            },
        );
        assert_eq!(result.err(), Some(SearchError::Cancelled));
        assert_eq!(polls, stop_at);
    }

    for route in &routes {
        let mut selected_polls = 0;
        let selected = calculate_aow_routes_scaled_with_cancel(
            prepared.weapon,
            &rows,
            25,
            &stats,
            effective_str_for_weapon(&request, prepared.weapon, stats.str),
            request.damage_multiplier(),
            &game_data,
            Some(&route.route_id),
            &mut || {
                selected_polls += 1;
                true
            },
        )
        .unwrap();
        assert_eq!(format!("{selected:?}"), format!("{:?}", [route]));
        assert!(selected_polls > rows.len());
        for stop_at in 1..=selected_polls {
            let mut polls = 0;
            let result = calculate_aow_routes_scaled_with_cancel(
                prepared.weapon,
                &rows,
                25,
                &stats,
                effective_str_for_weapon(&request, prepared.weapon, stats.str),
                request.damage_multiplier(),
                &game_data,
                Some(&route.route_id),
                &mut || {
                    polls += 1;
                    polls < stop_at
                },
            );
            assert_eq!(result.err(), Some(SearchError::Cancelled));
            assert_eq!(polls, stop_at);
        }
    }
    let missing = calculate_aow_routes_scaled_with_cancel(
        prepared.weapon,
        &rows,
        25,
        &stats,
        effective_str_for_weapon(&request, prepared.weapon, stats.str),
        request.damage_multiplier(),
        &game_data,
        Some("missing-route"),
        &mut || true,
    )
    .unwrap();
    assert!(missing.is_empty());
    let error = materialize_aow_route(
        Some("missing-route"),
        prepared,
        choice,
        25,
        &stats,
        effective_str_for_weapon(&request, prepared.weapon, stats.str),
        request.damage_multiplier(),
        &game_data,
        &mut || true,
    )
    .unwrap_err();
    assert!(error.contains("selected exact route missing-route is missing"));

    let evaluator =
        prepare_upgrade_series_evaluator_with_cancel(&request, &game_data, || true).unwrap();
    let mut series_polls = 0;
    let rows = evaluator
        .evaluate_with_cancel(&request, 25, || {
            series_polls += 1;
            true
        })
        .unwrap();
    assert_eq!(rows.len(), 26);
    assert!(rows.iter().all(|row| row.aow_route.is_some()));
    let mut polls = 0;
    let cancelled = evaluator.evaluate_with_cancel(&request, 25, || {
        polls += 1;
        polls < series_polls
    });
    assert_eq!(cancelled.err(), Some(SearchError::Cancelled));
    assert_eq!(polls, series_polls);
}

#[test]
fn refused_continuation_cancels_search_after_the_initial_snapshot() {
    let game_data = load_data();
    let request = base_request();
    let mut callback_count = 0;

    let plan = prepare_search(&request, &game_data).expect("prepare failed");
    let err = optimize_prepared_with_progress(&plan, 1, || false, |_snapshot| callback_count += 1)
        .expect_err("expected cancellation");

    assert_eq!(err, SearchError::Cancelled);
    assert_eq!(callback_count, 1);
}

#[test]
fn progress_poll_emits_without_new_candidates() {
    let callback_count = Cell::new(0);
    let checked_at_callback = Cell::new(None);
    let mut progress = SerialSearchProgress::new(
        1,
        1,
        |snapshot| {
            callback_count.set(callback_count.get() + 1);
            checked_at_callback.set(Some(snapshot.checked));
        },
        || true,
    );
    progress.last_emit.last_at =
        crate::clock::Instant::now() - PROGRESS_MIN_INTERVAL - Duration::from_secs(1);

    for _ in 0..(PROGRESS_POLL_BATCH - 1) {
        progress.poll().expect("poll stays quiet before its batch");
    }
    assert_eq!(callback_count.get(), 0);

    progress.poll().expect("timer poll reaches the callback");
    assert_eq!(callback_count.get(), 1);
    assert_eq!(checked_at_callback.get(), Some(0));
}

#[test]
fn cancellation_is_read_at_the_next_poll_whatever_the_progress_throttle() {
    for progress_every in [0, 1, u64::MAX] {
        let cancelled = AtomicBool::new(false);
        let callbacks = AtomicU64::new(0);
        let continue_check = || !cancelled.load(Ordering::Relaxed);
        let mut serial = SerialSearchProgress::new(
            1,
            progress_every,
            |_| {
                callbacks.fetch_add(1, Ordering::Relaxed);
            },
            continue_check,
        );
        let shared = Arc::new(ParallelSearchProgress::new(
            1,
            progress_every,
            |_| {
                callbacks.fetch_add(1, Ordering::Relaxed);
            },
            continue_check,
        ));
        let mut parallel = ParallelLocalProgress::new(Arc::clone(&shared));
        for _ in 0..3 {
            serial.poll().unwrap();
            parallel.poll().unwrap();
        }
        // A fresh progress state is inside its delivery interval, so no snapshot is due.
        cancelled.store(true, Ordering::Relaxed);
        assert_eq!(
            serial.poll().unwrap_err(),
            SearchError::Cancelled,
            "{progress_every}"
        );
        assert_eq!(
            parallel.poll().unwrap_err(),
            SearchError::Cancelled,
            "{progress_every}"
        );
        assert_eq!(callbacks.load(Ordering::Relaxed), 0, "{progress_every}");
    }

    // End to end with progress disabled: a refusal at any poll stops the search.
    let game_data = load_data();
    let plan = prepare_search(&base_request(), &game_data).unwrap();
    let checks = AtomicU64::new(0);
    optimize_prepared_with_progress(
        &plan,
        0,
        || {
            checks.fetch_add(1, Ordering::Relaxed);
            true
        },
        |_| {},
    )
    .unwrap();
    let total = checks.into_inner();
    assert!(total > 2, "{total} cancellation checks");
    let seen = AtomicU64::new(0);
    let error = optimize_prepared_with_progress(
        &plan,
        0,
        || seen.fetch_add(1, Ordering::Relaxed) < total / 2,
        |_| {},
    )
    .unwrap_err();
    assert_eq!(error, SearchError::Cancelled);
}

#[test]
fn preparation_callback_can_cancel_before_enumeration() {
    let game_data = load_data();
    let request = base_request();
    let mut callback_count = 0;

    let error = prepare_search_with_cancel(&request, &game_data, || {
        callback_count += 1;
        callback_count < 3
    })
    .expect_err("expected preparation cancellation");

    assert_eq!(error, SearchError::Cancelled);
    assert_eq!(callback_count, 3);
}

#[test]
fn broad_enumeration_stops_at_the_first_cancelled_poll() {
    // Every poll reads the cancellation signal, independent of the progress throttle.
    // Wall-clock bounds are left to release probes.
    let game_data = load_data();
    let request = broad_request();
    let plan = prepare_search(&request, &game_data).expect("broad preparation succeeds");
    assert!(plan.estimate().combinations >= PARALLEL_SEARCH_MIN_COMBINATIONS);
    let cancelled = AtomicBool::new(false);
    let calls_after_cancel = AtomicU64::new(0);
    let (started_tx, started_rx) = std::sync::mpsc::sync_channel(1);

    std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            let mut initial_sent = false;
            optimize_prepared_with_progress(
                &plan,
                1_024,
                || {
                    let cancelled = cancelled.load(Ordering::Acquire);
                    if cancelled {
                        calls_after_cancel.fetch_add(1, Ordering::Relaxed);
                    }
                    !cancelled
                },
                |_snapshot| {
                    if !initial_sent {
                        initial_sent = true;
                        started_tx
                            .send(())
                            .expect("test receiver remains available");
                    }
                },
            )
        });
        started_rx.recv().expect("search emits initial progress");
        cancelled.store(true, Ordering::Release);
        let error = worker
            .join()
            .expect("search worker does not panic")
            .expect_err("broad search must cancel");
        assert_eq!(error, SearchError::Cancelled);
        // One refusal stops every worker: at most one racing check per worker.
        let calls = calls_after_cancel.load(Ordering::Relaxed);
        assert!(
            (1..=rayon::current_num_threads() as u64).contains(&calls),
            "{calls} checks after cancellation"
        );
    });
}

#[test]
fn optimize_respects_exact_stat_lock() {
    let game_data = load_data();
    let mut request = base_request();
    request.standard_max_upgrade = 0;
    request.somber_max_upgrade = 0;
    request.exact_upgrade = true;
    request.locked_combat_stats[STAT_ARC] = Some(8);
    request.locked_combat_stats[STAT_DEX] = Some(15);

    let results = optimize(&request, &game_data).expect("optimizer failed");
    assert!(!results.is_empty());
    for row in &results {
        assert_eq!(row.stats.dex, 15);
        assert_eq!(row.stats.arc, 8);
    }
}

#[test]
fn optimize_respects_all_exact_combat_stat_locks() {
    let game_data = load_data();
    let mut request = base_request();
    request.standard_max_upgrade = 0;
    request.somber_max_upgrade = 0;
    request.exact_upgrade = true;
    request.locked_combat_stats = [Some(12), Some(15), Some(9), Some(8), Some(8)];

    let constraints = build_combat_constraints(&request, &game_data).expect("constraints failed");
    assert_eq!(count_stat_candidates(constraints), 1);

    let results = optimize(&request, &game_data).expect("optimizer failed");
    assert!(!results.is_empty());
    for row in &results {
        assert_eq!(row.stats.str, 12);
        assert_eq!(row.stats.dex, 15);
        assert_eq!(row.stats.int, 9);
        assert_eq!(row.stats.fai, 8);
        assert_eq!(row.stats.arc, 8);
    }
}

#[test]
fn relevant_stat_masks_track_scaling_sources() {
    let game_data = load_data();

    assert_eq!(
        active_mask_for(
            &game_data,
            "Giant-Crusher",
            "Heavy",
            OptimizeObjective::MaxAr,
            None
        ),
        [true, false, false, false, false]
    );
    assert_eq!(
        active_mask_for(
            &game_data,
            "Swift Spear",
            "Keen",
            OptimizeObjective::MaxAr,
            None
        ),
        [false, true, false, false, false]
    );
    assert_eq!(
        active_mask_for(
            &game_data,
            "Claymore",
            "Quality",
            OptimizeObjective::MaxAr,
            None
        ),
        [true, true, false, false, false]
    );
    assert_eq!(
        active_mask_for(
            &game_data,
            "Sword Lance",
            "Magic",
            OptimizeObjective::MaxAr,
            None
        ),
        [true, true, true, false, false]
    );
    assert_eq!(
        active_mask_for(
            &game_data,
            "Sword Lance",
            "Magic",
            OptimizeObjective::MaxPhysicalAr,
            None
        ),
        [true, true, true, false, false],
        "total AR is the secondary key for physical AR"
    );
    assert!(
        active_mask_for(
            &game_data,
            "Uchigatana",
            "Blood",
            OptimizeObjective::BleedThenAr,
            Some("Seppuku")
        )[STAT_ARC]
    );
    assert!(
        active_mask_for(
            &game_data,
            "Erdsteel Dagger",
            "Blood",
            OptimizeObjective::BleedThenAr,
            None
        )[STAT_ARC]
    );
    assert!(
        !active_mask_for(
            &game_data,
            "Erdsteel Dagger",
            "Poison",
            OptimizeObjective::BleedThenAr,
            None
        )[STAT_ARC]
    );
}

#[test]
fn bleed_relevance_uses_profile_status_scaling_rule() {
    for (profile, game_data, affinity) in [
        ("Vanilla", load_data(), "Blood"),
        ("Convergence", load_convergence_data(), "Mystic"),
    ] {
        let mut request = broad_request();
        request.standard_max_upgrade = game_data.rules.standard_max_upgrade;
        request.somber_max_upgrade = game_data.rules.somber_max_upgrade;
        request.weapon_name = Some("Uchigatana".to_string());
        request.affinity = Some(affinity.to_string());
        request.objective = OptimizeObjective::BleedThenAr;
        use_profile_class(&mut request, &game_data);
        let constraints =
            build_combat_constraints(&request, &game_data).expect("constraints failed");
        let prepared_weapons =
            prepare_weapons(&request, &game_data, constraints).expect("prepare failed");
        let prepared = prepared_weapons.first().expect("expected prepared weapon");
        let aow_choice = prepared.aow_choices.first().expect("expected AoW choice");

        assert!(
            game_data
                .weapon_passive(prepared.weapon.weapon_id)
                .buildup
                .bleed
                > 0.0
        );
        assert!(prepared.weapon.scaling[STAT_ARC] > 0.0);
        assert_eq!(
            stat_can_increase_bleed_for_choice(prepared, aow_choice, &game_data, STAT_ARC),
            game_data.rules.status_buildup_scales,
            "unexpected {profile} bleed relevance"
        );
    }
}

#[test]
fn bleed_relevance_prunes_non_bleed_status_distributions() {
    let game_data = load_data();
    let mut request = broad_request();
    request.weapon_name = Some("Erdsteel Dagger".to_string());
    request.affinity = Some("Poison".to_string());
    request.aow_name = Some("Quickstep".to_string());
    request.objective = OptimizeObjective::BleedThenAr;
    let constraints = build_combat_constraints(&request, &game_data).expect("constraints failed");
    let prepared_weapons =
        prepare_weapons(&request, &game_data, constraints).expect("prepare failed");
    let prepared = prepared_weapons.first().expect("expected prepared weapon");
    let aow_choice = prepared
        .aow_choices
        .first()
        .expect("expected Quickstep choice");
    assert_eq!(aow_choice.skill_name, Some("Quickstep"));

    let active = active_stats_for_choice(prepared, aow_choice, &game_data);
    assert!(!active[STAT_ARC]);
    let narrowed = RelevantStatSearch::new(&request, constraints, prepared, active)
        .expect("expected narrowed search");

    let mut previous_active = active;
    previous_active[STAT_ARC] = true;
    let previous = RelevantStatSearch::new(&request, constraints, prepared, previous_active)
        .expect("expected previous search");

    assert!(narrowed.candidate_count < previous.candidate_count);
}

#[test]
fn aow_override_rows_contribute_relevant_stats() {
    let game_data = load_data();
    let mask = active_mask_for(
        &game_data,
        "Giant-Crusher",
        "Heavy",
        OptimizeObjective::AowFirstHit,
        Some("Prelate's Charge"),
    );

    assert!(
        mask[STAT_FAI],
        "expected fire override attack rows to activate FAI scaling"
    );
}

#[test]
fn requirement_only_inactive_stats_are_preserved() {
    let game_data = load_data();
    let mut request = base_request();
    request.class_name = "Wretch".to_string();
    request.character_level = 20;
    request.current_stats = Stats {
        vig: 10,
        mnd: 10,
        end: 10,
        str: 10,
        dex: 10,
        int: 10,
        fai: 10,
        arc: 10,
    };
    request.weapon_name = Some("Uchigatana".to_string());
    request.affinity = Some("Heavy".to_string());
    request.aow_name = Some("Unsheathe".to_string());
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;
    request.exact_upgrade = true;
    request.top_k = 1;

    let results = optimize(&request, &game_data).expect("optimizer failed");
    assert!(!results.is_empty());
    assert!(results[0].stats.dex >= 15);
}

#[test]
fn exact_locks_override_relevant_stat_pruning() {
    let game_data = load_data();
    let mut request = base_request();
    request.character_level = 31;
    request.weapon_name = Some("Uchigatana".to_string());
    request.affinity = Some("Heavy".to_string());
    request.aow_name = Some("Unsheathe".to_string());
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;
    request.exact_upgrade = true;
    request.locked_combat_stats[STAT_FAI] = Some(30);
    request.top_k = 1;

    let results = optimize(&request, &game_data).expect("optimizer failed");
    assert!(!results.is_empty());
    assert_eq!(results[0].stats.fai, 30);
}

#[test]
fn prepared_search_estimate_uses_relevant_stat_counts() {
    let game_data = load_data();
    let mut request = broad_request();
    request.weapon_type_key = Some("Katana".to_string());
    request.top_k = 5;

    let constraints = build_combat_constraints(&request, &game_data).expect("constraints failed");
    let broad_stat_count = count_stat_candidates(constraints);
    let prepared_weapons =
        prepare_weapons(&request, &game_data, constraints).expect("prepare failed");
    let broad_slots: u64 = prepared_weapons
        .iter()
        .map(|prepared| (prepared.upgrades.len() * prepared.aow_choices.len()) as u64)
        .sum();
    let broad_combinations = broad_stat_count.saturating_mul(broad_slots);
    let estimate = prepare_search(&request, &game_data)
        .expect("search preparation failed")
        .estimate();

    assert_eq!(estimate.weapon_candidates, prepared_weapons.len());
    assert!(estimate.combinations < broad_combinations);
    assert!(estimate.stat_candidates < broad_stat_count.saturating_mul(broad_slots));
    assert!(
        !optimize(&request, &game_data)
            .expect("optimizer failed")
            .is_empty()
    );
}

#[test]
fn prepared_search_stops_before_preparation_when_cancelled() {
    let game_data = load_data();
    let error = prepare_search_with_cancel(&broad_request(), &game_data, || false)
        .expect_err("cancelled preparation must fail closed");
    assert_eq!(error, SearchError::Cancelled);
}

#[test]
fn optimize_keeps_one_result_per_weapon_setup() {
    let game_data = load_data();
    let mut request = base_request();
    request.character_level = 148;
    request.weapon_name = Some("Lizard Greatsword".to_string());
    request.affinity = Some("Keen".to_string());
    request.aow_name = Some("Seppuku".to_string());
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;
    request.exact_upgrade = true;
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;
    request.two_handing = true;
    request.top_k = 50;

    let results = optimize(&request, &game_data).expect("optimizer failed");

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].weapon_name, "Lizard Greatsword");
    assert_eq!(results[0].affinity, "Keen");
    assert_eq!(results[0].aow_name.as_deref(), Some("Seppuku"));
    assert_eq!(results[0].upgrade, 25);
}

#[test]
fn exact_stat_locks_reject_unallocatable_remaining_points() {
    let game_data = load_data();
    let mut request = base_request();
    request.character_level = 10;
    request.locked_combat_stats = [Some(12), Some(15), Some(9), Some(8), Some(8)];

    let err = optimize(&request, &game_data).expect_err("expected exact-lock budget error");
    assert!(err.contains("level-ups with nowhere to go"));
    assert!(err.contains("Unlock a stat or lower the level"));
}

#[test]
fn stat_floor_errors_name_the_stat_in_plain_words() {
    let game_data = load_data();
    let mut below = base_request();
    below.min_combat_stats[STAT_DEX] = 20;
    below.locked_combat_stats[STAT_DEX] = Some(18);
    let err = optimize(&below, &game_data)
        .expect_err("expected exact-below-minimum error")
        .to_string();
    assert!(
        err.starts_with("Exact DEX 18 is below the lowest DEX this build allows (20"),
        "{err}"
    );

    let mut short = base_request();
    short.min_combat_stats[STAT_STR] = 99;
    let err = optimize(&short, &game_data)
        .expect_err("expected floor budget error")
        .to_string();
    assert!(
        err.contains("need") && err.contains("Raise the level or lower those stats"),
        "{err}"
    );
    assert!(!err.contains("combat stat"), "{err}");
}

#[test]
fn optimize_rejects_stat_caps_above_99() {
    let game_data = load_data();

    let mut current = base_request();
    current.current_stats.str = 100;
    let err = optimize(&current, &game_data).expect_err("expected current stat cap error");
    assert!(err.contains("STR must be at most 99"));

    let mut minimum = base_request();
    minimum.min_combat_stats[STAT_STR] = 100;
    let err = optimize(&minimum, &game_data).expect_err("expected minimum stat cap error");
    assert!(err.contains("Minimum STR must be at most 99"));

    let mut locked = base_request();
    locked.locked_combat_stats[STAT_STR] = Some(100);
    let err = optimize(&locked, &game_data).expect_err("expected locked stat cap error");
    assert!(err.contains("Exact STR must be at most 99"));
}

#[test]
fn available_upgrades_skips_sparse_reinforce_levels() {
    let mut game_data = load_data();
    let weapon = game_data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Uchigatana" && weapon.affinity == "Keen")
        .expect("missing weapon")
        .clone();
    let levels = &mut game_data.reinforce[usize::from(weapon.reinforce_type)];
    assert!(levels[5].take().is_some());

    let mut request = base_request();
    request.exact_upgrade = false;
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;
    let upgrades = available_upgrades(&weapon, &request, &game_data).expect("expected upgrades");

    assert!(upgrades.contains(&4));
    assert!(!upgrades.contains(&5));
    assert!(upgrades.contains(&6));
}

#[test]
fn fixed_upgrade_rejects_missing_sparse_reinforce_level() {
    let mut game_data = load_data();
    let weapon = game_data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Uchigatana" && weapon.affinity == "Keen")
        .expect("missing weapon")
        .clone();
    let levels = &mut game_data.reinforce[usize::from(weapon.reinforce_type)];
    assert!(levels[5].take().is_some());

    let mut request = base_request();
    request.standard_max_upgrade = 5;
    request.somber_max_upgrade = 5;
    request.exact_upgrade = true;

    assert!(available_upgrades(&weapon, &request, &game_data).is_none());
}

#[test]
fn exact_upgrade_uses_weapon_class_caps() {
    let game_data = load_data();
    let standard_weapon = game_data
        .weapons
        .iter()
        .find(|weapon| {
            !weapon.is_somber && weapon.name == "Uchigatana" && weapon.affinity == "Keen"
        })
        .expect("missing standard weapon");
    let somber_weapon = game_data
        .weapons
        .iter()
        .find(|weapon| weapon.is_somber)
        .expect("missing somber weapon");
    let mut request = broad_request();
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;
    request.exact_upgrade = true;

    assert_eq!(
        available_upgrades(standard_weapon, &request, &game_data).expect("standard upgrades"),
        vec![25],
    );
    assert_eq!(
        available_upgrades(somber_weapon, &request, &game_data).expect("somber upgrades"),
        vec![10],
    );
}

#[test]
fn separate_profiles_cap_each_reinforcement_group_by_its_own_field() {
    let data = load_data();
    assert!(data.rules.separate_upgrade_caps);
    let mut request = base_request();
    request.standard_max_upgrade = 20;
    request.somber_max_upgrade = 7;

    assert_eq!(request.upgrade_cap(false, &data.rules), 20);
    assert_eq!(request.upgrade_cap(true, &data.rules), 7);
    assert_eq!(data.rules.max_upgrade(false), 25);
    assert_eq!(data.rules.max_upgrade(true), 10);

    request.set_upgrade_cap(true, 4, &data.rules);
    assert_eq!(
        (request.standard_max_upgrade, request.somber_max_upgrade),
        (20, 4)
    );
    request.set_upgrade_cap(false, 9, &data.rules);
    assert_eq!(
        (request.standard_max_upgrade, request.somber_max_upgrade),
        (9, 4)
    );
}

#[test]
fn single_path_profiles_use_the_standard_cap_for_every_weapon() {
    let data = load_convergence_data();
    assert!(!data.rules.separate_upgrade_caps);
    let mut request = base_request();
    request.standard_max_upgrade = 3;
    request.somber_max_upgrade = 15;

    assert_eq!(request.upgrade_cap(false, &data.rules), 3);
    assert_eq!(request.upgrade_cap(true, &data.rules), 3);
    assert_eq!(data.rules.max_upgrade(true), data.rules.max_upgrade(false));

    request.set_upgrade_cap(true, 6, &data.rules);
    assert_eq!(
        (request.standard_max_upgrade, request.somber_max_upgrade),
        (6, 6)
    );
    request.set_upgrade_cap(false, 2, &data.rules);
    assert_eq!(
        (request.standard_max_upgrade, request.somber_max_upgrade),
        (2, 2)
    );
}

#[test]
fn single_path_search_ignores_a_disagreeing_somber_cap() {
    let data = load_convergence_data();
    let somber_weapon = data
        .weapons
        .iter()
        .find(|weapon| weapon.is_somber && data.weapon_ar_supported(weapon))
        .expect("Convergence has a somber weapon");
    let mut request = broad_request();
    request.standard_max_upgrade = 3;
    request.somber_max_upgrade = 15;
    request.exact_upgrade = true;

    assert_eq!(
        available_upgrades(somber_weapon, &request, &data).expect("somber upgrades"),
        vec![3],
    );
}

#[test]
fn somber_only_exact_uses_somber_cap_not_standard_cap() {
    let game_data = load_data();
    let mut request = broad_request();
    request.somber_filter = SomberFilter::SomberOnly;
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;
    request.exact_upgrade = true;
    request.top_k = 25;

    let results = optimize(&request, &game_data).expect("optimizer failed");
    assert!(!results.is_empty());
    assert!(results.iter().all(|result| result.is_somber));
    assert!(results.iter().all(|result| result.upgrade == 10));
}

#[test]
fn optimize_rejects_seppuku_on_cold_affinity() {
    let game_data = load_data();
    let mut request = base_request();
    request.affinity = Some("Cold".to_string());
    request.aow_name = Some("Seppuku".to_string());
    request.objective = OptimizeObjective::BleedThenAr;

    let results = optimize(&request, &game_data).expect("optimizer failed");
    assert!(results.is_empty());
}

#[test]
fn open_aow_ranking_is_not_worse_than_a_locked_legal_choice() {
    let data = load_data();
    for (weapon, affinity, objective, skill) in [
        (
            "Caestus",
            "Standard",
            OptimizeObjective::MaxPhysicalAr,
            "Flaming Strike",
        ),
        (
            "Dueling Shield",
            "Standard",
            OptimizeObjective::MaxPhysicalAr,
            "Flaming Strike",
        ),
        (
            "Star Fist",
            "Occult",
            OptimizeObjective::MaxAr,
            "Hoarah Loux's Earthshaker",
        ),
    ] {
        let mut request = base_request();
        request.class_name = "Wretch".to_string();
        request.current_stats = Stats {
            vig: 10,
            mnd: 10,
            end: 10,
            str: 50,
            dex: 50,
            int: 50,
            fai: 50,
            arc: 50,
        };
        request.character_level = request.current_stats.sum_all_8() - 79;
        request.locked_combat_stats = request.current_stats.combat_array().map(Some);
        request.weapon_name = Some(weapon.to_string());
        request.affinity = Some(affinity.to_string());
        request.objective = objective;
        request.standard_max_upgrade = 0;
        request.somber_max_upgrade = 0;
        request.exact_upgrade = true;
        request.top_k = 1;
        let open = optimize(&request, &data).unwrap();
        request.aow_name = Some(skill.to_string());
        let locked = optimize(&request, &data).unwrap();
        assert_eq!(open.len(), 1, "{weapon}");
        assert_eq!(locked.len(), 1, "{weapon}");
        assert!(
            !better_result(&locked[0], &open[0]),
            "{weapon}: open={:?}, locked={:?}",
            open[0],
            locked[0]
        );
    }
}

#[test]
fn no_skill_filter_matches_the_explicit_lock() {
    let data = load_data();
    let mut request = base_request();
    request.weapon_name = Some("Buckler".to_string());
    request.affinity = Some("Standard".to_string());
    request.aow_name = Some("No Skill".to_string());
    let locked = optimize(&request, &data).unwrap();
    assert!(!locked.is_empty());
    request.aow_name = None;
    request.filters = vec![StableFilter {
        dimension: FilterDimension::Aow,
        id: "aow:10".to_string(),
        mode: FilterMode::Include,
    }];
    let filtered = optimize(&request, &data).unwrap();
    assert_eq!(filtered.len(), locked.len());
    for (actual, expected) in filtered.iter().zip(&locked) {
        assert_eq!(actual.aow_id, Some(10));
        assert_eq!(actual.exact_key, expected.exact_key);
        assert_eq!(actual.score, expected.score);
        assert_eq!(actual.upgrade, expected.upgrade);
    }
}

#[test]
fn no_applied_ash_preserves_native_skills_without_inventing_infusions() {
    for data in [load_data(), load_convergence_data()] {
        let mut request = base_request();
        request.filters = vec![StableFilter {
            dimension: FilterDimension::Aow,
            id: "aow:none".to_string(),
            mode: FilterMode::Include,
        }];
        for weapon in &data.weapons {
            let choices = resolve_aow_choices(weapon, &request, &data)
                .unwrap()
                .unwrap_or_default();
            if weapon.affinity == "Standard" {
                assert_eq!(choices.len(), 1, "{} / {}", data.profile_id, weapon.name);
                if weapon.native_skill_name.is_some() {
                    assert_eq!(choices[0].skill_id, weapon.native_skill_id);
                }
                assert!(choices[0].no_applied_ash);
            } else {
                assert!(
                    choices.is_empty(),
                    "{} / {} / {}",
                    data.profile_id,
                    weapon.name,
                    weapon.affinity
                );
            }
        }
    }
    let data = load_data();
    let mut request = base_request();
    request.filters = vec![StableFilter {
        dimension: FilterDimension::Aow,
        id: "aow:none".to_string(),
        mode: FilterMode::Exclude,
    }];
    for (name, skill, expected) in [
        ("Rivers of Blood", "Corpse Piler", false),
        ("Uchigatana", "Unsheathe", true),
    ] {
        let weapon = data
            .weapons
            .iter()
            .find(|weapon| weapon.name == name && weapon.affinity == "Standard")
            .unwrap();
        request.aow_name = Some(skill.to_string());
        let choices = resolve_aow_choices(weapon, &request, &data)
            .unwrap()
            .unwrap_or_default();
        assert_eq!(!choices.is_empty(), expected, "{name}");
        assert!(choices.iter().all(|choice| !choice.no_applied_ash));
        request.filters[0].mode = FilterMode::Include;
        let choices = resolve_aow_choices(weapon, &request, &data)
            .unwrap()
            .unwrap();
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].skill_name, Some(skill));
        request.filters[0].mode = FilterMode::Exclude;
    }
}

#[test]
fn paired_weapon_two_handing_does_not_inflate_ar() {
    let game_data = load_data();
    let mut one_hand = base_request();
    one_hand.class_name = "Wretch".to_string();
    one_hand.character_level = 64;
    one_hand.current_stats = Stats {
        vig: 10,
        mnd: 10,
        end: 10,
        str: 68,
        dex: 15,
        int: 10,
        fai: 10,
        arc: 10,
    };
    one_hand.weapon_name = Some("Iron Ball".to_string());
    one_hand.affinity = Some("Heavy".to_string());
    one_hand.aow_name = None;
    one_hand.standard_max_upgrade = 25;
    one_hand.somber_max_upgrade = 10;
    one_hand.exact_upgrade = true;
    one_hand.locked_combat_stats = [Some(68), Some(15), Some(10), Some(10), Some(10)];
    one_hand.two_handing = false;

    let mut two_hand = one_hand.clone();
    two_hand.two_handing = true;

    let one_hand_results = optimize(&one_hand, &game_data).expect("optimizer failed");
    let two_hand_results = optimize(&two_hand, &game_data).expect("optimizer failed");
    assert!(!one_hand_results.is_empty());
    assert!(!two_hand_results.is_empty());
    assert!((one_hand_results[0].ar.total() - two_hand_results[0].ar.total()).abs() < 0.001);
}

#[test]
fn handling_specific_routes_follow_the_request_in_search_and_reusable_evaluation() {
    let data = load_data();
    for threads in [1, 2] {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| {
                for (weapon, skill, one_hand_damage, two_hand_damage) in [
                    ("Longsword", "War Cry", 495.67654, 552.00244),
                    ("Longsword", "Barbaric Roar", 666.9868, 739.94965),
                    ("Sword of Milos", "Shriek of Milos", 809.5576, 876.6309),
                ] {
                    for two_handing in [false, true] {
                        let mut request = base_request();
                        request.class_name = "Wretch".into();
                        request.current_stats = Stats {
                            vig: 10,
                            mnd: 10,
                            end: 10,
                            str: 20,
                            dex: 30,
                            int: 30,
                            fai: 20,
                            arc: 20,
                        };
                        request.character_level = 71;
                        request.weapon_name = Some(weapon.into());
                        request.affinity = Some("Standard".into());
                        request.aow_name = Some(skill.into());
                        request.standard_max_upgrade = 0;
                        request.somber_max_upgrade = 0;
                        request.exact_upgrade = true;
                        request.two_handing = two_handing;
                        request.top_k = 1;
                        request.locked_combat_stats =
                            request.current_stats.combat_array().map(Some);
                        let expected_route = if two_handing {
                            "2h_charged"
                        } else {
                            "1h_charged"
                        };
                        for objective in
                            [OptimizeObjective::MaxAr, OptimizeObjective::AowFullSequence]
                        {
                            request.objective = objective;
                            let expected_damage = if two_handing {
                                two_hand_damage
                            } else {
                                one_hand_damage
                            };
                            let evaluator =
                                prepare_loadout_evaluator_with_cancel(&request, &data, || true)
                                    .unwrap();
                            for rows in [
                                optimize(&request, &data).unwrap(),
                                evaluator.evaluate_with_cancel(&request, || true).unwrap(),
                            ] {
                                let row = &rows[0];
                                assert_eq!(
                                    row.aow_route.as_ref().unwrap().route_id,
                                    expected_route,
                                    "{weapon}/{skill}/{objective:?}/threads={threads}"
                                );
                                assert!(
                                    (row.aow_full_sequence_damage - expected_damage).abs() < 0.001,
                                    "{weapon}/{skill}: {} != {expected_damage}",
                                    row.aow_full_sequence_damage
                                );
                            }
                            if objective == OptimizeObjective::MaxAr {
                                for point in evaluator
                                    .evaluate_ar_bleed_frontier_with_cancel(&request, || true)
                                    .unwrap()
                                {
                                    assert_eq!(
                                        point.result.aow_route.unwrap().route_id,
                                        expected_route
                                    );
                                }
                            }
                        }
                        request.exact_upgrade = false;
                        let series =
                            prepare_upgrade_series_evaluator_with_cancel(&request, &data, || true)
                                .unwrap()
                                .evaluate_with_cancel(&request, 0, || true)
                                .unwrap();
                        assert_eq!(
                            series[0].aow_route.as_ref().unwrap().route_id,
                            expected_route
                        );

                        request.exact_upgrade = true;
                        request.locked_combat_stats = [None; COMBAT_STAT_COUNT];
                        request.character_level += 3;
                        let rows = optimize(&request, &data).unwrap();
                        assert_eq!(rows[0].aow_route.as_ref().unwrap().route_id, expected_route);
                    }
                }
            });
    }
}

#[test]
fn route_handling_preserves_paired_weapons_and_unconditioned_skills() {
    let data = load_data();
    let mut request = broad_request();
    request.current_stats = stats_with_combat(request.current_stats, [40; COMBAT_STAT_COUNT]);
    request.character_level = request.current_stats.sum_all_8() - 79;
    request.locked_combat_stats = request.current_stats.combat_array().map(Some);
    request.weapon_name = Some("Iron Ball".into());
    request.affinity = Some("Standard".into());
    request.aow_name = Some("War Cry".into());
    request.objective = OptimizeObjective::AowFullSequence;
    request.top_k = 1;
    let mut results = Vec::new();
    for two_handing in [false, true] {
        request.two_handing = two_handing;
        let result = optimize(&request, &data).unwrap().remove(0);
        assert_eq!(
            result.aow_route.as_ref().unwrap().route_id,
            if two_handing {
                "2h_charged"
            } else {
                "1h_charged"
            }
        );
        results.push(result);
    }
    // Paired handling chooses its own moveset without granting a Strength bonus.
    assert_eq!(results[0].ar.total(), results[1].ar.total());

    request.weapon_name = Some("Claymore".into());
    request.aow_name = Some("Lion's Claw".into());
    for two_handing in [false, true] {
        request.two_handing = two_handing;
        let result = optimize(&request, &data).unwrap().remove(0);
        assert_eq!(result.aow_route.unwrap().route_id, "full");
    }
}

#[test]
fn two_handed_requirement_scan_matches_closed_form() {
    for requirement in 0..=99 {
        let closed_form = ((u16::from(requirement) * 2).div_ceil(3)) as u8;
        assert_eq!(
            minimum_str_for_requirement(requirement, true, false),
            closed_form
        );
    }
}

#[test]
fn paired_weapon_two_handing_does_not_reduce_requirements() {
    let game_data = load_data();
    let mut request = base_request();
    request.class_name = "Wretch".to_string();
    request.weapon_name = Some("Starscourge Greatsword".to_string());
    request.affinity = Some("Standard".to_string());
    request.aow_name = None;
    request.character_level = 24;
    request.current_stats = Stats {
        vig: 10,
        mnd: 10,
        end: 10,
        str: 26,
        dex: 12,
        int: 15,
        fai: 10,
        arc: 10,
    };
    request.standard_max_upgrade = 10;
    request.somber_max_upgrade = 10;
    request.exact_upgrade = true;
    request.locked_combat_stats = [Some(26), Some(12), Some(15), Some(10), Some(10)];
    request.two_handing = true;

    let results = optimize(&request, &game_data).expect("optimizer failed");
    assert!(results.is_empty());
}

#[test]
fn wasted_points_on_zero_scaling_stats_are_filtered() {
    let game_data = load_data();
    let weapon = game_data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Sword Lance" && weapon.affinity == "Magic")
        .expect("missing weapon");
    let mut request = base_request();
    request.weapon_name = Some("Sword Lance".to_string());
    request.affinity = Some("Magic".to_string());
    request.aow_name = Some("Glintstone Pebble".to_string());
    request.current_stats = Stats {
        vig: 40,
        mnd: 11,
        end: 20,
        str: 21,
        dex: 15,
        int: 40,
        fai: 8,
        arc: 8,
    };
    request.character_level = 86;
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;
    request.exact_upgrade = true;
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;
    request.top_k = 10;
    let constraints = build_combat_constraints(&request, &game_data).expect("constraints failed");
    let prepared_weapons =
        prepare_weapons(&request, &game_data, constraints).expect("prepare failed");
    let prepared = prepared_weapons
        .iter()
        .find(|prepared| prepared.weapon.weapon_id == weapon.weapon_id)
        .expect("missing prepared weapon");
    let search = relevant_stat_search(
        &request,
        &game_data,
        constraints,
        prepared,
        &prepared.aow_choices[0],
    )
    .expect("expected relevant stat search");
    assert!(!search.active[STAT_FAI]);
    assert!(!search.active[STAT_ARC]);
    assert!(search.candidate_count < count_stat_candidates(constraints));

    let results = optimize(&request, &game_data).expect("optimizer failed");
    assert!(!results.is_empty());
    assert!(
        results
            .iter()
            .all(|row| row.stats.fai == 8 && row.stats.arc == 8)
    );
}

#[test]
fn compact_compatibility_preserves_every_pre_migration_pair() {
    use sha2::{Digest, Sha256};
    for (data, expected_digest) in [
        (
            load_data(),
            "37b50bc76ea2265f17f8c4d2bad50ffaba2afc65c346ae9fd5d5edbae8021bb3",
        ),
        // Convergence 3.0.3.0 postdates the pair table; this locks the compact rule's pairs.
        (
            load_convergence_data(),
            "b8b20c8474ed19764eb6af42e51cc764ff50668ce461dcd215c3d473d69b6fc5",
        ),
    ] {
        assert!(
            data.aows
                .iter()
                .all(|aow| ![117, 223, 303].contains(&aow.aow_id))
        );
        let mut pairs = Vec::new();
        for weapon in &data.weapons {
            for aow in &data.aows {
                let expected = weapon.can_change_aow
                    && aow
                        .valid_affinities
                        .split('|')
                        .any(|affinity| affinity == weapon.affinity)
                    && weapon
                        .weapon_type_keys
                        .split('|')
                        .filter(|key| !key.is_empty())
                        .any(|key| {
                            aow.valid_weapon_types
                                .split('|')
                                .any(|allowed| allowed == key)
                        });
                assert_eq!(data.aow_compatible_with_weapon(aow, weapon), expected);
                if expected {
                    pairs.push((aow.aow_id, weapon.weapon_id));
                }
            }
        }
        pairs.sort_unstable();
        let mut digest = Sha256::new();
        for (ash, weapon) in pairs {
            digest.update(format!("{ash}:{weapon}\n"));
        }
        assert_eq!(
            crate::snapshot::lower_hex(&digest.finalize()),
            expected_digest,
            "{}",
            data.profile_id
        );
    }
}

#[test]
fn native_skills_cannot_bypass_infusion_rules() {
    let data = load_data();
    let mut request = base_request();
    for (name, skill) in [
        ("Godskin Peeler", "Black Flame Tornado"),
        ("Prelate's Inferno Crozier", "Prelate's Charge"),
    ] {
        for affinity in [
            "Lightning",
            "Sacred",
            "Magic",
            "Cold",
            "Poison",
            "Blood",
            "Occult",
        ] {
            let weapon = data
                .weapons
                .iter()
                .find(|weapon| weapon.name == name && weapon.affinity == affinity)
                .unwrap();
            assert!(!data.native_skill_compatible_with_weapon(weapon));
            for objective in [
                OptimizeObjective::MaxAr,
                OptimizeObjective::MaxPhysicalAr,
                OptimizeObjective::BleedThenAr,
                OptimizeObjective::AowFirstHit,
                OptimizeObjective::AowFullSequence,
            ] {
                request.objective = objective;
                request.aow_name = Some(skill.to_string());
                assert!(
                    resolve_aow_choices(weapon, &request, &data)
                        .unwrap()
                        .is_none()
                );
                request.aow_name = None;
                let choices = resolve_aow_choices(weapon, &request, &data)
                    .unwrap()
                    .unwrap_or_default();
                assert!(
                    choices
                        .iter()
                        .all(|choice| choice.skill_name != Some(skill))
                );
            }
        }
    }
}

#[test]
fn native_only_skills_can_be_searched_with_weapon_unlocked() {
    let data = load_data();
    let mut request = base_request();
    request.weapon_name = None;
    request.affinity = None;
    request.standard_max_upgrade = 0;
    request.somber_max_upgrade = 0;
    for (skill, expected_weapon) in [
        ("Firebreather", "Steel-Wire Torch"),
        ("Buckler Parry", "Buckler"),
    ] {
        request.aow_name = Some(skill.to_string());
        let constraints = build_combat_constraints(&request, &data).unwrap();
        let weapons = prepare_weapons(&request, &data, constraints).unwrap();
        assert!(!weapons.is_empty());
        assert!(
            weapons
                .iter()
                .all(|prepared| prepared.weapon.name == expected_weapon
                    && prepared.weapon.affinity == "Standard")
        );
    }
}

#[test]
fn mounting_and_native_skill_regressions() {
    for (data, cases) in [
        (
            load_data(),
            vec![
                ("Icerind Hatchet", "Standard", "Flaming Strike", false),
                ("Shortbow", "Standard", "Rain of Arrows", true),
                (
                    "Firespark Perfume Bottle",
                    "Standard",
                    "Rolling Sparks",
                    true,
                ),
                ("Dueling Shield", "Flame Art", "Flaming Strike", true),
                ("Brass Shield", "Fire", "Flaming Strike", false),
                ("Buckler", "Standard", "Buckler Parry", true),
                ("Buckler", "Blood", "Buckler Parry", false),
                ("Steel-Wire Torch", "Standard", "Firebreather", true),
                ("Uchigatana", "Keen", "Firebreather", false),
                ("Rivers of Blood", "Standard", "Corpse Piler", true),
            ],
        ),
        (
            load_convergence_data(),
            vec![("Dueling Shield", "Night", "Flaming Strike", true)],
        ),
    ] {
        let mut request = base_request();
        request.objective = OptimizeObjective::MaxAr;
        for (name, affinity, skill, expected) in cases {
            let weapon = data
                .weapons
                .iter()
                .find(|weapon| weapon.name == name && weapon.affinity == affinity)
                .unwrap();
            request.aow_name = Some(skill.to_string());
            let accepted =
                resolve_aow_choices(weapon, &request, &data).is_ok_and(|choices| choices.is_some());
            assert_eq!(accepted, expected, "{name} / {affinity} / {skill}");
        }
    }
}

#[test]
fn compact_compatibility_rejects_forbidden_affinities() {
    let game_data = load_data();
    let cold_uchi = game_data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Uchigatana" && weapon.affinity == "Cold")
        .expect("missing cold uchigatana");
    let fire_uchi = game_data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Uchigatana" && weapon.affinity == "Fire")
        .expect("missing fire uchigatana");
    let blood_uchi = game_data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Uchigatana" && weapon.affinity == "Blood")
        .expect("missing blood uchigatana");
    let seppuku = game_data
        .aows
        .iter()
        .find(|aow| aow.name == "Seppuku")
        .expect("missing seppuku");

    assert!(!game_data.aow_compatible_with_weapon(seppuku, cold_uchi));
    assert!(!game_data.aow_compatible_with_weapon(seppuku, fire_uchi));
    assert!(game_data.aow_compatible_with_weapon(seppuku, blood_uchi));
}

#[test]
fn bleed_then_ar_uses_innate_weapon_buildup() {
    let game_data = load_data();
    let mut request = base_request();
    request.weapon_name = Some("Rivers of Blood".to_string());
    request.affinity = Some("Standard".to_string());
    request.aow_name = None;
    request.objective = OptimizeObjective::BleedThenAr;
    request.standard_max_upgrade = 10;
    request.somber_max_upgrade = 10;
    request.exact_upgrade = true;
    request.current_stats = Stats {
        vig: 40,
        mnd: 11,
        end: 20,
        str: 12,
        dex: 20,
        int: 9,
        fai: 8,
        arc: 20,
    };
    request.character_level = 61;

    let results = optimize(&request, &game_data).expect("optimizer failed");
    assert!(!results.is_empty());
    assert!(results[0].bleed_buildup >= 50.0);
    assert_eq!(results[0].score, results[0].bleed_buildup);
}

#[test]
fn bleed_then_ar_prefers_higher_bleed_over_higher_ar() {
    let high_ar = test_result(1, 25, 900.0, 40.0);
    let high_bleed = test_result(2, 25, 500.0, 60.0);

    assert!(better_result(&high_bleed, &high_ar));
    assert!(!better_result(&high_ar, &high_bleed));
}

#[test]
fn bleed_then_ar_equal_bleed_falls_through_to_higher_ar() {
    let low_ar = test_result(1, 25, 500.0, 60.0);
    let high_ar = test_result(2, 25, 900.0, 60.0);

    assert!(better_result(&high_ar, &low_ar));
    assert!(!better_result(&low_ar, &high_ar));
}

#[test]
fn exact_compare_preserves_close_scores_that_share_a_float_projection() {
    let low = test_result(1, 25, 500.0, 1.0);
    let mut high = test_result(2, 25, 500.0, 1.0);
    high.exact_key.score += ExactRational::new(
        num_bigint::BigInt::from(1_u8),
        num_bigint::BigInt::from(67_108_864_u64),
    );

    assert_eq!(project(&high.exact_key.score).unwrap(), low.score);
    assert_eq!(high.score, low.score);
    assert_eq!(high.compare_numeric(&low), std::cmp::Ordering::Greater);
    assert!(better_result(&high, &low));
}

#[test]
fn aow_first_hit_damage_is_loaded_and_scored() {
    let game_data = load_data();
    let mut request = base_request();
    request.weapon_name = Some("Sword Lance".to_string());
    request.affinity = Some("Magic".to_string());
    request.aow_name = Some("Glintstone Pebble".to_string());
    request.objective = OptimizeObjective::AowFirstHit;
    request.current_stats = Stats {
        vig: 40,
        mnd: 11,
        end: 20,
        str: 21,
        dex: 15,
        int: 40,
        fai: 8,
        arc: 8,
    };
    request.character_level = 84;
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;
    request.exact_upgrade = true;
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;

    let results = optimize(&request, &game_data).expect("optimizer failed");
    assert!(!results.is_empty());
    assert!(results[0].aow_first_hit_damage > 0.0);
    assert!(results[0].aow_full_sequence_damage >= results[0].aow_first_hit_damage);
    assert_eq!(results[0].score, results[0].aow_first_hit_damage);
    let route = results[0].aow_route.as_ref().expect("selected AoW route");
    assert!(!route.route_label.is_empty());
    assert!(!route.actions.is_empty());
    assert!(route.actions.iter().any(|action| !action.hits.is_empty()));
    assert!(route.total_stamina_cost >= 0.0);
}

#[test]
fn seppuku_weapon_buff_affects_ar_and_bleed() {
    let game_data = load_data();
    let mut request = base_request();
    request.weapon_name = Some("Uchigatana".to_string());
    request.affinity = Some("Blood".to_string());
    request.current_stats = Stats {
        vig: 12,
        mnd: 11,
        end: 13,
        str: 12,
        dex: 15,
        int: 9,
        fai: 8,
        arc: 45,
    };
    request.character_level = 46;
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;
    request.exact_upgrade = true;
    request.locked_combat_stats = [Some(12), Some(15), Some(9), Some(8), Some(45)];
    request.objective = OptimizeObjective::MaxAr;
    request.aow_name = Some("Double Slash".to_string());

    let base_results = optimize(&request, &game_data).expect("optimizer failed");
    assert!(!base_results.is_empty());

    request.aow_name = Some("Seppuku".to_string());
    let seppuku_results = optimize(&request, &game_data).expect("optimizer failed");
    assert!(!seppuku_results.is_empty());

    let base = &base_results[0];
    let buffed = &seppuku_results[0];
    assert!(buffed.ar.total() >= base.ar.total() + 29.9);
    assert!(buffed.bleed_buildup > base.bleed_buildup + 30.0);
}

#[test]
fn open_max_ar_search_considers_compatible_buff_aows() {
    let game_data = load_data();
    let mut request = base_request();
    request.weapon_name = Some("Uchigatana".to_string());
    request.affinity = Some("Blood".to_string());
    request.current_stats = Stats {
        vig: 12,
        mnd: 11,
        end: 13,
        str: 12,
        dex: 15,
        int: 9,
        fai: 8,
        arc: 45,
    };
    request.character_level = 46;
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;
    request.exact_upgrade = true;
    request.locked_combat_stats = [Some(12), Some(15), Some(9), Some(8), Some(45)];
    request.objective = OptimizeObjective::MaxAr;

    let open_results = optimize(&request, &game_data).expect("open optimizer failed");
    assert!(!open_results.is_empty());
    assert_eq!(open_results[0].aow_name.as_deref(), Some("Seppuku"));

    request.aow_name = Some("Seppuku".to_string());
    let locked_results = optimize(&request, &game_data).expect("locked optimizer failed");
    assert!(!locked_results.is_empty());
    assert_eq!(open_results[0].exact_key, locked_results[0].exact_key);
    assert!(
        (open_results[0].score - locked_results[0].score).abs() < 0.001,
        "expected unlocked Max AR score {} to match Seppuku score {}",
        open_results[0].score,
        locked_results[0].score
    );
}

#[test]
fn open_bleed_then_ar_matches_best_explicit_aow() {
    let game_data = load_data();
    let mut request = base_request();
    request.weapon_name = Some("Uchigatana".to_string());
    request.affinity = Some("Keen".to_string());
    request.current_stats = Stats {
        vig: 40,
        mnd: 11,
        end: 20,
        str: 12,
        dex: 15,
        int: 9,
        fai: 8,
        arc: 8,
    };
    request.character_level = 112;
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;
    request.exact_upgrade = true;
    request.locked_combat_stats = [Some(18), Some(40), Some(9), Some(8), Some(45)];
    request.objective = OptimizeObjective::BleedThenAr;

    let open_results = optimize(&request, &game_data).expect("open optimizer failed");
    assert!(!open_results.is_empty());

    let weapon = game_data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Uchigatana" && weapon.affinity == "Keen")
        .expect("missing keen uchigatana");
    let mut expected_best: Option<OptimizeResult> = None;

    for aow in game_data
        .aows
        .iter()
        .filter(|aow| game_data.aow_compatible_with_weapon(aow, weapon))
    {
        request.aow_name = Some(aow.name.clone());
        let locked_results = optimize(&request, &game_data)
            .unwrap_or_else(|_| panic!("locked optimizer failed for {}", aow.name));
        if let Some(best_row) = locked_results.first()
            && expected_best
                .as_ref()
                .map(|expected| better_result(best_row, expected))
                .unwrap_or(true)
        {
            expected_best = Some(best_row.clone());
        }
    }

    let expected_best =
        expected_best.expect("expected at least one compatible AoW for Keen Uchigatana");
    assert_eq!(open_results[0].exact_key, expected_best.exact_key);
    assert!(
        (open_results[0].score - expected_best.score).abs() < 0.001,
        "expected unlocked Bleed, then AR score {} to match best explicit score {}",
        open_results[0].score,
        expected_best.score
    );
    assert!(
        (open_results[0].ar.total() - expected_best.ar.total()).abs() < 0.001,
        "expected unlocked equal-bleed AR {} to match best explicit AR {}",
        open_results[0].ar.total(),
        expected_best.ar.total()
    );
    for (label, actual, expected) in [
        (
            "bleed",
            open_results[0].bleed_buildup,
            expected_best.bleed_buildup,
        ),
        (
            "frost",
            open_results[0].frost_buildup,
            expected_best.frost_buildup,
        ),
        (
            "poison",
            open_results[0].poison_buildup,
            expected_best.poison_buildup,
        ),
        (
            "scarlet rot",
            open_results[0].scarlet_rot_buildup,
            expected_best.scarlet_rot_buildup,
        ),
        (
            "sleep",
            open_results[0].sleep_buildup,
            expected_best.sleep_buildup,
        ),
        (
            "madness",
            open_results[0].madness_buildup,
            expected_best.madness_buildup,
        ),
        (
            "death",
            open_results[0].death_buildup,
            expected_best.death_buildup,
        ),
    ] {
        assert!(
            (actual - expected).abs() < 0.001,
            "expected {label} unlocked value {actual} to match explicit value {expected}"
        );
    }
    assert!(open_results[0].aow_name.is_some());
}

#[test]
fn bleed_only_calculator_matches_full_status_for_open_choices() {
    for (profile, game_data, upgrades, status_buildup_scales) in [
        ("Vanilla", load_data(), [0, 10, 25], true),
        ("Convergence", load_convergence_data(), [0, 7, 15], false),
    ] {
        assert_eq!(
            game_data.rules.status_buildup_scales, status_buildup_scales,
            "unexpected {profile} status scaling rule"
        );
        let (weapon_name, affinity, aow_names): (&str, &str, &[Option<&str>]) =
            if profile == "Vanilla" {
                (
                    "Uchigatana",
                    "Blood",
                    &[None, Some("Seppuku"), Some("Double Slash")],
                )
            } else {
                (
                    "Bloodstained Dagger",
                    "Standard",
                    &[None, Some("Flame of the Redmanes")],
                )
            };
        let mut request = base_request();
        request.weapon_name = Some(weapon_name.to_string());
        request.affinity = Some(affinity.to_string());
        request.objective = OptimizeObjective::BleedThenAr;
        request.current_stats.arc = 45;
        request.character_level = 150;
        request.standard_max_upgrade = upgrades[2];
        request.somber_max_upgrade = upgrades[2];
        use_profile_class(&mut request, &game_data);
        let stats = request.current_stats;

        for aow_name in aow_names {
            request.aow_name = aow_name.map(str::to_string);
            let constraints =
                build_combat_constraints(&request, &game_data).expect("constraints failed");
            let prepared_weapons = prepare_weapons(&request, &game_data, constraints)
                .expect("weapon preparation failed");
            let prepared = prepared_weapons.first().unwrap_or_else(|| {
                panic!("missing {profile} {affinity} {aow_name:?} prepared weapon")
            });

            for upgrade in upgrades {
                if !prepared.upgrades.contains(&upgrade) {
                    continue;
                }
                for aow_choice in &prepared.aow_choices {
                    let full = calculate_status_with_buffs(
                        prepared, aow_choice, upgrade, &stats, &game_data,
                    )
                    .expect("full status calculation failed");
                    let bleed = calculate_bleed_with_buffs(
                        prepared, aow_choice, upgrade, &stats, &game_data,
                    )
                    .expect("bleed status calculation failed");
                    assert_eq!(
                        bleed, full.bleed,
                        "{profile} upgrade={upgrade} AoW {:?}",
                        aow_choice.skill_name
                    );
                }
            }
        }
    }
}

#[test]
fn aow_variant_rows_match_weapon_type() {
    let game_data = load_data();
    let weapon = game_data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Uchigatana" && weapon.affinity == "Keen")
        .expect("missing keen uchigatana");
    let sword_dance = game_data
        .aows
        .iter()
        .find(|aow| aow.name == "Sword Dance")
        .expect("missing sword dance");
    let rows = select_aow_attack_rows(sword_dance.aow_id, weapon, &game_data);
    assert!(!rows.is_empty());
    assert!(
        rows.iter()
            .all(|row| row.variant_weapon_type.is_empty() || row.variant_weapon_type == "Katana")
    );
    assert!(
        rows.iter()
            .any(|row| row.raw_name.starts_with("[Katana] Sword Dance"))
    );
}

#[test]
fn lion_claw_resolves_aow_choice_for_claymore() {
    let game_data = load_data();
    let weapon = game_data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Claymore" && weapon.affinity == "Standard")
        .expect("missing claymore");
    let mut request = base_request();
    request.weapon_name = Some("Claymore".to_string());
    request.affinity = Some("Standard".to_string());
    request.aow_name = Some("Lion's Claw".to_string());
    request.objective = OptimizeObjective::AowFirstHit;
    request.current_stats = Stats {
        vig: 20,
        mnd: 15,
        end: 20,
        str: 40,
        dex: 30,
        int: 10,
        fai: 10,
        arc: 10,
    };
    request.character_level = 76;
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;
    request.exact_upgrade = true;
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;
    request.locked_combat_stats = [Some(40), Some(30), Some(10), Some(10), Some(10)];

    let choices = resolve_aow_choices(weapon, &request, &game_data).expect("resolve failed");
    let choices = choices.expect("expected choices");
    assert_eq!(choices.len(), 1);
    assert_eq!(choices[0].skill_name, Some("Lion's Claw"));
    assert!(
        !game_data
            .search_index()
            .row_set_rows(choices[0].row_set_id, &game_data)
            .is_empty(),
        "expected Lion's Claw attack rows for Claymore"
    );

    let result = optimize(&request, &game_data).expect("optimize failed");
    let route = result[0].aow_route.as_ref().expect("Lion's Claw route");
    assert_eq!(route.actions[0].hits[0].poise_damage, 33.0);
    assert_eq!(route.total_poise_damage, 33.0);
}

#[test]
fn beasts_roar_first_hit_uses_first_positive_damage_row() {
    let game_data = load_data();
    let mut request = base_request();
    request.weapon_name = Some("Antspur Rapier".to_string());
    request.affinity = Some("Blood".to_string());
    request.aow_name = Some("Beast's Roar".to_string());
    request.objective = OptimizeObjective::AowFirstHit;
    request.current_stats = Stats {
        vig: 20,
        mnd: 20,
        end: 20,
        str: 60,
        dex: 60,
        int: 60,
        fai: 60,
        arc: 60,
    };
    request.character_level = 331;
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;
    request.exact_upgrade = true;
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;

    let results = optimize(&request, &game_data).expect("optimizer failed");
    assert!(!results.is_empty());
    assert!(results[0].aow_first_hit_damage > 0.0);
    assert!(results[0].aow_full_sequence_damage >= results[0].aow_first_hit_damage);
}

#[test]
fn zero_damage_roar_has_no_results_for_damage_objective() {
    let game_data = load_data();
    let mut request = base_request();
    request.weapon_name = Some("Bandit's Curved Sword".to_string());
    request.affinity = Some("Blood".to_string());
    request.aow_name = Some("Braggart's Roar".to_string());
    request.objective = OptimizeObjective::AowFirstHit;
    request.current_stats = Stats {
        vig: 20,
        mnd: 20,
        end: 20,
        str: 60,
        dex: 60,
        int: 60,
        fai: 60,
        arc: 60,
    };
    request.character_level = 331;
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;
    request.exact_upgrade = true;
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;

    let results = optimize(&request, &game_data).expect("optimizer failed");
    assert!(results.is_empty());
}

#[test]
fn spinning_slash_placeholder_variants_match_greatsword() {
    let game_data = load_data();
    let mut request = base_request();
    request.weapon_name = Some("Bastard Sword".to_string());
    request.affinity = Some("Standard".to_string());
    request.aow_name = Some("Spinning Slash".to_string());
    request.objective = OptimizeObjective::AowFirstHit;
    request.current_stats = Stats {
        vig: 20,
        mnd: 20,
        end: 20,
        str: 60,
        dex: 60,
        int: 60,
        fai: 60,
        arc: 60,
    };
    request.character_level = 331;
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;
    request.exact_upgrade = true;
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;

    let results = optimize(&request, &game_data).expect("optimizer failed");
    assert!(!results.is_empty());
    assert!(results[0].aow_first_hit_damage > 0.0);
}

#[test]
fn somber_weapons_do_not_accept_generic_ashes_of_war() {
    let game_data = load_data();
    let halo_scythe = game_data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Halo Scythe" && weapon.affinity == "Standard")
        .expect("missing halo scythe");
    let sword_dance = game_data
        .aows
        .iter()
        .find(|aow| aow.name == "Sword Dance")
        .expect("missing sword dance");

    assert!(!game_data.aow_compatible_with_weapon(sword_dance, halo_scythe));
}

#[test]
fn somber_weapon_native_skill_damage_is_loaded_and_scored() {
    let game_data = load_data();
    let mut request = base_request();
    request.weapon_name = Some("Halo Scythe".to_string());
    request.affinity = Some("Standard".to_string());
    request.aow_name = None;
    request.objective = OptimizeObjective::AowFirstHit;
    request.current_stats = Stats {
        vig: 40,
        mnd: 11,
        end: 20,
        str: 16,
        dex: 16,
        int: 9,
        fai: 45,
        arc: 8,
    };
    request.character_level = 88;
    request.standard_max_upgrade = 10;
    request.somber_max_upgrade = 10;
    request.exact_upgrade = true;
    request.standard_max_upgrade = 10;
    request.somber_max_upgrade = 10;

    let results = optimize(&request, &game_data).expect("optimizer failed");
    assert!(!results.is_empty());
    assert_eq!(
        results[0].aow_name.as_deref(),
        Some("Miquella's Ring of Light")
    );
    assert!(results[0].aow_first_hit_damage > 0.0);
    assert!(results[0].aow_full_sequence_damage >= results[0].aow_first_hit_damage);
    assert_eq!(results[0].score, results[0].aow_first_hit_damage);
}

#[test]
fn somber_weapon_max_ar_keeps_native_skill_metrics() {
    let game_data = load_data();
    let mut request = base_request();
    request.weapon_name = Some("Halo Scythe".to_string());
    request.affinity = Some("Standard".to_string());
    request.aow_name = None;
    request.objective = OptimizeObjective::MaxAr;
    request.current_stats = Stats {
        vig: 40,
        mnd: 11,
        end: 20,
        str: 18,
        dex: 40,
        int: 9,
        fai: 26,
        arc: 45,
    };
    request.character_level = 150;
    request.standard_max_upgrade = 10;
    request.somber_max_upgrade = 10;
    request.exact_upgrade = true;
    request.standard_max_upgrade = 10;
    request.somber_max_upgrade = 10;

    let results = optimize(&request, &game_data).expect("optimizer failed");
    assert!(!results.is_empty());
    assert_eq!(
        results[0].aow_name.as_deref(),
        Some("Miquella's Ring of Light")
    );
    assert!(results[0].aow_first_hit_damage > 0.0);
    assert!(results[0].aow_full_sequence_damage > 0.0);
    let route = results[0].aow_route.as_ref().expect("selected AoW route");
    assert_eq!(results[0].aow_first_hit_damage, route.first_hit_damage);
    assert_eq!(
        results[0].aow_full_sequence_damage,
        route.total_damage.total()
    );
}

#[test]
fn utility_aow_has_no_results_for_aow_damage_objective() {
    let game_data = load_data();
    let mut request = base_request();
    request.weapon_name = Some("Buckler".to_string());
    request.affinity = Some("Standard".to_string());
    request.aow_name = Some("Parry".to_string());
    request.objective = OptimizeObjective::AowFirstHit;
    request.standard_max_upgrade = 0;
    request.somber_max_upgrade = 0;
    request.exact_upgrade = true;

    let results = optimize(&request, &game_data).expect("optimizer failed");
    assert!(results.is_empty());
}

#[test]
fn partially_modeled_aows_are_excluded_from_damage_objectives() {
    let game_data = load_data();
    let weapon = game_data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Dagger" && weapon.affinity == "Standard")
        .expect("standard Dagger");
    for objective in [
        OptimizeObjective::AowFirstHit,
        OptimizeObjective::AowFullSequence,
    ] {
        let mut request = base_request();
        request.weapon_name = Some(weapon.name.clone());
        request.affinity = Some(weapon.affinity.clone());
        request.aow_name = Some("Poison Moth Flight".to_string());
        request.objective = objective;
        request.standard_max_upgrade = 0;
        request.somber_max_upgrade = 0;
        request.exact_upgrade = true;

        assert!(
            resolve_aow_choices(weapon, &request, &game_data)
                .expect("resolve AoW")
                .is_none(),
            "partially modeled AoW must not enter {objective:?} ranking"
        );
    }
}

#[test]
fn fully_modeled_aows_remain_eligible_for_damage_objectives() {
    let game_data = load_data();
    let weapon = game_data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Dagger" && weapon.affinity == "Standard")
        .expect("standard Dagger");
    for objective in [
        OptimizeObjective::AowFirstHit,
        OptimizeObjective::AowFullSequence,
    ] {
        let mut request = base_request();
        request.weapon_name = Some(weapon.name.clone());
        request.affinity = Some(weapon.affinity.clone());
        request.aow_name = Some("Sacred Blade".to_string());
        request.objective = objective;

        let choices = resolve_aow_choices(weapon, &request, &game_data)
            .expect("resolve AoW")
            .expect("fully modeled AoW must remain eligible");
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].skill_name, Some("Sacred Blade"));
        assert!(
            game_data
                .search_index()
                .row_set_rows(choices[0].row_set_id, &game_data)
                .iter()
                .any(|row| !row.is_lacking_fp)
        );
    }
}

#[test]
fn unsupported_effects_on_missing_fp_rows_do_not_exclude_damage_objectives() {
    let mut game_data = load_data();
    let missing_fp_effect = game_data
        .aow_effects
        .get(&(201, 1388))
        .and_then(|effects| effects.first())
        .cloned()
        .expect("Sacred Blade missing-FP effect");
    let mut unsupported_effect = missing_fp_effect;
    unsupported_effect.is_supported = false;
    unsupported_effect.role = AowEffectRole::ReplacementOrChained;
    game_data
        .aow_effects
        .get_mut(&(201, 1388))
        .expect("Sacred Blade missing-FP effects")
        .push(unsupported_effect);

    let weapon = game_data
        .weapons
        .iter()
        .find(|weapon| weapon.name == "Dagger" && weapon.affinity == "Standard")
        .expect("standard Dagger");
    let mut request = base_request();
    request.weapon_name = Some(weapon.name.clone());
    request.affinity = Some(weapon.affinity.clone());
    request.aow_name = Some("Sacred Blade".to_string());
    request.objective = OptimizeObjective::AowFirstHit;

    let choices = resolve_aow_choices(weapon, &request, &game_data)
        .expect("resolve AoW")
        .expect("unsupported missing-FP effects must be ignored");
    assert_eq!(choices.len(), 1);
    assert!(
        game_data
            .search_index()
            .row_set_rows(choices[0].row_set_id, &game_data)
            .iter()
            .any(|row| row.is_lacking_fp)
    );
}

#[test]
fn canonical_primary_dp_cache_key_shares_across_aow_choices_with_same_effect() {
    let data = load_data();
    let mut request = base_request();
    request.character_level = 60;
    request.weapon_name = Some("Uchigatana".to_string());
    request.affinity = Some("Blood".to_string());
    request.aow_name = None;
    request.exact_upgrade = true;
    request.objective = OptimizeObjective::MaxAr;
    request.top_k = 5;

    let plan = prepare_search(&request, &data).expect("prepare plan");
    let group = plan
        .groups
        .iter()
        .find(|group| plan.group_aow_indices(group).len() >= 2)
        .expect("Blood Uchigatana has multiple Ashes sharing a stat group");
    let prepared = &plan.weapons[group.prepared_idx];
    let aow_indices = plan.group_aow_indices(group);
    let effect = primary_effect_key(&prepared.aow_choices[aow_indices[0] as usize]);
    let matching: Vec<usize> = aow_indices
        .iter()
        .map(|&idx| idx as usize)
        .filter(|&idx| primary_effect_key(&prepared.aow_choices[idx]) == effect)
        .collect();
    assert!(
        matching.len() >= 2,
        "expected at least two distinct Ash choices sharing primary_effect_key"
    );

    let reuse = DpReuse::from_plan(&plan);
    let mut progress = SerialSearchProgress::new(0, 0, |_| {}, || true);
    let first = prepare_primary_allocations(
        &group.search,
        &group.search,
        &request,
        prepared,
        &prepared.aow_choices[matching[0]],
        prepared.upgrades[0],
        &data,
        &mut progress,
        group.prepared_idx,
        effect,
        Some(&reuse),
    )
    .expect("first primary");
    let second = prepare_primary_allocations(
        &group.search,
        &group.search,
        &request,
        prepared,
        &prepared.aow_choices[matching[1]],
        prepared.upgrades[0],
        &data,
        &mut progress,
        group.prepared_idx,
        effect,
        Some(&reuse),
    )
    .expect("second primary");

    assert_eq!(locked(&reuse.primary_prep).unwrap().len(), 1);
    assert_eq!(locked(&reuse.solved_primary).unwrap().len(), 1);
    assert_eq!(first.base.combat, second.base.combat);
    assert_eq!(first.base.key, second.base.key);
    assert!(Arc::ptr_eq(&first.additions, &second.additions));
    assert!(Arc::ptr_eq(&first.values, &second.values));
}

#[test]
fn emitted_native_skill_respects_aow_none_filter_exclusion() {
    let data = load_data();
    let index = data.search_index();
    let (weapon_ord, weapon) = data
        .weapons
        .iter()
        .enumerate()
        .find(|(_, w)| {
            w.name == "Uchigatana"
                && w.affinity == "Standard"
                && w.native_skill_name.as_deref() == Some("Unsheathe")
        })
        .expect("Standard Uchigatana with native Unsheathe");
    assert!(weapon.can_change_aow);

    let mut exclude_none = base_request();
    exclude_none.aow_name = Some("Unsheathe".to_string());
    exclude_none.filters = vec![StableFilter {
        dimension: FilterDimension::Aow,
        id: "aow:none".to_string(),
        mode: FilterMode::Exclude,
    }];
    let excluded = resolve_aow_choices_indexed(weapon_ord, weapon, &exclude_none, &data, index)
        .expect("resolve")
        .expect("applied Unsheathe must survive when aow:none is excluded");
    assert_eq!(excluded.len(), 1);
    assert!(!excluded[0].no_applied_ash);
    assert_eq!(excluded[0].skill_name, Some("Unsheathe"));

    let mut include_none = exclude_none.clone();
    include_none.filters[0].mode = FilterMode::Include;
    let included = resolve_aow_choices_indexed(weapon_ord, weapon, &include_none, &data, index)
        .expect("resolve")
        .expect("native Unsheathe must survive when aow:none is included");
    assert_eq!(included.len(), 1);
    assert!(included[0].no_applied_ash);
    assert_eq!(included[0].skill_name, Some("Unsheathe"));

    let mut unfiltered = exclude_none;
    unfiltered.filters.clear();
    let both = resolve_aow_choices_indexed(weapon_ord, weapon, &unfiltered, &data, index)
        .expect("resolve")
        .expect("only native Unsheathe should be emitted unfiltered");
    assert_eq!(both.len(), 1);
    assert!(both[0].no_applied_ash);
    assert_eq!(both[0].skill_name, Some("Unsheathe"));
}

#[test]
fn stage3_2_skill_level_range_parity_vanilla_edge_cases() {
    let game_data = load_data();

    // Multi-route katana with top_k > 1, Loadout vs WeaponOnly, mixed 2H, and p_min > 0.
    for objective in [
        OptimizeObjective::AowFirstHit,
        OptimizeObjective::AowFullSequence,
    ] {
        for grouping in [ResultGrouping::Loadout, ResultGrouping::Weapon] {
            for two_handing in [false, true] {
                let mut request = base_request();
                request.character_level = 90;
                request.weapon_name = None;
                request.affinity = None;
                request.weapon_type_key = Some("katana".to_string());
                request.objective = objective;
                request.result_grouping = grouping;
                request.two_handing = two_handing;
                request.top_k = 3;
                // Lock non-scaling stats so remaining_free forces p_min > 0 into active stats.
                request.locked_combat_stats[STAT_INT] = Some(10);
                request.locked_combat_stats[STAT_FAI] = Some(10);
                assert_level_range_matches_independent_searches(
                    &request,
                    &[90, 95, 115],
                    &game_data,
                );
            }
        }
    }

    // Coupled Ash (Lifesteal Fist), fixed-damage Ash (Carian Retaliation), and throw weapons.
    let named_cases: &[(&str, Option<&str>, Option<&str>, bool)] = &[
        ("Caestus", Some("Heavy"), Some("Lifesteal Fist"), false),
        ("Caestus", Some("Heavy"), Some("Lifesteal Fist"), true),
        (
            "Buckler",
            Some("Standard"),
            Some("Carian Retaliation"),
            false,
        ),
        ("Katar", Some("Keen"), None, false),
        ("Smithscript Axe", Some("Flame Art"), None, true),
    ];
    for &(weapon_name, affinity, aow_name, two_handing) in named_cases {
        if !game_data
            .weapons
            .iter()
            .any(|w| w.name == weapon_name && affinity.is_none_or(|aff| w.affinity == aff))
        {
            continue;
        }
        for objective in [
            OptimizeObjective::AowFirstHit,
            OptimizeObjective::AowFullSequence,
        ] {
            let mut request = base_request();
            request.character_level = 85;
            request.weapon_name = Some(weapon_name.to_string());
            request.affinity = affinity.map(str::to_string);
            request.aow_name = aow_name.map(str::to_string);
            request.objective = objective;
            request.two_handing = two_handing;
            request.result_grouping = ResultGrouping::Loadout;
            request.top_k = 3;
            request.locked_combat_stats[STAT_FAI] = Some(10);
            assert_level_range_matches_independent_searches(&request, &[85, 92, 110], &game_data);
        }
    }

    // min_bleed_buildup on AoW objectives and min_ar on MaxAr.
    let mut bleed_req = base_request();
    bleed_req.character_level = 95;
    bleed_req.weapon_name = Some("Uchigatana".to_string());
    bleed_req.affinity = Some("Blood".to_string());
    bleed_req.requirements.min_bleed_buildup = Some(80);
    bleed_req.top_k = 3;
    for objective in [
        OptimizeObjective::AowFirstHit,
        OptimizeObjective::AowFullSequence,
    ] {
        bleed_req.objective = objective;
        assert_level_range_matches_independent_searches(&bleed_req, &[95, 105, 125], &game_data);
    }

    let mut min_ar_req = base_request();
    min_ar_req.character_level = 80;
    min_ar_req.weapon_name = None;
    min_ar_req.affinity = None;
    min_ar_req.weapon_type_key = Some("katana".to_string());
    min_ar_req.objective = OptimizeObjective::MaxAr;
    min_ar_req.requirements.min_ar = Some(300);
    min_ar_req.top_k = 3;
    assert_level_range_matches_independent_searches(&min_ar_req, &[80, 95, 115], &game_data);
}

#[test]
fn stage3_2_skill_level_range_parity_convergence() {
    let data = load_convergence_data();
    let index = data.search_index();
    let sample_weapon = data
        .weapons
        .iter()
        .enumerate()
        .find(|&(ord, weapon)| {
            let meta = index.weapon_meta(ord);
            meta.native_row_set != NO_ROW_SET
                && index
                    .row_set_entry(meta.native_row_set)
                    .is_some_and(|e| !e.has_unmodeled_attack_power && !e.has_unsupported_effect)
                && data.weapon_ar_supported(weapon)
        })
        .map(|(_, w)| (w.name.clone(), w.affinity.clone()))
        .expect("Convergence weapon with supported AoW route");

    let stats_total = |s: Stats| {
        u16::from(s.vig)
            + u16::from(s.mnd)
            + u16::from(s.end)
            + u16::from(s.str)
            + u16::from(s.dex)
            + u16::from(s.int)
            + u16::from(s.fai)
            + u16::from(s.arc)
    };
    for objective in [
        OptimizeObjective::AowFirstHit,
        OptimizeObjective::AowFullSequence,
    ] {
        for grouping in [ResultGrouping::Loadout, ResultGrouping::Weapon] {
            let mut request = base_request();
            request.class_name = CUSTOM_STATS_CLASS_NAME.to_string();
            request.current_stats = Stats {
                vig: 10,
                mnd: 10,
                end: 10,
                str: 16,
                dex: 16,
                int: 16,
                fai: 16,
                arc: 16,
            };
            request.character_level = stats_total(request.current_stats) + 10;
            request.standard_max_upgrade = data.rules.standard_max_upgrade;
            request.somber_max_upgrade = data.rules.somber_max_upgrade;
            request.exact_upgrade = true;
            request.weapon_name = Some(sample_weapon.0.clone());
            request.affinity = Some(sample_weapon.1.clone());
            request.objective = objective;
            request.result_grouping = grouping;
            request.top_k = 3;
            request.locked_combat_stats[STAT_ARC] = Some(16);
            let levels = [
                request.character_level,
                request.character_level + 8,
                request.character_level + 20,
            ];
            assert_level_range_matches_independent_searches(&request, &levels, &data);
        }
    }
}

#[test]
fn stage3_2_dipping_curve_p_min_positive_hulls_never_falsely_prune() {
    let mut data = load_data();
    let weapon_idx = data
        .weapons
        .iter()
        .position(|w| w.name == "Uchigatana" && w.affinity == "Keen")
        .expect("Keen Uchigatana");
    let curve_id = data.weapons[weapon_idx].damage_curve_ids[0];
    let curve = data.calc_curve_mut(curve_id).expect("mutable curve");
    // Introduce a sharp dip in the reachable region that recovers at higher stat values.
    // Recording with p_min = 0 must never falsely prune a lower level where p_min > 0.
    for stat in 18..=28 {
        if let Some(slot) = curve.get_mut(stat) {
            *slot = Some(0.10);
        }
    }
    for stat in 29..=36 {
        if let Some(slot) = curve.get_mut(stat) {
            *slot = Some(0.85);
        }
    }

    let mut request = base_request();
    request.weapon_name = Some("Uchigatana".to_string());
    request.affinity = Some("Keen".to_string());
    request.standard_max_upgrade = 25;
    request.somber_max_upgrade = 10;
    request.exact_upgrade = true;
    request.top_k = 1;
    // Lock all stats except STR/DEX so remaining_free forces p_min > 0 into active stats.
    request.locked_combat_stats[STAT_INT] = Some(request.current_stats.int);
    request.locked_combat_stats[STAT_FAI] = Some(request.current_stats.fai);
    request.locked_combat_stats[STAT_ARC] = Some(request.current_stats.arc);
    let base_level = request.character_level;
    request.character_level = base_level + 10;
    let levels = [base_level + 10, base_level + 18, base_level + 32];

    for objective in [
        OptimizeObjective::AowFirstHit,
        OptimizeObjective::AowFullSequence,
    ] {
        request.objective = objective;
        // Verify RouteBoundRecord actually records RouteUchHulls at max_level.
        let mut max_req = request.clone();
        max_req.character_level = *levels.last().unwrap();
        let max_constraints = build_combat_constraints(&max_req, &data).unwrap();
        let weapons = Arc::from(
            prepare_weapons_with_cancel(&max_req, &data, Some(max_constraints), &mut || true)
                .unwrap()
                .into_boxed_slice(),
        );
        let mut max_plan =
            build_prepared_plan(&max_req, &data, max_constraints, weapons, true, &mut || {
                true
            })
            .unwrap();
        let recording = Arc::new(Mutex::new(RouteBoundRecord::default()));
        max_plan.route_bounds = RangeRouteBounds::Record(Arc::clone(&recording));
        let _ = solve_range_level(&max_plan, None, None, &|| true).unwrap();
        let recorded = recording.lock().unwrap();
        assert!(
            !recorded.routes.is_empty(),
            "expected recorded route bounds for {objective:?}"
        );
        assert!(
            !recorded.route_hulls.is_empty(),
            "expected recorded presorted UCH hulls for {objective:?}"
        );
        drop(recorded);

        assert_level_range_matches_independent_searches(&request, &levels, &data);
    }
}

#[test]
fn stage3_2_serial_vs_parallel_exact_parity_with_hoisted_route_cache() {
    let vanilla = load_data();
    let convergence = load_convergence_data();
    let stats_total = |s: Stats| {
        u16::from(s.vig)
            + u16::from(s.mnd)
            + u16::from(s.end)
            + u16::from(s.str)
            + u16::from(s.dex)
            + u16::from(s.int)
            + u16::from(s.fai)
            + u16::from(s.arc)
    };

    for (label, data) in [("vanilla", &vanilla), ("convergence", &convergence)] {
        for objective in [
            OptimizeObjective::AowFirstHit,
            OptimizeObjective::AowFullSequence,
            OptimizeObjective::MaxAr,
        ] {
            let mut request = base_request();
            if label == "convergence" {
                request.class_name = CUSTOM_STATS_CLASS_NAME.to_string();
                request.current_stats = Stats {
                    vig: 10,
                    mnd: 10,
                    end: 10,
                    str: 20,
                    dex: 20,
                    int: 16,
                    fai: 16,
                    arc: 16,
                };
                request.character_level = stats_total(request.current_stats) + 12;
                request.standard_max_upgrade = data.rules.standard_max_upgrade;
                request.somber_max_upgrade = data.rules.somber_max_upgrade;
                request.weapon_name = None;
                request.affinity = None;
                request.weapon_type_key = Some("katana".to_string());
            } else {
                request.character_level = 95;
                request.weapon_name = None;
                request.affinity = None;
                request.weapon_type_key = Some("katana".to_string());
            }
            request.exact_upgrade = true;
            request.objective = objective;
            request.top_k = 5;

            let serial = rayon::ThreadPoolBuilder::new()
                .num_threads(1)
                .build()
                .unwrap()
                .install(|| optimize(&request, data).expect("serial optimize"));
            let parallel = rayon::ThreadPoolBuilder::new()
                .num_threads(4)
                .build()
                .unwrap()
                .install(|| optimize(&request, data).expect("parallel optimize"));
            assert_eq!(
                format!("{serial:?}"),
                format!("{parallel:?}"),
                "serial vs parallel mismatch on {label} {objective:?}"
            );
        }
    }
}
