use std::cell::RefCell;

use wasm_bindgen::prelude::*;

#[allow(dead_code)]
#[path = "../../../apps/desktop/src-tauri/src/errors.rs"]
mod errors;

#[allow(dead_code)]
#[path = "../../../apps/desktop/src-tauri/src/dto.rs"]
mod dto;

mod catalog;
mod engine;
mod request;

use engine::WasmEngine;
use errors::AppError;

thread_local! {
    static ENGINE: RefCell<WasmEngine> = RefCell::new(WasmEngine::new());
}

fn to_js_err(err: AppError) -> JsValue {
    JsValue::from_str(&err.message)
}

fn parse_json<T: serde::de::DeserializeOwned>(raw: &str, label: &str) -> Result<T, AppError> {
    serde_json::from_str(raw).map_err(|err| AppError::new(format!("invalid {label}: {err}")))
}

fn serialize_json<T: serde::Serialize>(value: &T, label: &str) -> Result<String, AppError> {
    serde_json::to_string(value)
        .map_err(|err| AppError::new(format!("failed to serialize {label}: {err}")))
}

#[cfg(target_arch = "wasm32")]
fn monotonic_now_ms() -> f64 {
    use std::cell::Cell;

    thread_local! {
        static PERF_NOW: Option<(JsValue, js_sys::Function)> = {
            let global = js_sys::global();
            let perf = js_sys::Reflect::get(&global, &JsValue::from_str("performance")).ok()?;
            if !perf.is_object() {
                return None;
            }
            let now = js_sys::Reflect::get(&perf, &JsValue::from_str("now"))
                .ok()?
                .dyn_into::<js_sys::Function>()
                .ok()?;
            Some((perf, now))
        };
        static LAST_MONOTONIC_MS: Cell<f64> = const { Cell::new(0.0) };
    }
    // Commit to one clock epoch per worker so transient performance.now() failures never jump
    // across epochs into Date.now() (~54-year offset).
    PERF_NOW.with(|cached| match cached {
        Some((perf, now)) => LAST_MONOTONIC_MS.with(|last| {
            let prev = last.get();
            if let Ok(ms) = now.call0(perf)
                && let Some(ms) = ms.as_f64()
                && ms.is_finite()
                && ms >= 0.0
            {
                let next = ms.max(prev);
                last.set(next);
                return next;
            }
            prev
        }),
        None => js_sys::Date::now(),
    })
}

#[wasm_bindgen]
pub fn init_engine() {
    #[cfg(target_arch = "wasm32")]
    er_optimizer_core::clock::set_wasm_clock_ms(monotonic_now_ms);
}

#[wasm_bindgen]
pub fn get_profiles() -> Result<String, JsValue> {
    let profiles = catalog::get_profiles_inner().map_err(to_js_err)?;
    serialize_json(&profiles, "profiles").map_err(to_js_err)
}

#[wasm_bindgen]
pub fn get_data_manifest(profile_id: &str) -> Result<String, JsValue> {
    ENGINE.with(|cell| {
        let engine = cell.borrow();
        let manifest = engine.data_manifest(profile_id).map_err(to_js_err)?;
        serialize_json(&manifest, "data manifest").map_err(to_js_err)
    })
}

#[wasm_bindgen]
pub fn get_catalog(profile_id: &str) -> Result<String, JsValue> {
    ENGINE.with(|cell| {
        let mut engine = cell.borrow_mut();
        let profile = engine.ensure_profile(profile_id).map_err(to_js_err)?;
        let catalog = catalog::get_catalog_inner(&profile).map_err(to_js_err)?;
        serialize_json(&catalog, "catalog").map_err(to_js_err)
    })
}

#[wasm_bindgen]
pub fn get_weapon_profile(request_json: &str) -> Result<String, JsValue> {
    let req: dto::WeaponProfileRequestDto =
        parse_json(request_json, "weapon profile request").map_err(to_js_err)?;
    ENGINE.with(|cell| {
        let mut engine = cell.borrow_mut();
        let profile = engine.ensure_profile(&req.profile_id).map_err(to_js_err)?;
        let weapon_profile = catalog::weapon_profile_checked(&req, &profile).map_err(to_js_err)?;
        serialize_json(&weapon_profile, "weapon profile").map_err(to_js_err)
    })
}

#[wasm_bindgen]
pub fn compatible_aow_names_for_affinity(request_json: &str) -> Result<String, JsValue> {
    let req: dto::CompatibleAowsForAffinityRequestDto =
        parse_json(request_json, "compatible aows request").map_err(to_js_err)?;
    ENGINE.with(|cell| {
        let mut engine = cell.borrow_mut();
        let profile = engine.ensure_profile(&req.profile_id).map_err(to_js_err)?;
        let aows = catalog::compatible_aows_inner(&req, &profile).map_err(to_js_err)?;
        serialize_json(&aows, "compatible aows").map_err(to_js_err)
    })
}

#[wasm_bindgen]
pub fn run_search(
    request_json: &str,
    job_id: &str,
    on_progress: Option<js_sys::Function>,
) -> Result<String, JsValue> {
    dto::check_len("jobId", job_id).map_err(to_js_err)?;
    let req: dto::OptimizeRequestDto =
        parse_json(request_json, "optimize request").map_err(to_js_err)?;
    let profile = ENGINE.with(|cell| {
        let mut engine = cell.borrow_mut();
        engine.ensure_profile(&req.profile_id).map_err(to_js_err)
    })?;
    let finished = engine::run_search_inner(&req, &profile, job_id, on_progress.as_ref())
        .map_err(to_js_err)?;
    serialize_json(&finished, "search result").map_err(to_js_err)
}

#[wasm_bindgen]
pub fn solve_build(request_json: &str) -> Result<String, JsValue> {
    let req: dto::SolveBuildRequestDto =
        parse_json(request_json, "solve build request").map_err(to_js_err)?;
    let profile = ENGINE.with(|cell| {
        let mut engine = cell.borrow_mut();
        engine
            .ensure_profile(&req.base.profile_id)
            .map_err(to_js_err)
    })?;
    let solved = engine::solve_build_inner(&req, &profile).map_err(to_js_err)?;
    serialize_json(&solved, "solved build").map_err(to_js_err)
}

#[wasm_bindgen]
pub fn build_upgrade_series(request_json: &str) -> Result<String, JsValue> {
    let req: dto::UpgradeSeriesRequestDto =
        parse_json(request_json, "upgrade series request").map_err(to_js_err)?;
    let profile = ENGINE.with(|cell| {
        let mut engine = cell.borrow_mut();
        engine
            .ensure_profile(&req.base.profile_id)
            .map_err(to_js_err)
    })?;
    let points = engine::build_upgrade_series_inner(&req, &profile).map_err(to_js_err)?;
    serialize_json(&points, "upgrade series").map_err(to_js_err)
}

#[wasm_bindgen]
pub fn ar_bleed_frontier(request_json: &str) -> Result<String, JsValue> {
    let req: dto::ArBleedFrontierRequestDto =
        parse_json(request_json, "AR bleed frontier request").map_err(to_js_err)?;
    let profile = ENGINE.with(|cell| {
        let mut engine = cell.borrow_mut();
        engine
            .ensure_profile(&req.base.profile_id)
            .map_err(to_js_err)
    })?;
    let points = engine::ar_bleed_frontier_inner(&req, &profile).map_err(to_js_err)?;
    serialize_json(&points, "AR bleed frontier").map_err(to_js_err)
}

#[wasm_bindgen]
pub fn run_path_preview(
    request_json: &str,
    job_id: &str,
    on_progress: Option<js_sys::Function>,
) -> Result<String, JsValue> {
    dto::check_len("jobId", job_id).map_err(to_js_err)?;
    let req: dto::StartPathPreviewRequestDto =
        parse_json(request_json, "path preview request").map_err(to_js_err)?;
    dto::validate_path_batch(req.requests.len()).map_err(to_js_err)?;
    let first_profile_id = req
        .requests
        .first()
        .map(|lane| lane.base.profile_id.clone())
        .ok_or_else(|| to_js_err(AppError::new("At least one path lane is required.")))?;
    if req
        .requests
        .iter()
        .any(|lane| lane.base.profile_id != first_profile_id)
    {
        return Err(to_js_err(AppError::new(
            "All path lanes must use the same game profile.",
        )));
    }
    let profile = ENGINE.with(|cell| {
        let mut engine = cell.borrow_mut();
        engine.ensure_profile(&first_profile_id).map_err(to_js_err)
    })?;
    let finished = engine::run_path_preview_inner(&req, &profile, job_id, on_progress.as_ref())
        .map_err(to_js_err)?;
    serialize_json(&finished, "path preview result").map_err(to_js_err)
}

#[wasm_bindgen]
pub fn run_affinity_watch(
    request_json: &str,
    job_id: &str,
    on_progress: Option<js_sys::Function>,
) -> Result<String, JsValue> {
    dto::check_len("jobId", job_id).map_err(to_js_err)?;
    let req: dto::AffinityWatchRequestDto =
        parse_json(request_json, "affinity watch request").map_err(to_js_err)?;
    let profile = ENGINE.with(|cell| {
        let mut engine = cell.borrow_mut();
        engine
            .ensure_profile(&req.base.profile_id)
            .map_err(to_js_err)
    })?;
    let finished = engine::run_affinity_watch_inner(&req, &profile, job_id, on_progress.as_ref())
        .map_err(to_js_err)?;
    serialize_json(&finished, "affinity watch result").map_err(to_js_err)
}

#[cfg(test)]
struct TestAppState {
    profiles: std::collections::HashMap<String, std::rc::Rc<engine::ProfileData>>,
}

#[cfg(test)]
impl TestAppState {
    fn profile(&self, profile_id: &str) -> Result<&engine::ProfileData, AppError> {
        self.profiles
            .get(profile_id)
            .map(std::rc::Rc::as_ref)
            .ok_or_else(|| AppError::new("profileId is not an available game profile"))
    }
}

#[cfg(test)]
fn test_app_state() -> TestAppState {
    let mut engine = WasmEngine::new();
    let mut profiles = std::collections::HashMap::new();
    for profile_id in [
        er_optimizer_core::VANILLA_PROFILE_ID,
        er_optimizer_core::CONVERGENCE_PROFILE_ID,
    ] {
        let profile = engine
            .ensure_profile(profile_id)
            .expect("embedded profile loads");
        profiles.insert(profile_id.to_string(), profile);
    }
    TestAppState { profiles }
}

#[cfg(test)]
fn test_optimize_request() -> dto::OptimizeRequestDto {
    dto::OptimizeRequestDto {
        profile_id: er_optimizer_core::VANILLA_PROFILE_ID.to_string(),
        class_name: "Samurai".to_string(),
        character_level: 9,
        vig: 12,
        mnd: 11,
        end: 13,
        str_stat: 12,
        dex: 15,
        int_stat: 9,
        fai: 8,
        arc: 8,
        min_str: 0,
        min_dex: 0,
        min_int: 0,
        min_fai: 0,
        min_arc: 0,
        lock_str: None,
        lock_dex: None,
        lock_int: None,
        lock_fai: None,
        lock_arc: None,
        standard_max_upgrade: Some(0),
        somber_max_upgrade: Some(0),
        exact_upgrade: Some(true),
        two_handing: false,
        dlc_scaling: false,
        scadutree_level: 0,
        weapon_name: Some("Uchigatana".to_string()),
        affinity: Some("Keen".to_string()),
        aow_name: None,
        weapon_type_key: None,
        somber_filter: "all".to_string(),
        filters: dto::StableFilterSetDto::default(),
        result_grouping: "automatic".to_string(),
        objective: "max_ar".to_string(),
        top_k: 1,
        requirements: None,
    }
}

#[cfg(test)]
mod commands {
    pub mod data {
        pub fn class_metadata(
            profile: &crate::engine::ProfileData,
        ) -> Vec<crate::dto::ClassMetadataDto> {
            crate::catalog::try_class_metadata(profile)
                .expect("profile manifest game version must be major.minor")
        }
    }

    pub mod optimize {
        pub fn run_search_inner(
            request: crate::dto::OptimizeRequestDto,
            state: &crate::TestAppState,
        ) -> Result<Vec<crate::dto::SolvedBuildDto>, crate::errors::AppError> {
            let profile = state.profile(&request.profile_id)?;
            let finished = crate::engine::run_search_inner(&request, profile, "test-job", None)?;
            if let Some(error) = finished.error() {
                return Err(crate::errors::AppError::new(error));
            }
            Ok(finished.rows)
        }
    }
}
