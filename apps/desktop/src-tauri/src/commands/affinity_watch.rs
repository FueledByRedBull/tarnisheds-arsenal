use std::cmp::Ordering;
use std::sync::atomic::Ordering as AtomicOrdering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::State;

/// The shortest time between published Affinity Watch progress snapshots.
const AFFINITY_PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

use crate::commands::data::{affinities_for_weapon_inner, compatible_aow_names_inner};
use crate::commands::optimize::validate_solved_loadout;
use crate::dto::{
    AffinityBreakpointDto, AffinityWatchFinishedDto, AffinityWatchJobStatusDto,
    AffinityWatchLineDto, AffinityWatchPayloadDto, AffinityWatchPointDto, AffinityWatchProgressDto,
    AffinityWatchRequestDto, SolvedBuildDto, StartSearchResponseDto, finish, validate_levels_ahead,
};
use crate::errors::{AppError, JobOutcome};
use crate::request::{self, cancel_job, job_status};
use crate::{AppState, ProfileData};
use er_optimizer_core::{
    OptimizeRequest, OptimizeResult, SearchError, optimize_level_ranges_with_progress,
};

/// An Affinity Watch request that passed validation.
struct AffinityWatch {
    base: OptimizeRequest,
    solved: SolvedBuildDto,
    levels_ahead: u16,
}

#[tauri::command]
pub fn start_affinity_watch(
    request: AffinityWatchRequestDto,
    state: State<'_, AppState>,
) -> Result<StartSearchResponseDto, AppError> {
    let (profile, watch) = prepare_affinity_watch(&request, &state)?;
    state.affinity_jobs.start(
        &state.next_job,
        AffinityWatchJobStatusDto {
            progress: None,
            finished: None,
        },
        move |job_id, cancel_flag, status| {
            let affinities = affinity_watch_affinities_for_profile(&watch.solved, &profile);
            let total = (affinities.len() as u64).saturating_mul(u64::from(watch.levels_ahead) + 1);
            let progress = AffinityWatchProgressDto {
                job_id: job_id.clone(),
                checked: 0,
                total: total.max(1),
                affinity: watch.solved.affinity.clone(),
                level: watch.base.character_level,
            };
            if let Ok(mut guard) = status.lock() {
                guard.progress = Some(progress);
            }
            let result = if cancel_flag.load(AtomicOrdering::Relaxed) {
                Err(SearchError::Cancelled)
            } else {
                build_affinity_watch_inner(
                    watch,
                    &profile,
                    &job_id,
                    |progress| {
                        if cancel_flag.load(AtomicOrdering::Relaxed) {
                            return false;
                        }
                        if let Ok(mut guard) = status.lock() {
                            guard.progress = Some(progress);
                        }
                        true
                    },
                    || !cancel_flag.load(AtomicOrdering::Relaxed),
                )
            };
            let cancel_requested = cancel_flag.load(AtomicOrdering::Relaxed);
            AffinityWatchFinishedDto::new(job_id, JobOutcome::new(result, cancel_requested))
        },
        publish_affinity_finished,
    )
}

fn prepare_affinity_watch(
    request: &AffinityWatchRequestDto,
    state: &AppState,
) -> Result<(Arc<ProfileData>, AffinityWatch), AppError> {
    validate_levels_ahead(request.levels_ahead)?;
    let profile = Arc::clone(state.profile(&request.base.profile_id)?);
    let base = request::validate(&request.base, &profile)?;
    if !crate::commands::data::uses_class_budget(&profile, &base.class_name) {
        return Err(AppError::new(
            "Affinity Watch requires verified profile class budgets.",
        ));
    }
    validate_solved_loadout(&profile, &request.solved)?;
    Ok((
        profile,
        AffinityWatch {
            base,
            solved: request.solved.clone(),
            levels_ahead: request.levels_ahead,
        },
    ))
}

fn publish_affinity_finished(
    status: &mut AffinityWatchJobStatusDto,
    outcome: Result<AffinityWatchFinishedDto, String>,
    job_id: String,
    cancelled: bool,
) {
    status.finished = Some(finish(outcome, cancelled, |error| {
        AffinityWatchFinishedDto::new(job_id, JobOutcome::Failed(error))
    }));
}

#[tauri::command]
pub fn cancel_affinity_watch(job_id: String, state: State<'_, AppState>) -> Result<bool, AppError> {
    cancel_job(&state.affinity_jobs, &job_id)
}

#[tauri::command(async)]
pub fn get_affinity_watch_status(
    job_id: String,
    state: State<'_, AppState>,
) -> Result<Option<AffinityWatchJobStatusDto>, AppError> {
    job_status(&state.affinity_jobs, &job_id)
}

fn build_affinity_watch_inner(
    watch: AffinityWatch,
    profile: &ProfileData,
    job_id: &str,
    progress_cb: impl FnMut(AffinityWatchProgressDto) -> bool + Send,
    should_continue: impl Fn() -> bool + Sync,
) -> Result<AffinityWatchPayloadDto, SearchError> {
    let solved = &watch.solved;
    let affinities = affinity_watch_affinities_for_profile(solved, profile);
    let levels: Vec<u16> = (0..=watch.levels_ahead)
        .map(|offset| watch.base.character_level.saturating_add(offset))
        .collect();
    let total = (affinities.len() as u64)
        .saturating_mul(levels.len() as u64)
        .max(1);
    let row_requests = affinities
        .iter()
        .map(|affinity| {
            let mut row_request = watch.base.clone();
            request::pin_loadout(
                &mut row_request,
                &solved.weapon_name,
                Some(affinity),
                solved.aow_name.as_deref(),
            );
            request::set_exact_upgrade(&mut row_request, profile, solved.upgrade, solved.is_somber);
            request::unlock_stats(&mut row_request);
            request::settle_upgrade_caps(&mut row_request, profile)?;
            Ok(row_request)
        })
        .collect::<Result<Vec<_>, AppError>>()?;
    // Affinities run concurrently; one lock keeps published progress counts increasing
    // and throttles snapshots while cancellation is still checked on every callback.
    let progress = Mutex::new((0_u64, Option::<Instant>::None, false, progress_cb));
    let mut ranges = optimize_level_ranges_with_progress(
        &row_requests,
        &levels,
        &profile.data,
        |index, level| {
            if !should_continue() {
                return false;
            }
            // Poisoned only by a panicking progress callback; that panic reaches the job as
            // an error once the siblings stop here.
            let Ok(mut progress) = progress.lock() else {
                return false;
            };
            if progress.2 {
                return false;
            }
            progress.0 = progress.0.saturating_add(1);
            let checked = progress.0;
            if progress
                .1
                .is_some_and(|at| at.elapsed() < AFFINITY_PROGRESS_INTERVAL)
            {
                return true;
            }
            progress.1 = Some(Instant::now());
            let keep_going = (progress.3)(AffinityWatchProgressDto {
                job_id: job_id.to_owned(),
                checked,
                total,
                affinity: affinities[index].clone(),
                level,
            });
            if !keep_going {
                progress.2 = true;
            }
            keep_going
        },
        &should_continue,
    );
    // Another affinity's failure cancels the rest; report the failure.
    if let Some(index) = ranges
        .iter()
        .position(|range| matches!(range, Err(SearchError::Failed(_))))
    {
        return Err(ranges
            .swap_remove(index)
            .expect_err("position matched an error"));
    }

    let mut lines = Vec::new();
    for (affinity, level_rows) in affinities.into_iter().zip(ranges) {
        let level_rows = level_rows?;
        let points: Vec<ExactAffinityWatchPoint> = level_rows
            .into_iter()
            .map(|entry| {
                let solved = entry.rows.into_iter().next();
                ExactAffinityWatchPoint {
                    level: entry.level,
                    solved,
                }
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

#[cfg(test)]
mod integration_tests {
    use super::*;
    use crate::commands::optimize::run_search_inner;

    #[test]
    fn breakpoints_mark_each_leader_change_with_its_margin() {
        let state = crate::test_app_state();
        let data = &state.profile("vanilla").unwrap().data;
        let solve = |affinity: &str, character_level: u16| {
            let mut request = crate::test_optimize_request();
            request.affinity = Some(affinity.to_string());
            request.character_level = character_level;
            let request = er_optimizer_core::OptimizeRequest::try_from(&request).unwrap();
            er_optimizer_core::optimize(&request, data)
                .unwrap()
                .pop()
                .unwrap()
        };
        let line = |affinity: &str, first: OptimizeResult, second: OptimizeResult| {
            ExactAffinityWatchLine {
                affinity: affinity.to_string(),
                points: vec![
                    ExactAffinityWatchPoint {
                        level: 9,
                        solved: Some(first),
                    },
                    ExactAffinityWatchPoint {
                        level: 10,
                        solved: Some(second),
                    },
                ],
            }
        };
        // Builds from more levels lead, so Keen leads at 9 and Heavy takes over at 10.
        let (keen_low, keen_high) = (solve("Keen", 9), solve("Keen", 80));
        let (heavy_low, heavy_high) = (solve("Heavy", 9), solve("Heavy", 80));
        assert!(keen_high.compare_numeric(&heavy_low).is_gt());
        assert!(heavy_high.compare_numeric(&keen_low).is_gt());
        let (outgoing, incoming) = (keen_low.score, heavy_high.score);
        let lines = [
            line("Keen", keen_high, keen_low),
            line("Heavy", heavy_low, heavy_high),
        ];

        let breakpoints = detect_breakpoints(&lines, &[9, 10]);
        assert_eq!(breakpoints.len(), 1);
        let breakpoint = &breakpoints[0];
        assert_eq!(breakpoint.level, 10);
        assert_eq!(breakpoint.outgoing_affinity, "Keen");
        assert_eq!(breakpoint.incoming_affinity, "Heavy");
        assert_eq!(breakpoint.outgoing_metric, Some(outgoing));
        assert_eq!(breakpoint.incoming_metric, Some(incoming));
        assert_eq!(breakpoint.lead, Some(incoming - outgoing));
        assert_eq!(
            breakpoint.lead_percent,
            Some((incoming - outgoing) / outgoing * 100.0)
        );
        assert!(breakpoint.lead_percent.unwrap() >= 1.0);
        assert_eq!(breakpoint.quality, "clear");
    }

    #[test]
    fn sparse_endpoints_do_not_use_another_level() {
        let state = crate::test_app_state();
        let seed_request =
            er_optimizer_core::OptimizeRequest::try_from(&crate::test_optimize_request()).unwrap();
        let seed =
            er_optimizer_core::optimize(&seed_request, &state.profile("vanilla").unwrap().data)
                .unwrap()
                .pop()
                .unwrap();
        for availability in [
            [false, true, false],
            [false, true, true],
            [true, true, false],
            [false, false, false],
            [false, false, true],
            [true, true, true],
        ] {
            let line = ExactAffinityWatchLine {
                affinity: "Keen".into(),
                points: availability
                    .into_iter()
                    .enumerate()
                    .map(|(offset, available)| ExactAffinityWatchPoint {
                        level: 9 + offset as u16,
                        solved: available.then(|| seed.clone()),
                    })
                    .collect(),
            };
            assert_eq!(
                final_build(&line).is_some(),
                availability[2],
                "{availability:?}"
            );
            let wire = AffinityWatchLineDto::from(line);
            assert_eq!(
                wire.start_metric,
                availability[0].then_some(seed.score),
                "{availability:?}"
            );
            assert_eq!(
                wire.end_metric,
                availability[2].then_some(seed.score),
                "{availability:?}"
            );
            assert_eq!(
                wire.final_build.is_some(),
                availability[2],
                "{availability:?}"
            );
            assert_eq!(
                wire.points
                    .iter()
                    .map(|point| point.metric.is_some())
                    .collect::<Vec<_>>(),
                availability
            );
        }
    }

    #[test]
    fn affinity_publisher_cancels_completed_payload_and_preserves_errors() {
        let state = crate::test_app_state();
        let profile = state
            .profile(er_optimizer_core::VANILLA_PROFILE_ID)
            .unwrap();
        let payload =
            build_affinity_watch_inner(request(&state), profile, "", |_| true, || true).unwrap();
        assert!(!payload.lines.is_empty());
        let mut status = AffinityWatchJobStatusDto {
            progress: None,
            finished: None,
        };
        publish_affinity_finished(
            &mut status,
            Ok(AffinityWatchFinishedDto::new(
                "affinity-publish".into(),
                JobOutcome::Completed(payload),
            )),
            "affinity-publish".into(),
            true,
        );
        let finished = status.finished.take().unwrap();
        assert!(finished.cancelled());
        assert!(finished.payload.is_none());
        assert!(finished.error().is_none());

        for outcome in [
            Ok(AffinityWatchFinishedDto::new(
                "affinity-publish".into(),
                JobOutcome::Failed("calculation failed".into()),
            )),
            Err(String::from("worker panicked")),
        ] {
            let expected_error = match &outcome {
                Ok(finished) => finished.error().unwrap(),
                Err(error) => error.as_str(),
            }
            .to_string();
            publish_affinity_finished(&mut status, outcome, "affinity-publish".into(), true);
            let finished = status.finished.take().unwrap();
            assert_eq!(finished.error(), Some(expected_error.as_str()));
            assert!(!finished.cancelled());
            assert!(finished.payload.is_none());
        }
    }

    fn request(state: &AppState) -> AffinityWatch {
        let base = crate::test_optimize_request();
        let solved = run_search_inner(base.clone(), state)
            .expect("seed search succeeds")
            .pop()
            .expect("seed build exists");
        let request = AffinityWatchRequestDto {
            base,
            solved,
            levels_ahead: 0,
        };
        prepare_affinity_watch(&request, state)
            .expect("seed request validates")
            .1
    }

    #[test]
    fn packaged_snapshot_executes_real_affinity_command_logic() {
        let state = crate::test_app_state();
        let mut request = request(&state);
        request.levels_ahead = 2;
        let profile = state
            .profile(er_optimizer_core::VANILLA_PROFILE_ID)
            .expect("Vanilla profile exists");
        let payload = build_affinity_watch_inner(request, profile, "", |_| true, || true)
            .expect("real affinity watch succeeds");
        assert!(!payload.lines.is_empty());
        assert!(payload.lines.iter().all(|line| line.points.len() == 3));
        assert!(payload.lines.iter().all(|line| {
            line.points
                .windows(2)
                .all(|pair| pair[0].level + 1 == pair[1].level)
        }));
    }

    #[test]
    fn real_affinity_command_honors_cancellation() {
        let state = crate::test_app_state();
        let profile = state
            .profile(er_optimizer_core::VANILLA_PROFILE_ID)
            .expect("Vanilla profile exists");
        let error = build_affinity_watch_inner(request(&state), profile, "", |_| false, || true)
            .expect_err("cancelled affinity watch must fail closed");
        assert_eq!(error, SearchError::Cancelled);
    }

    #[test]
    fn affinity_watch_throttles_progress_and_keeps_checked_monotonic() {
        let state = crate::test_app_state();
        let profile = state
            .profile(er_optimizer_core::VANILLA_PROFILE_ID)
            .expect("Vanilla profile exists");
        let mut watch = request(&state);
        watch.levels_ahead = 20;
        let affinities = affinity_watch_affinities_for_profile(&watch.solved, profile);
        let expected_total = (affinities.len() as u64) * 21;
        let mut snapshots = Vec::new();
        let payload = build_affinity_watch_inner(
            watch,
            profile,
            "affinity-throttle",
            |snapshot| {
                snapshots.push(snapshot);
                true
            },
            || true,
        )
        .expect("affinity watch succeeds");
        assert!(!payload.lines.is_empty());
        assert!(!snapshots.is_empty(), "initial snapshot must be published");
        assert_eq!(snapshots[0].checked, 1);
        assert_eq!(snapshots[0].total, expected_total);
        assert!(
            snapshots.len() < expected_total as usize,
            "expected throttling ({} snapshots for {expected_total} callbacks)",
            snapshots.len()
        );
        assert!(
            snapshots
                .windows(2)
                .all(|pair| pair[0].checked < pair[1].checked),
            "published checked counts must be strictly increasing"
        );
    }

    #[test]
    fn real_affinity_command_propagates_nested_cancellation_without_partial_payload() {
        let state = crate::test_app_state();
        let nested_request = || {
            let mut watch = request(&state);
            watch.levels_ahead = 20;
            watch
        };
        let profile = state
            .profile(er_optimizer_core::VANILLA_PROFILE_ID)
            .expect("Vanilla profile exists");
        // Count a complete run's cancellation checks, then cancel eight checks before its end:
        // well inside nested level evaluation, whatever preparation's batching.
        let total_polls = std::sync::atomic::AtomicUsize::new(0);
        build_affinity_watch_inner(
            nested_request(),
            profile,
            "",
            |_| true,
            || {
                total_polls.fetch_add(1, AtomicOrdering::Relaxed);
                true
            },
        )
        .expect("uncancelled affinity watch completes");
        let cancel_after = total_polls.into_inner() - 8;
        let affinities = affinity_watch_affinities_for_profile(&nested_request().solved, profile);
        let polls = std::sync::atomic::AtomicUsize::new(0);
        let error = build_affinity_watch_inner(
            nested_request(),
            profile,
            "",
            |_| true,
            || polls.fetch_add(1, AtomicOrdering::Relaxed) + 1 < cancel_after,
        )
        .expect_err("nested affinity cancellation must not return a partial payload");
        assert_eq!(error, SearchError::Cancelled);
        // Affinities run concurrently: each stops at its first refused check.
        let refused = polls.into_inner() + 1 - cancel_after;
        assert!(
            (1..=affinities.len()).contains(&refused),
            "{refused} refused checks for {} affinities",
            affinities.len()
        );
    }

    #[test]
    #[ignore = "release-mode workflow benchmark"]
    fn workflow_benchmark_affinity_watch() {
        let state = crate::test_app_state();
        let profile = state
            .profile(er_optimizer_core::VANILLA_PROFILE_ID)
            .expect("Vanilla profile exists");
        let repeats = std::env::var("ER_BENCH_REPEATS")
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(3)
            .max(1);
        for horizon in [10_u16, 50, 200] {
            let mut durations = Vec::with_capacity(repeats);
            let mut affinity_count = 0;
            let mut serialization_ms = Vec::new();
            let mut expected = None;
            let mut bytes = 0;
            for sample in 0..=repeats {
                let mut benchmark_request = request(&state);
                benchmark_request.levels_ahead = horizon;
                benchmark_request.solved.aow_name = None;
                let started = std::time::Instant::now();
                let payload =
                    build_affinity_watch_inner(benchmark_request, profile, "", |_| true, || true)
                        .expect("benchmark affinity watch succeeds");
                let elapsed = started.elapsed().as_secs_f64() * 1_000.0;
                affinity_count = payload.lines.len();
                let serialized_at = std::time::Instant::now();
                let encoded = serde_json::to_vec(&payload).unwrap();
                let serialization = serialized_at.elapsed().as_secs_f64() * 1000.0;
                bytes = encoded.len();
                if let Some(expected) = &expected {
                    assert_eq!(&encoded, expected);
                } else {
                    expected = Some(encoded);
                }
                if sample > 0 {
                    durations.push(elapsed);
                    serialization_ms.push(serialization);
                }
            }
            durations.sort_by(f64::total_cmp);
            println!(
                "WORKFLOW_BENCH {}",
                serde_json::json!({
                    "workflow": "affinity_watch",
                    "model_version": state.profile("vanilla").unwrap().data.model_version,
                    "horizon": horizon,
                    "affinities": affinity_count,
                    "serialized_bytes": bytes,
                    "results": serde_json::from_slice::<serde_json::Value>(
                        expected.as_deref().expect("warmup payload")
                    )
                    .unwrap(),
                    "serialization_samples_ms": serialization_ms,
                    "repeats": repeats,
                    "median_ms": durations[durations.len() / 2],
                    "best_ms": durations[0],
                    "worst_ms": durations[durations.len() - 1],
                    "samples_ms": durations,
                })
            );
        }
    }
}

#[cfg(test)]
mod hostile_request_tests {
    use super::*;
    use crate::commands::optimize::run_search_inner;
    use crate::dto::MAX_LEVELS_AHEAD;
    use crate::{assert_hostile_values_rejected, assert_rejected_quickly, oversized_text};

    fn seed(state: &AppState) -> AffinityWatchRequestDto {
        let base = crate::test_optimize_request();
        let solved = run_search_inner(base.clone(), state)
            .expect("seed search succeeds")
            .pop()
            .expect("seed build exists");
        AffinityWatchRequestDto {
            base,
            solved,
            levels_ahead: 1,
        }
    }

    /// The validation of `start_affinity_watch` followed by the calculation.
    fn run(state: &AppState, request: AffinityWatchRequestDto) -> Result<(), SearchError> {
        let (profile, watch) = prepare_affinity_watch(&request, state)?;
        build_affinity_watch_inner(watch, &profile, "", |_| true, || true).map(|_| ())
    }

    #[test]
    fn affinity_watch_rejects_every_hostile_base_value() {
        let state = crate::test_app_state();
        let seed = seed(&state);
        assert_hostile_values_rejected("start_affinity_watch", |base| {
            let mut request = seed.clone();
            request.base = base;
            run(&state, request)
        });
    }

    #[test]
    fn affinity_watch_job_ids_are_bounded() {
        let state = crate::test_app_state();
        assert_rejected_quickly("cancel_affinity_watch", || {
            cancel_job(&state.affinity_jobs, &oversized_text())
        });
        assert_rejected_quickly("get_affinity_watch_status", || {
            job_status(&state.affinity_jobs, &oversized_text())
        });
    }

    #[test]
    fn affinity_watch_rejects_hostile_request_values() {
        let state = crate::test_app_state();
        let seed = seed(&state);
        let mut cases: Vec<(String, AffinityWatchRequestDto)> = Vec::new();
        for levels_ahead in [MAX_LEVELS_AHEAD + 1, u16::MAX] {
            let mut request = seed.clone();
            request.levels_ahead = levels_ahead;
            cases.push((format!("levels_ahead {levels_ahead}"), request));
        }
        for character_level in [700, u16::MAX] {
            let mut request = seed.clone();
            request.base.character_level = character_level;
            request.levels_ahead = MAX_LEVELS_AHEAD;
            cases.push((format!("character_level {character_level}"), request));
        }
        let mut request = seed.clone();
        request.solved.upgrade = u8::MAX;
        cases.push(("solved.upgrade".into(), request));
        let mut request = seed.clone();
        request.solved.weapon_name = oversized_text();
        cases.push(("solved.weaponName".into(), request));
        let mut request = seed.clone();
        request.solved.aow_name = Some(oversized_text());
        cases.push(("solved.aowName".into(), request));
        for (label, request) in cases {
            assert_rejected_quickly(&format!("start_affinity_watch: {label}"), || {
                run(&state, request)
            });
        }
    }
}
