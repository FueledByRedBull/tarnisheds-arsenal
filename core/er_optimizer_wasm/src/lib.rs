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

#[wasm_bindgen]
pub fn init_engine() {
    #[cfg(target_arch = "wasm32")]
    er_optimizer_core::clock::set_wasm_clock_ms(js_sys::Date::now);
}

#[wasm_bindgen]
pub fn get_profiles() -> Result<String, JsValue> {
    let profiles = catalog::get_profiles_inner().map_err(to_js_err)?;
    serialize_json(&profiles, "profiles").map_err(to_js_err)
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
