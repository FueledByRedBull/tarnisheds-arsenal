use std::env;
use std::path::PathBuf;
use std::time::Duration;

use er_optimizer_core::{
    CUSTOM_STATS_CLASS_NAME, GameData, OptimizeObjective, OptimizeRequest, ProfiledOptimizeResult,
    ResultGrouping, SomberFilter, Stats, load_game_data_with_manifest, optimize_profiled,
};
use serde_json::json;

const PREFIX: &str = "PHASE_BENCH ";

fn main() -> Result<(), String> {
    let (warmups, repeats, profile, selected_case) = parse_args()?;
    let data_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("data")
        .join(if profile == "vanilla" {
            "phase1"
        } else {
            "profiles/convergence"
        });
    let (data, manifest) = load_game_data_with_manifest(data_dir)?;
    println!(
        "{PREFIX}{}",
        json!({
            "kind": "metadata",
            "datasetId": manifest.id,
            "profileId": data.profile_id,
            "datasetVersion": manifest.dataset_version,
            "modelVersion": data.model_version,
            "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
            "rayonThreads": rayon::current_num_threads(),
            "warmups": warmups,
            "repeats": repeats,
        })
    );

    for (name, mut request) in cases() {
        if selected_case
            .as_deref()
            .is_some_and(|selected| name != selected)
        {
            continue;
        }
        if matches!(
            request.objective,
            OptimizeObjective::AowFirstHit | OptimizeObjective::AowFullSequence
        ) && !data.capabilities.aow_damage
            || request.class_name == er_optimizer_core::CUSTOM_STATS_CLASS_NAME
                && !data.offers_custom_stats()
        {
            if selected_case.is_some() {
                return Err(format!("{name} is unsupported for {profile}"));
            }
            continue;
        }
        request.standard_max_upgrade = data.rules.standard_max_upgrade;
        request.somber_max_upgrade = data.rules.somber_max_upgrade;
        if profile != "vanilla" && request.class_name != CUSTOM_STATS_CLASS_NAME {
            // Samurai is a Vanilla class. The same budget (class total = level + 79) as
            // Custom stats keeps the mod request independent of its own class catalog.
            request.class_name = CUSTOM_STATS_CLASS_NAME.to_string();
            request.character_level += 79;
        }
        // Locked cases name Vanilla equipment; a mod may lack it or leave its skill unmodeled.
        if profile != "vanilla"
            && (request.weapon_name.is_some() || request.aow_name.is_some())
            && optimize_profiled(&request, &data)
                .map_err(|error| error.to_string())?
                .rows
                .is_empty()
        {
            if selected_case.is_some() {
                return Err(format!("{name} has no results for {profile}"));
            }
            continue;
        }
        let mut warmup_results = Vec::with_capacity(warmups);
        for _ in 0..warmups {
            let result = optimize_profiled(&request, &data).map_err(|error| error.to_string())?;
            warmup_results.push((format!("{:?}", result.rows), result.estimate.combinations));
        }
        let mut samples = Vec::with_capacity(repeats);
        for _ in 0..repeats {
            samples.push(optimize_profiled(&request, &data).map_err(|error| error.to_string())?);
        }
        print_case(name, &request, &data, samples, &warmup_results)?;
    }
    Ok(())
}

fn parse_args() -> Result<(usize, usize, String, Option<String>), String> {
    let mut profile = "vanilla".to_string();
    let mut selected_case = None;
    let mut warmups = 1_usize;
    let mut repeats = 5_usize;
    for argument in env::args().skip(1) {
        if let Some(value) = argument.strip_prefix("--warmups=") {
            warmups = value
                .parse()
                .map_err(|_| format!("invalid warmup count: {value}"))?;
        } else if let Some(value) = argument.strip_prefix("--repeats=") {
            repeats = value
                .parse()
                .map_err(|_| format!("invalid repeat count: {value}"))?;
        } else if let Some(value) = argument.strip_prefix("--profile=") {
            if !["vanilla", "convergence"].contains(&value) {
                return Err(format!("unknown profile: {value}"));
            }
            profile = value.to_string();
        } else if let Some(value) = argument.strip_prefix("--case=") {
            if !cases().iter().any(|(name, _)| *name == value) {
                return Err(format!("unknown case: {value}"));
            }
            selected_case = Some(value.to_string());
        } else {
            return Err(format!("unknown argument: {argument}"));
        }
    }
    if repeats == 0 {
        return Err("repeats must be at least one".to_string());
    }
    Ok((warmups, repeats, profile, selected_case))
}

fn print_case(
    name: &str,
    request: &OptimizeRequest,
    _data: &GameData,
    samples: Vec<ProfiledOptimizeResult>,
    warmup_results: &[(String, u64)],
) -> Result<(), String> {
    let first = samples.first().ok_or_else(|| "no samples".to_string())?;
    let results = format!("{:?}", first.rows);
    if warmup_results.iter().any(|(rows, combinations)| {
        rows != &results || *combinations != first.estimate.combinations
    }) {
        return Err(format!("{name} produced inconsistent warmups"));
    }
    if samples.iter().any(|sample| {
        format!("{:?}", sample.rows) != format!("{:?}", first.rows)
            || sample.estimate.combinations != first.estimate.combinations
    }) {
        return Err(format!("{name} produced inconsistent samples"));
    }
    let preparation = samples
        .iter()
        .map(|sample| sample.timings.preparation)
        .collect::<Vec<_>>();
    let scoring = samples
        .iter()
        .map(|sample| sample.timings.scoring)
        .collect::<Vec<_>>();
    let materialization = samples
        .iter()
        .map(|sample| sample.timings.materialization)
        .collect::<Vec<_>>();
    let total = samples
        .iter()
        .map(|sample| {
            sample.timings.preparation + sample.timings.scoring + sample.timings.materialization
        })
        .collect::<Vec<_>>();
    println!(
        "{PREFIX}{}",
        json!({
            "kind": "case",
            "name": name,
            "objective": request.objective.as_str(),
            "request": format!("{request:?}"),
            "weaponCandidates": first.estimate.weapon_candidates,
            "combinations": first.estimate.combinations,
            "rows": first.rows.len(),
            "results": results,
            "warmupResultsVerified": warmup_results.len(),
            "preparationMedianMs": median_ms(&preparation),
            "scoringMedianMs": median_ms(&scoring),
            "materializationMedianMs": median_ms(&materialization),
            "totalMedianMs": median_ms(&total),
            "preparationSamplesMs": duration_samples_ms(&preparation),
            "scoringSamplesMs": duration_samples_ms(&scoring),
            "materializationSamplesMs": duration_samples_ms(&materialization),
            "totalSamplesMs": duration_samples_ms(&total),
        })
    );
    Ok(())
}

fn duration_samples_ms(samples: &[Duration]) -> Vec<f64> {
    samples
        .iter()
        .map(|sample| sample.as_secs_f64() * 1_000.0)
        .collect()
}

fn median_ms(samples: &[Duration]) -> f64 {
    let mut ordered = duration_samples_ms(samples);
    ordered.sort_by(f64::total_cmp);
    let middle = ordered.len() / 2;
    if ordered.len().is_multiple_of(2) {
        (ordered[middle - 1] + ordered[middle]) / 2.0
    } else {
        ordered[middle]
    }
}

fn cases() -> Vec<(&'static str, OptimizeRequest)> {
    let mut max_ar = low_level_request();
    let mut max_physical = max_ar.clone();
    max_physical.objective = OptimizeObjective::MaxPhysicalAr;
    let mut max_ar_export = max_ar.clone();
    max_ar_export.top_k = 500;
    let mut max_ar_25 = max_ar.clone();
    max_ar_25.top_k = 25;
    let mut loadouts_25 = max_ar_25.clone();
    loadouts_25.result_grouping = ResultGrouping::Loadout;
    let mut loadouts_export = loadouts_25.clone();
    loadouts_export.top_k = 500;
    let high_level_max_ar = high_level_request();
    let all_upgrades_high_level_max_ar = all_upgrades_high_level_request();

    let mut bleed = max_ar.clone();
    bleed.weapon_type_key = Some("Katana".to_string());
    bleed.objective = OptimizeObjective::BleedThenAr;
    let mut bleed_export = bleed.clone();
    bleed_export.top_k = 500;

    let mut first_hit = high_level_request();
    first_hit.weapon_name = Some("Sword Lance".to_string());
    first_hit.affinity = Some("Magic".to_string());
    first_hit.aow_name = Some("Glintstone Pebble".to_string());
    first_hit.objective = OptimizeObjective::AowFirstHit;
    let mut full_sequence = first_hit.clone();
    full_sequence.objective = OptimizeObjective::AowFullSequence;

    let mut wild_strikes = high_level_request();
    wild_strikes.character_level = 101;
    wild_strikes.current_stats.str = 20;
    wild_strikes.current_stats.dex = 20;
    wild_strikes.current_stats.arc = 20;
    wild_strikes.locked_combat_stats = [Some(20); 5];
    wild_strikes.weapon_name = Some("Claymore".to_string());
    wild_strikes.aow_name = Some("Wild Strikes".to_string());
    wild_strikes.objective = OptimizeObjective::AowFullSequence;
    wild_strikes.result_grouping = ResultGrouping::Loadout;
    wild_strikes.exact_upgrade = false;
    wild_strikes.top_k = 25;
    let mut wild_strikes_export = wild_strikes.clone();
    wild_strikes_export.top_k = 500;
    let mut war_cry_export = wild_strikes_export.clone();
    war_cry_export.aow_name = Some("War Cry".to_string());
    let mut flame_skewer = wild_strikes.clone();
    flame_skewer.aow_name = Some("Flame Skewer".to_string());
    flame_skewer.affinity = Some("Fire".to_string());
    flame_skewer.exact_upgrade = true;

    let mut two_handed = high_level_request();
    two_handed.two_handing = true;
    let mut level_9 = low_level_request();
    level_9.character_level = 9;
    let mut level_713 = high_level_request();
    level_713.character_level = 713;
    level_713.current_stats.vig = 99;
    level_713.current_stats.mnd = 99;
    level_713.current_stats.end = 99;
    let mut open_bleed = all_upgrades_high_level_request();
    open_bleed.exact_upgrade = true;
    open_bleed.objective = OptimizeObjective::BleedThenAr;
    let mut all_upgrades_bleed = open_bleed.clone();
    all_upgrades_bleed.exact_upgrade = false;
    let mut open_first_hit = high_level_request();
    open_first_hit.objective = OptimizeObjective::AowFirstHit;
    let mut open_full_sequence = open_first_hit.clone();
    open_full_sequence.objective = OptimizeObjective::AowFullSequence;
    let mut weapon_full_sequence = low_level_request();
    weapon_full_sequence.character_level = 80;
    weapon_full_sequence.objective = OptimizeObjective::AowFullSequence;
    weapon_full_sequence.weapon_name = Some("Uchigatana".to_string());
    // Mirrors the native probe's locked, non-additive Lifesteal Fist solve.
    let mut lifesteal = low_level_request();
    lifesteal.character_level = 80;
    lifesteal.current_stats.str = 20;
    lifesteal.locked_combat_stats = [Some(20), None, Some(9), Some(8), None];
    lifesteal.weapon_name = Some("Caestus".to_string());
    lifesteal.affinity = Some("Occult".to_string());
    lifesteal.aow_name = Some("Lifesteal Fist".to_string());
    lifesteal.objective = OptimizeObjective::AowFullSequence;
    lifesteal.top_k = 1;
    // Convergence's Custom stats class sends every combat stat locked at its entered value.
    let mut custom_stats = high_level_request();
    custom_stats.class_name = er_optimizer_core::CUSTOM_STATS_CLASS_NAME.to_string();
    custom_stats.character_level = 220;
    custom_stats.current_stats = Stats {
        vig: 20,
        mnd: 20,
        end: 20,
        str: 40,
        dex: 40,
        int: 40,
        fai: 20,
        arc: 20,
    };
    custom_stats.locked_combat_stats = [Some(40), Some(40), Some(40), Some(20), Some(20)];
    custom_stats.top_k = 25;

    max_ar.objective = OptimizeObjective::MaxAr;
    vec![
        ("open-ranking-max-ar", max_ar),
        ("open-ranking-max-ar-25", max_ar_25),
        ("open-ranking-physical", max_physical),
        ("open-ranking-max-ar-export-500", max_ar_export),
        ("open-loadouts-max-ar-25", loadouts_25),
        ("open-loadouts-max-ar-export-500", loadouts_export),
        ("open-ranking-max-ar-high-level", high_level_max_ar),
        (
            "all-upgrades-max-ar-high-level",
            all_upgrades_high_level_max_ar,
        ),
        ("katana-bleed", bleed),
        ("katana-bleed-export-500", bleed_export),
        ("fixed-aow-first-hit", first_hit),
        ("fixed-aow-full-sequence", full_sequence),
        ("locked-wild-strikes-25", wild_strikes),
        ("locked-wild-strikes-export-500", wild_strikes_export),
        ("locked-war-cry-export-500", war_cry_export),
        ("locked-flame-skewer-control", flame_skewer),
        ("open-ranking-max-ar-two-handed", two_handed),
        ("open-ranking-max-ar-level-9", level_9),
        ("open-ranking-max-ar-level-713", level_713),
        ("open-bleed-level-93-25", open_bleed),
        ("all-upgrades-bleed-level-93-25", all_upgrades_bleed),
        ("open-aow-first-hit-high-level", open_first_hit),
        ("open-aow-full-sequence-high-level", open_full_sequence),
        ("weapon-open-aow-full-sequence", weapon_full_sequence),
        ("locked-lifesteal-fist-solve", lifesteal),
        ("custom-stats-open-ranking-25", custom_stats),
    ]
}

fn low_level_request() -> OptimizeRequest {
    OptimizeRequest {
        class_name: "Samurai".to_string(),
        character_level: 46,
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
        min_combat_stats: [0; 5],
        locked_combat_stats: [None; 5],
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
        result_grouping: er_optimizer_core::ResultGrouping::Automatic,
        objective: OptimizeObjective::MaxAr,
        top_k: 5,
        requirements: Default::default(),
    }
}

fn high_level_request() -> OptimizeRequest {
    OptimizeRequest {
        class_name: "Samurai".to_string(),
        character_level: 150,
        current_stats: Stats {
            vig: 40,
            mnd: 20,
            end: 20,
            str: 21,
            dex: 15,
            int: 20,
            fai: 20,
            arc: 8,
        },
        min_combat_stats: [0; 5],
        locked_combat_stats: [None; 5],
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
        result_grouping: er_optimizer_core::ResultGrouping::Automatic,
        objective: OptimizeObjective::MaxAr,
        top_k: 5,
        requirements: Default::default(),
    }
}

// The desktop request derives RL93 from entered STR96, then normalizes the
// combat inputs to Samurai's class floors before calling the core optimizer.
// Keep that normalized STR12 input here so this case measures the real UI
// workload rather than an exact fixed-stat API request.
fn all_upgrades_high_level_request() -> OptimizeRequest {
    OptimizeRequest {
        class_name: "Samurai".to_string(),
        character_level: 93,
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
        min_combat_stats: [0; 5],
        locked_combat_stats: [None; 5],
        standard_max_upgrade: 25,
        somber_max_upgrade: 10,
        exact_upgrade: false,
        two_handing: false,
        dlc_scaling: false,
        scadutree_level: 0,
        weapon_name: None,
        affinity: None,
        aow_name: None,
        weapon_type_key: None,
        somber_filter: SomberFilter::All,
        filters: Vec::new(),
        result_grouping: er_optimizer_core::ResultGrouping::Automatic,
        objective: OptimizeObjective::MaxAr,
        top_k: 25,
        requirements: Default::default(),
    }
}
