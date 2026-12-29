use std::cmp::Ordering;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::time::Duration;

use er_optimizer_core::clock::Instant;
use er_optimizer_core::model::COMBAT_STAT_COUNT;
use er_optimizer_core::{
    CONVERGENCE_PROFILE_ID, FilterDimension, FilterMode, GameData, OptimizeObjective,
    OptimizeRequest, OptimizeResult, PreparedLoadoutEvaluator, SearchError, StableFilter,
    VANILLA_PROFILE_ID, Weapon, effective_str, load_embedded_game_profile_with_manifest,
    optimize_level_range_with_progress, optimize_prepared_with_progress, optimize_with_cancel,
    prepare_loadout_evaluator_with_cancel, prepare_search_with_cancel,
    prepare_upgrade_series_evaluator_with_cancel,
};
use wasm_bindgen::JsValue;

use crate::catalog::{
    CatalogIndex, affinities_for_weapon_inner, compatible_aow_names_inner, try_class_metadata,
    uses_class_budget, weapon_row_upgrade_cap,
};
use crate::dto::{
    AffinityBreakpointDto, AffinityWatchFinishedDto, AffinityWatchLineDto, AffinityWatchPayloadDto,
    AffinityWatchPointDto, AffinityWatchProgressDto, AffinityWatchRequestDto,
    ArBleedFrontierPointDto, ArBleedFrontierRequestDto, CombatStateDto, DataManifestDto, MAX_STAT,
    OptimizeRequestDto, PathFinishedDto, PathMode, PathPreviewDto, PathPreviewRequestDto,
    PathProgressDto, PathStepDto, SearchFinishedDto, SearchProgressDto, SolveBuildRequestDto,
    SolvedBuildDto, StartPathPreviewRequestDto, UpgradePointDto, UpgradeSeriesRequestDto,
    check_len, metric_for_objective, validate_levels_ahead, validate_path_lane,
};
use crate::errors::{AppError, JobOutcome};
use crate::request::{self, STAT_LABELS};

const SEARCH_PROGRESS_EVERY: u64 = 10_000;
const SEARCH_PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
const PATH_PROGRESS_INTERVAL: Duration = Duration::from_millis(50);
const AFFINITY_PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

pub struct ProfileData {
    pub data: GameData,
    pub catalog_index: CatalogIndex,
    pub data_manifest: DataManifestDto,
}

pub struct WasmEngine {
    profiles: HashMap<String, Rc<ProfileData>>,
}

impl WasmEngine {
    pub fn new() -> Self {
        Self {
            profiles: HashMap::new(),
        }
    }

    pub fn cached_data_manifest(&self, profile_id: &str) -> Option<&DataManifestDto> {
        self.profiles
            .get(profile_id)
            .map(|profile| &profile.data_manifest)
    }

    pub fn data_manifest(&self, profile_id: &str) -> Result<DataManifestDto, AppError> {
        check_len("profileId", profile_id)?;
        if let Some(manifest) = self.cached_data_manifest(profile_id) {
            return Ok(manifest.clone());
        }
        if !matches!(profile_id, VANILLA_PROFILE_ID | CONVERGENCE_PROFILE_ID) {
            return Err(AppError::new(
                "profileId is not an available game profile. Reload the catalog and choose an available profile.",
            ));
        }
        let manifest = er_optimizer_core::load_embedded_game_profile_manifest(profile_id)
            .map_err(AppError::new)?;
        Ok(DataManifestDto::from(manifest))
    }

    pub fn ensure_profile(&mut self, profile_id: &str) -> Result<Rc<ProfileData>, AppError> {
        check_len("profileId", profile_id)?;
        if let Some(profile) = self.profiles.get(profile_id) {
            return Ok(Rc::clone(profile));
        }
        if !matches!(profile_id, VANILLA_PROFILE_ID | CONVERGENCE_PROFILE_ID) {
            return Err(AppError::new(
                "profileId is not an available game profile. Reload the catalog and choose an available profile.",
            ));
        }
        let (data, manifest) =
            load_embedded_game_profile_with_manifest(profile_id).map_err(AppError::new)?;
        let catalog_index = CatalogIndex::build(&data);
        let profile = Rc::new(ProfileData {
            data,
            catalog_index,
            data_manifest: DataManifestDto::from(manifest),
        });
        let _ = try_class_metadata(&profile)?;
        self.profiles
            .insert(profile_id.to_string(), Rc::clone(&profile));
        Ok(profile)
    }
}

fn emit_progress<T: serde::Serialize>(cb: Option<&js_sys::Function>, payload: &T) {
    if let Some(cb) = cb
        && let Ok(json) = serde_json::to_string(payload)
    {
        let _ = cb.call1(&JsValue::NULL, &JsValue::from_str(&json));
    }
}

fn emit_progress_checked<T: serde::Serialize>(cb: Option<&js_sys::Function>, payload: &T) -> bool {
    let Some(cb) = cb else {
        return true;
    };
    let Ok(json) = serde_json::to_string(payload) else {
        return true;
    };
    cb.call1(&JsValue::NULL, &JsValue::from_str(&json)).is_ok()
}

pub fn run_search_inner(
    request: &OptimizeRequestDto,
    profile: &ProfileData,
    job_id: &str,
    on_progress: Option<&js_sys::Function>,
) -> Result<SearchFinishedDto, AppError> {
    let mut core_request = request::validate(request, profile)?;
    request::settle_upgrade_caps(&mut core_request, profile)?;
    let data = &profile.data;
    let plan = match prepare_search_with_cancel(&core_request, data, || true) {
        Ok(plan) => plan,
        Err(error) => {
            return Ok(SearchFinishedDto::new(
                job_id.to_string(),
                JobOutcome::new(Err(error), false),
                0,
            ));
        }
    };
    let mut last_progress_at: Option<Instant> = None;
    let mut scoring_complete = false;
    let result = optimize_prepared_with_progress(
        &plan,
        SEARCH_PROGRESS_EVERY,
        || true,
        |snapshot| {
            let first_scoring_completion = !scoring_complete && snapshot.checked == snapshot.total;
            scoring_complete |= snapshot.checked == snapshot.total;
            if !first_scoring_completion
                && last_progress_at.is_some_and(|at| at.elapsed() < SEARCH_PROGRESS_INTERVAL)
            {
                return;
            }
            last_progress_at = Some(Instant::now());
            let payload = SearchProgressDto::new(job_id.to_string(), snapshot);
            emit_progress(on_progress, &payload);
        },
    );
    let rows = result.map(|rows| rows.into_iter().map(SolvedBuildDto::from).collect());
    Ok(SearchFinishedDto::new(
        job_id.to_string(),
        JobOutcome::new(rows, false),
        plan.estimate().combinations,
    ))
}

fn pinned_build(
    mut request: OptimizeRequest,
    profile: &ProfileData,
    weapon_name: &str,
    affinity: Option<&str>,
    aow_name: Option<&str>,
) -> Result<OptimizeRequest, AppError> {
    request::pin_loadout(&mut request, weapon_name, affinity, aow_name);
    request::settle_upgrade_caps(&mut request, profile)?;
    Ok(request)
}

pub fn solve_build_inner(
    request: &SolveBuildRequestDto,
    profile: &ProfileData,
) -> Result<Option<SolvedBuildDto>, AppError> {
    check_len("weaponName", &request.weapon_name)?;
    for (field, value) in [
        ("affinity", request.affinity.as_deref()),
        ("aowName", request.aow_name.as_deref()),
    ] {
        if let Some(value) = value {
            check_len(field, value)?;
        }
    }
    if let Some(aow_name) = &request.aow_name {
        request::check_aow_known(profile, aow_name)?;
    }
    let base = request::validate(&request.base, profile)?;
    let core_request = pinned_build(
        base,
        profile,
        &request.weapon_name,
        request.affinity.as_deref(),
        request.aow_name.as_deref(),
    )?;
    optimize_with_cancel(&core_request, &profile.data, || true)
        .map(|mut rows| rows.pop().map(SolvedBuildDto::from))
        .map_err(search_err_to_app_err)
}

pub fn build_upgrade_series_inner(
    request: &UpgradeSeriesRequestDto,
    profile: &ProfileData,
) -> Result<Vec<UpgradePointDto>, AppError> {
    let solved = &request.solved;
    let weapon_cap = validate_solved_loadout(profile, solved)?;
    let mut core_request = request::validate(&request.base, profile)?;
    request::pin_loadout(
        &mut core_request,
        &solved.weapon_name,
        Some(&solved.affinity),
        solved.aow_name.as_deref(),
    );
    request::set_upgrade_range(
        &mut core_request,
        profile,
        solved.is_somber,
        request.max_upgrade,
    );
    request::set_min_stats(&mut core_request, [0; COMBAT_STAT_COUNT]);
    request::lock_to_stats(&mut core_request, solved.stats);
    request::settle_upgrade_caps(&mut core_request, profile)?;
    let objective = core_request.objective;
    let max_upgrade = request.max_upgrade.min(weapon_cap);
    let evaluator =
        prepare_upgrade_series_evaluator_with_cancel(&core_request, &profile.data, || true)
            .map_err(search_err_to_app_err)?;
    evaluator
        .evaluate_with_cancel(&core_request, max_upgrade, || true)
        .map(|rows| {
            rows.into_iter()
                .map(SolvedBuildDto::from)
                .map(|solved| UpgradePointDto {
                    upgrade: solved.upgrade,
                    metric: metric_for_objective(&solved, objective),
                })
                .collect()
        })
        .map_err(search_err_to_app_err)
}

pub fn ar_bleed_frontier_inner(
    request: &ArBleedFrontierRequestDto,
    profile: &ProfileData,
) -> Result<Vec<ArBleedFrontierPointDto>, AppError> {
    let solved = &request.solved;
    validate_solved_loadout(profile, solved)?;
    let mut base = request::validate(&request.base, profile)?;
    if !uses_class_budget(profile, &base.class_name) || !profile.data.capabilities.status_buildup {
        return Err(AppError::new(
            "AR / bleed tradeoffs require class budgets and status modeling",
        ));
    }
    base.objective = OptimizeObjective::MaxAr;
    request::set_exact_upgrade(&mut base, profile, solved.upgrade, solved.is_somber);
    let mut core_request = pinned_build(
        base,
        profile,
        &solved.weapon_name,
        Some(&solved.affinity),
        solved.aow_name.as_deref(),
    )?;
    core_request.filters.push(StableFilter {
        dimension: FilterDimension::Aow,
        mode: FilterMode::Include,
        id: solved
            .aow_id
            .map_or_else(|| "aow:none".into(), |id| format!("aow:{id}")),
    });
    let evaluator = prepare_loadout_evaluator_with_cancel(&core_request, &profile.data, || true)
        .map_err(search_err_to_app_err)?;
    evaluator
        .evaluate_ar_bleed_frontier_with_cancel(&core_request, || true)
        .map(|points| {
            points
                .into_iter()
                .map(|point| ArBleedFrontierPointDto {
                    result: SolvedBuildDto::from(point.result),
                    ar_loss: point.ar_loss,
                    ar_loss_percent: point.ar_loss_percent,
                    minimum_ar_loss_bps: point.minimum_ar_loss_bps,
                    bleed_gain: point.bleed_gain,
                })
                .collect()
        })
        .map_err(search_err_to_app_err)
}

fn search_err_to_app_err(err: SearchError) -> AppError {
    match err {
        SearchError::Cancelled => AppError::new("calculation cancelled"),
        SearchError::Failed(message) => AppError::new(message),
    }
}

pub fn validate_solved_loadout(
    profile: &ProfileData,
    solved: &SolvedBuildDto,
) -> Result<u8, AppError> {
    check_len("solved.weaponName", &solved.weapon_name)?;
    check_len("solved.affinity", &solved.affinity)?;
    if solved
        .stats
        .to_array()
        .into_iter()
        .any(|stat| stat > MAX_STAT)
    {
        return Err(AppError::new(format!(
            "solved.stats must be {MAX_STAT} or lower"
        )));
    }
    if let Some(aow_name) = &solved.aow_name {
        check_len("solved.aowName", aow_name)?;
        request::check_aow_known(profile, aow_name)?;
    }
    let weapon = solved_weapon(profile, solved)?;
    match weapon_row_upgrade_cap(&profile.data, weapon) {
        Some(cap)
            if weapon.is_somber == solved.is_somber
                && solved.upgrade <= cap
                && profile
                    .data
                    .reinforce_level(weapon.reinforce_type, solved.upgrade)
                    .is_some() =>
        {
            Ok(cap)
        }
        _ => Err(AppError::new(
            "selected loadout upgrade does not match profile data",
        )),
    }
}

pub fn solved_weapon<'a>(
    profile: &'a ProfileData,
    solved: &SolvedBuildDto,
) -> Result<&'a Weapon, AppError> {
    profile
        .catalog_index
        .weapon_by_id(&profile.data, solved.weapon_id)
        .filter(|weapon| {
            weapon.name == solved.weapon_name
                && weapon.affinity == solved.affinity
                && profile.data.weapon_ar_supported(weapon)
        })
        .ok_or_else(|| AppError::new("selected weapon identity does not match profile data"))
}

// --- Path Preview ---

#[derive(Clone)]
struct PathLane {
    base: OptimizeRequest,
    solved: SolvedBuildDto,
    levels_ahead: u16,
    title: String,
    mode: PathMode,
}

fn prepare_lane(lane: &PathPreviewRequestDto, profile: &ProfileData) -> Result<PathLane, AppError> {
    validate_path_lane(lane)?;
    let base = request::validate(&lane.base, profile)?;
    if !uses_class_budget(profile, &base.class_name) {
        return Err(AppError::new(
            "Paths requires verified profile class budgets.",
        ));
    }
    validate_solved_loadout(profile, &lane.solved)?;
    Ok(PathLane {
        base,
        solved: lane.solved.clone(),
        levels_ahead: lane.levels_ahead,
        title: lane.title.clone(),
        mode: lane.mode,
    })
}

fn path_level_count(lane: &PathLane) -> u64 {
    u64::from(
        lane.base.character_level.saturating_add(lane.levels_ahead) - lane.base.character_level,
    ) + 1
}

pub fn run_path_preview_inner(
    request: &StartPathPreviewRequestDto,
    profile: &ProfileData,
    job_id: &str,
    on_progress: Option<&js_sys::Function>,
) -> Result<PathFinishedDto, AppError> {
    let lanes = request
        .requests
        .iter()
        .map(|lane| prepare_lane(lane, profile))
        .collect::<Result<Vec<_>, _>>()?;

    let mut progress = PathProgressDto {
        job_id: job_id.to_string(),
        checked: 0,
        total: lanes.iter().map(path_level_count).sum::<u64>() + 1,
        title: lanes
            .first()
            .map_or_else(String::new, |lane| lane.title.clone()),
        level: lanes.first().map_or(0, |lane| lane.base.character_level),
    };
    emit_progress(on_progress, &progress);
    let mut last_published = Instant::now();
    let mut paths = Vec::new();
    let mut failure = None;
    for lane in lanes {
        let planned_levels = path_level_count(&lane);
        let title = lane.title.clone();
        let mut completed_levels = 0;
        match build_path_preview_inner(
            lane,
            profile,
            || true,
            |level| {
                completed_levels += 1;
                progress.checked += 1;
                progress.title.clone_from(&title);
                progress.level = level;
                if last_published.elapsed() >= PATH_PROGRESS_INTERVAL {
                    emit_progress(on_progress, &progress);
                    last_published = Instant::now();
                }
            },
        ) {
            Ok(path) => {
                progress.total -= planned_levels - completed_levels;
                paths.push(path);
            }
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    let result = failure.map_or(Ok(paths), Err);
    let outcome = JobOutcome::new(result, false);
    if matches!(outcome, JobOutcome::Completed(_)) {
        progress.checked += 1;
        emit_progress(on_progress, &progress);
    }
    Ok(PathFinishedDto::new(job_id.to_string(), outcome))
}

fn build_path_preview_inner(
    lane: PathLane,
    profile: &ProfileData,
    should_continue: impl Fn() -> bool + Sync,
    mut level_complete: impl FnMut(u16),
) -> Result<PathPreviewDto, SearchError> {
    if lane.mode == PathMode::OptimumEnvelope {
        return build_optimum_envelope(lane, profile, should_continue, level_complete);
    }
    let start_state = lane.solved.stats;
    let target_level = lane.base.character_level.saturating_add(lane.levels_ahead);
    if !should_continue() {
        return Err(SearchError::Cancelled);
    }
    let evaluator = prepare_path_evaluator(&lane, target_level, profile, &should_continue)?;
    let first = evaluate_step(
        &lane,
        lane.base.character_level,
        start_state,
        None,
        profile,
        &evaluator,
        &should_continue,
    )?;
    let mut steps = vec![first.dto];
    level_complete(lane.base.character_level);

    if !should_continue() {
        return Err(SearchError::Cancelled);
    }
    let target = path_target_build(&lane, target_level, profile, &evaluator, &should_continue)?;
    if !should_continue() {
        return Err(SearchError::Cancelled);
    }
    let Some(target) = target else {
        return Ok(PathPreviewDto {
            title: lane.title,
            solved: lane.solved,
            steps,
        });
    };

    let mut current_state = start_state;
    for delta in 1..=target_level - lane.base.character_level {
        let level = lane.base.character_level.saturating_add(delta);
        let Some(next) = choose_next_step(
            &lane,
            level,
            current_state,
            target.stats,
            profile,
            &evaluator,
            &should_continue,
        )?
        else {
            break;
        };
        current_state = next.dto.stats;
        steps.push(next.dto);
        level_complete(level);
    }

    Ok(PathPreviewDto {
        title: lane.title,
        solved: lane.solved,
        steps,
    })
}

fn build_optimum_envelope(
    lane: PathLane,
    profile: &ProfileData,
    should_continue: impl Fn() -> bool + Sync,
    mut level_complete: impl FnMut(u16),
) -> Result<PathPreviewDto, SearchError> {
    let first_level = lane.base.character_level;
    let last_level = first_level.saturating_add(lane.levels_ahead);
    let levels = (first_level..=last_level).collect::<Vec<_>>();
    let mut template = lane.base.clone();
    set_path_loadout(&mut template, &lane.solved, profile);
    request::unlock_stats(&mut template);
    request::settle_upgrade_caps(&mut template, profile)?;
    let rows = optimize_level_range_with_progress(
        &template,
        &levels,
        &profile.data,
        |level| {
            level_complete(level);
            true
        },
        should_continue,
    )?;
    let mut previous = lane.solved.stats;
    let steps = rows
        .into_iter()
        .map(|entry| {
            let solved = entry.rows.into_iter().next();
            let stats = solved.as_ref().map_or(previous, |row| {
                CombatStateDto::from_array(row.stats.combat_array())
            });
            let requirement_gap = if solved.is_some() {
                0
            } else {
                requirement_gap(&lane.base, &lane.solved, stats, profile)?
            };
            let added_stat = describe_allocation_change(previous, stats);
            previous = stats;
            Ok(PathStepDto {
                level: entry.level,
                stats,
                metric: solved.as_ref().map(|row| row.score),
                added_stat,
                requirement_gap,
            })
        })
        .collect::<Result<_, SearchError>>()?;
    Ok(PathPreviewDto {
        title: lane.title,
        solved: lane.solved,
        steps,
    })
}

fn describe_allocation_change(previous: CombatStateDto, next: CombatStateDto) -> Option<String> {
    let deltas = STAT_LABELS
        .into_iter()
        .zip(previous.to_array().into_iter().zip(next.to_array()))
        .map(|(label, (previous, next))| (label, i16::from(next) - i16::from(previous)))
        .collect::<Vec<_>>();
    let changed = deltas
        .iter()
        .filter(|(_, delta)| *delta != 0)
        .collect::<Vec<_>>();
    if changed.is_empty() {
        None
    } else if changed.len() == 1 && changed[0].1 == 1 {
        Some(changed[0].0.to_string())
    } else {
        Some("respec".to_string())
    }
}

fn prepare_path_evaluator<'a>(
    lane: &PathLane,
    target_level: u16,
    profile: &'a ProfileData,
    should_continue: &(impl Fn() -> bool + Sync),
) -> Result<PreparedLoadoutEvaluator<'a>, SearchError> {
    let mut template = lane.base.clone();
    template.character_level = target_level;
    set_path_loadout(&mut template, &lane.solved, profile);
    prepare_loadout_evaluator_with_cancel(&template, &profile.data, should_continue)
}

fn path_target_build(
    lane: &PathLane,
    target_level: u16,
    profile: &ProfileData,
    evaluator: &PreparedLoadoutEvaluator<'_>,
    should_continue: &(impl Fn() -> bool + Sync),
) -> Result<Option<SolvedBuildDto>, SearchError> {
    let mut target_request = lane.base.clone();
    target_request.character_level = target_level;
    set_path_loadout(&mut target_request, &lane.solved, profile);
    request::unlock_stats(&mut target_request);
    request::set_min_stats(
        &mut target_request,
        floor_mins(&lane.base, lane.solved.stats),
    );
    evaluator
        .evaluate_with_cancel(&target_request, should_continue)
        .map(|mut rows| rows.pop().map(SolvedBuildDto::from))
}

fn choose_next_step(
    lane: &PathLane,
    level: u16,
    current_state: CombatStateDto,
    target_state: CombatStateDto,
    profile: &ProfileData,
    evaluator: &PreparedLoadoutEvaluator<'_>,
    should_continue: &(impl Fn() -> bool + Sync),
) -> Result<Option<EvaluatedPathStep>, SearchError> {
    let (current, target) = (current_state.to_array(), target_state.to_array());
    let mut candidates = Vec::new();
    for stat in 0..COMBAT_STAT_COUNT {
        if current[stat] >= target[stat] {
            continue;
        }
        let Some(next_state) = add_point(current_state, stat) else {
            continue;
        };
        if !should_continue() {
            return Err(SearchError::Cancelled);
        }
        candidates.push(evaluate_step(
            lane,
            level,
            next_state,
            Some(stat),
            profile,
            evaluator,
            should_continue,
        )?);
    }
    if !should_continue() {
        return Err(SearchError::Cancelled);
    }
    candidates.sort_by(compare_steps);
    Ok(candidates.pop())
}

fn evaluate_step(
    lane: &PathLane,
    level: u16,
    stats: CombatStateDto,
    added_stat: Option<usize>,
    profile: &ProfileData,
    evaluator: &PreparedLoadoutEvaluator<'_>,
    should_continue: &(impl Fn() -> bool + Sync),
) -> Result<EvaluatedPathStep, SearchError> {
    let mut request = lane.base.clone();
    request.character_level = level;
    set_path_loadout(&mut request, &lane.solved, profile);
    request::set_min_stats(&mut request, [0; COMBAT_STAT_COUNT]);
    request::lock_to_stats(&mut request, stats);

    let solved = evaluator
        .evaluate_with_cancel(&request, should_continue)?
        .pop();
    let requirement_gap = if solved.is_some() {
        0
    } else {
        requirement_gap(&lane.base, &lane.solved, stats, profile)?
    };
    Ok(EvaluatedPathStep {
        dto: PathStepDto {
            level,
            stats,
            metric: solved.as_ref().map(|solved| solved.score),
            added_stat: added_stat.map(|stat| STAT_LABELS[stat].to_string()),
            requirement_gap,
        },
        added_stat,
        solved,
    })
}

fn set_path_loadout(request: &mut OptimizeRequest, solved: &SolvedBuildDto, profile: &ProfileData) {
    request::pin_loadout(
        request,
        &solved.weapon_name,
        Some(&solved.affinity),
        solved.aow_name.as_deref(),
    );
    request::set_exact_upgrade(request, profile, solved.upgrade, solved.is_somber);
}

fn requirement_gap(
    base: &OptimizeRequest,
    solved: &SolvedBuildDto,
    stats: CombatStateDto,
    profile: &ProfileData,
) -> Result<u16, AppError> {
    let weapon = solved_weapon(profile, solved)?;
    let reqs = weapon.requirements;
    let effective_str = effective_str(
        stats.str_stat,
        base.two_handing || weapon.forces_two_handing(),
        weapon.disable_two_hand_bonus,
    );
    Ok(u16::from(reqs[0]).saturating_sub(effective_str)
        + u16::from(reqs[1].saturating_sub(stats.dex))
        + u16::from(reqs[2].saturating_sub(stats.int_stat))
        + u16::from(reqs[3].saturating_sub(stats.fai))
        + u16::from(reqs[4].saturating_sub(stats.arc)))
}

fn floor_mins(base: &OptimizeRequest, state: CombatStateDto) -> [u8; COMBAT_STAT_COUNT] {
    let state = state.to_array();
    std::array::from_fn(|stat| state[stat].max(base.min_combat_stats[stat]))
}

fn add_point(state: CombatStateDto, stat: usize) -> Option<CombatStateDto> {
    let mut values = state.to_array();
    if values[stat] >= MAX_STAT {
        return None;
    }
    values[stat] += 1;
    Some(CombatStateDto::from_array(values))
}

struct EvaluatedPathStep {
    dto: PathStepDto,
    added_stat: Option<usize>,
    solved: Option<OptimizeResult>,
}

fn compare_steps(left: &EvaluatedPathStep, right: &EvaluatedPathStep) -> Ordering {
    match (&left.solved, &right.solved) {
        (Some(left), Some(right)) => left.compare_numeric(right),
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        (None, None) => Ordering::Equal,
    }
    .then_with(|| right.dto.requirement_gap.cmp(&left.dto.requirement_gap))
    .then_with(|| stat_priority(right.added_stat).cmp(&stat_priority(left.added_stat)))
}

fn stat_priority(stat: Option<usize>) -> usize {
    stat.unwrap_or(COMBAT_STAT_COUNT)
}

// --- Affinity Watch ---

struct AffinityWatch {
    base: OptimizeRequest,
    solved: SolvedBuildDto,
    levels_ahead: u16,
}

pub fn run_affinity_watch_inner(
    request: &AffinityWatchRequestDto,
    profile: &ProfileData,
    job_id: &str,
    on_progress: Option<&js_sys::Function>,
) -> Result<AffinityWatchFinishedDto, AppError> {
    validate_levels_ahead(request.levels_ahead)?;
    let base = request::validate(&request.base, profile)?;
    if !uses_class_budget(profile, &base.class_name) {
        return Err(AppError::new(
            "Affinity Watch requires verified profile class budgets.",
        ));
    }
    validate_solved_loadout(profile, &request.solved)?;
    let watch = AffinityWatch {
        base,
        solved: request.solved.clone(),
        levels_ahead: request.levels_ahead,
    };

    let affinities = affinity_watch_affinities_for_profile(&watch.solved, profile);
    let levels: Vec<u16> = (0..=watch.levels_ahead)
        .map(|offset| watch.base.character_level.saturating_add(offset))
        .collect();
    let total = (affinities.len() as u64)
        .saturating_mul(levels.len() as u64)
        .max(1);
    let initial = AffinityWatchProgressDto {
        job_id: job_id.to_string(),
        checked: 0,
        total,
        affinity: watch.solved.affinity.clone(),
        level: watch.base.character_level,
    };
    emit_progress(on_progress, &initial);

    let row_requests = affinities
        .iter()
        .map(|affinity| {
            let mut row_request = watch.base.clone();
            request::pin_loadout(
                &mut row_request,
                &watch.solved.weapon_name,
                Some(affinity),
                watch.solved.aow_name.as_deref(),
            );
            request::set_exact_upgrade(
                &mut row_request,
                profile,
                watch.solved.upgrade,
                watch.solved.is_somber,
            );
            request::unlock_stats(&mut row_request);
            request::settle_upgrade_caps(&mut row_request, profile)?;
            Ok(row_request)
        })
        .collect::<Result<Vec<_>, AppError>>()?;

    // WASM executes on a single thread; AtomicBool satisfies Sync without atomic overhead.
    let mut checked = 0_u64;
    let mut last_published: Option<Instant> = None;
    let stopped = AtomicBool::new(false);

    let mut ranges = Vec::with_capacity(row_requests.len());
    for (index, row_request) in row_requests.iter().enumerate() {
        let range = optimize_level_range_with_progress(
            row_request,
            &levels,
            &profile.data,
            |level| {
                if stopped.load(AtomicOrdering::Relaxed) {
                    return false;
                }
                checked = checked.saturating_add(1);
                if last_published.is_some_and(|at| at.elapsed() < AFFINITY_PROGRESS_INTERVAL) {
                    return true;
                }
                last_published = Some(Instant::now());
                let keep_going = emit_progress_checked(
                    on_progress,
                    &AffinityWatchProgressDto {
                        job_id: job_id.to_string(),
                        checked,
                        total,
                        affinity: affinities[index].clone(),
                        level,
                    },
                );
                if !keep_going {
                    stopped.store(true, AtomicOrdering::Relaxed);
                }
                keep_going
            },
            || !stopped.load(AtomicOrdering::Relaxed),
        );
        let is_failed = matches!(range, Err(SearchError::Failed(_)));
        ranges.push(range);
        if is_failed || stopped.load(AtomicOrdering::Relaxed) {
            break;
        }
    }

    if let Some(index) = ranges
        .iter()
        .position(|range| matches!(range, Err(SearchError::Failed(_))))
    {
        let err = ranges
            .swap_remove(index)
            .expect_err("position matched an error");
        return Ok(AffinityWatchFinishedDto::new(
            job_id.to_string(),
            JobOutcome::new(Err(err), false),
        ));
    }

    let result = if stopped.load(AtomicOrdering::Relaxed) {
        Err(SearchError::Cancelled)
    } else {
        (|| -> Result<AffinityWatchPayloadDto, SearchError> {
            let mut lines = Vec::new();
            for (affinity, level_rows) in affinities.into_iter().zip(ranges) {
                let level_rows = level_rows?;
                let points: Vec<ExactAffinityWatchPoint> = level_rows
                    .into_iter()
                    .map(|entry| ExactAffinityWatchPoint {
                        level: entry.level,
                        solved: entry.rows.into_iter().next(),
                    })
                    .collect();
                if !points.iter().any(|point| point.solved.is_some()) {
                    continue;
                }
                lines.push(ExactAffinityWatchLine { affinity, points });
            }
            lines.sort_by(|left, right| compare_lines(right, left));
            let breakpoints = detect_breakpoints(&lines, &levels);
            let lines = lines.into_iter().map(AffinityWatchLineDto::from).collect();
            Ok(AffinityWatchPayloadDto { lines, breakpoints })
        })()
    };

    Ok(AffinityWatchFinishedDto::new(
        job_id.to_string(),
        JobOutcome::new(result, false),
    ))
}

#[derive(Debug)]
struct ExactAffinityWatchPoint {
    level: u16,
    solved: Option<OptimizeResult>,
}

#[derive(Debug)]
struct ExactAffinityWatchLine {
    affinity: String,
    points: Vec<ExactAffinityWatchPoint>,
}

impl From<ExactAffinityWatchLine> for AffinityWatchLineDto {
    fn from(mut line: ExactAffinityWatchLine) -> Self {
        let points: Vec<_> = line
            .points
            .iter()
            .map(|point| AffinityWatchPointDto {
                level: point.level,
                metric: point.solved.as_ref().map(|solved| solved.score),
            })
            .collect();
        let start_metric = points.first().and_then(|point| point.metric);
        let end_metric = points.last().and_then(|point| point.metric);
        let final_build = line
            .points
            .pop()
            .and_then(|point| point.solved)
            .map(SolvedBuildDto::from);
        Self {
            affinity: line.affinity,
            points,
            start_metric,
            end_metric,
            final_build,
        }
    }
}

fn affinity_watch_affinities_for_profile(
    solved: &SolvedBuildDto,
    profile: &ProfileData,
) -> Vec<String> {
    let mut affinities = affinities_for_weapon_inner(&profile.catalog_index, &solved.weapon_name);
    if let Some(aow_name) = solved.aow_name.as_deref() {
        affinities.retain(|affinity| {
            compatible_aow_names_inner(&profile.catalog_index, &solved.weapon_name, Some(affinity))
                .iter()
                .any(|candidate| candidate == aow_name)
        });
    }
    if !affinities
        .iter()
        .any(|affinity| affinity == &solved.affinity)
    {
        affinities.push(solved.affinity.clone());
    }
    affinities
        .sort_by_key(|affinity| (affinity != &solved.affinity, affinity.to_ascii_lowercase()));
    affinities
}

fn detect_breakpoints(
    lines: &[ExactAffinityWatchLine],
    levels: &[u16],
) -> Vec<AffinityBreakpointDto> {
    let mut breakpoints = Vec::new();
    let mut leader_affinity: Option<String> = None;
    for level in levels {
        let mut contenders = Vec::new();
        for line in lines {
            if let Some(point) = line.points.iter().find(|point| point.level == *level)
                && let Some(solved) = point.solved.as_ref()
            {
                contenders.push(solved);
            }
        }
        let Some(leader) = contenders
            .into_iter()
            .max_by(|left, right| compare_solved(left, right))
        else {
            continue;
        };
        if let Some(previous) = leader_affinity.as_ref()
            && previous != &leader.affinity
        {
            let outgoing = metric_at(lines, previous, *level);
            let incoming = metric_at(lines, &leader.affinity, *level);
            let lead = incoming
                .zip(outgoing)
                .map(|(incoming, outgoing)| incoming - outgoing);
            let lead_percent = incoming.zip(outgoing).and_then(|(incoming, outgoing)| {
                (outgoing.abs() > f32::EPSILON)
                    .then_some((incoming - outgoing) / outgoing.abs() * 100.0)
            });
            let quality = match lead_percent {
                None => "unknown",
                Some(value) if value.abs() <= 0.01 => "tie",
                Some(value) if value.abs() < 1.0 => "narrow",
                Some(_) => "clear",
            };
            breakpoints.push(AffinityBreakpointDto {
                level: *level,
                outgoing_affinity: previous.clone(),
                incoming_affinity: leader.affinity.clone(),
                outgoing_metric: outgoing,
                incoming_metric: incoming,
                lead,
                lead_percent,
                quality: quality.to_string(),
            });
        }
        leader_affinity = Some(leader.affinity.clone());
    }
    breakpoints
}

fn metric_at(lines: &[ExactAffinityWatchLine], affinity: &str, level: u16) -> Option<f32> {
    lines
        .iter()
        .find(|line| line.affinity == affinity)
        .and_then(|line| {
            line.points
                .iter()
                .find(|point| point.level == level)
                .and_then(|point| point.solved.as_ref().map(|solved| solved.score))
        })
}

fn compare_lines(left: &ExactAffinityWatchLine, right: &ExactAffinityWatchLine) -> Ordering {
    match (final_build(left), final_build(right)) {
        (Some(left), Some(right)) => compare_solved(left, right),
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        (None, None) => Ordering::Equal,
    }
}

fn final_build(line: &ExactAffinityWatchLine) -> Option<&OptimizeResult> {
    line.points.last().and_then(|point| point.solved.as_ref())
}

fn compare_solved(left: &OptimizeResult, right: &OptimizeResult) -> Ordering {
    left.compare_numeric(right)
        .then_with(|| right.weapon_id.cmp(&left.weapon_id))
        .then_with(|| left.upgrade.cmp(&right.upgrade))
}
