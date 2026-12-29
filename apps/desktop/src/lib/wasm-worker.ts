import init, * as wasmModule from "../wasm-pkg/er_optimizer_wasm.js";
import { errorMessage } from "./format";

type WasmModuleWithManifest = typeof wasmModule & {
  get_data_manifest?: (profileId: string) => string;
};

const {
  ar_bleed_frontier,
  build_upgrade_series,
  compatible_aow_names_for_affinity,
  get_catalog,
  get_profiles,
  get_weapon_profile,
  init_engine,
  run_affinity_watch,
  run_path_preview,
  run_search,
  solve_build,
} = wasmModule;

export type RpcMethod =
  | "get_profiles"
  | "get_catalog"
  | "get_weapon_profile"
  | "compatible_aow_names_for_affinity"
  | "get_data_manifest"
  | "solve_build"
  | "build_upgrade_series"
  | "ar_bleed_frontier";

export type JobKind = "search" | "path_preview" | "affinity_watch";

export type WorkerRequest =
  | { type: "init"; id: number; module: WebAssembly.Module }
  | { type: "rpc"; id: number; method: RpcMethod; payloadJson?: string; profileId?: string }
  | { type: "job"; jobId: string; kind: JobKind; requestJson: string };

export type WorkerResponse =
  | { type: "init_ok"; id: number; engineInitMs: number }
  | { type: "init_error"; id: number; error: string }
  | { type: "rpc_ok"; id: number; result: unknown }
  | { type: "rpc_error"; id: number; error: string }
  | { type: "progress"; jobId: string; kind: JobKind; progress: unknown }
  | { type: "finished"; jobId: string; kind: JobKind; finished: unknown }
  | { type: "job_error"; jobId: string; kind: JobKind; error: string };

interface WorkerScope {
  onmessage: ((event: MessageEvent<WorkerRequest>) => void) | null;
  postMessage: (message: WorkerResponse) => void;
}

const workerScope = self as unknown as WorkerScope;

let initialized = false;

function dispatchRpc(method: RpcMethod, payloadJson?: string, profileId?: string): string {
  switch (method) {
    case "get_profiles":
      return get_profiles();
    case "get_catalog":
      return get_catalog(profileId ?? "");
    case "get_weapon_profile":
      return get_weapon_profile(payloadJson ?? "{}");
    case "compatible_aow_names_for_affinity":
      return compatible_aow_names_for_affinity(payloadJson ?? "{}");
    case "get_data_manifest": {
      const fn = (wasmModule as WasmModuleWithManifest).get_data_manifest;
      if (typeof fn !== "function") {
        throw new Error("WASM engine is missing get_data_manifest; rebuild the web bundle.");
      }
      return fn(profileId ?? "");
    }
    case "solve_build":
      return solve_build(payloadJson ?? "{}");
    case "build_upgrade_series":
      return build_upgrade_series(payloadJson ?? "{}");
    case "ar_bleed_frontier":
      return ar_bleed_frontier(payloadJson ?? "{}");
  }
}

function dispatchJob(
  kind: JobKind,
  requestJson: string,
  jobId: string,
  onProgress: (progressJson: string) => void,
): string {
  switch (kind) {
    case "search":
      return run_search(requestJson, jobId, onProgress);
    case "path_preview":
      return run_path_preview(requestJson, jobId, onProgress);
    case "affinity_watch":
      return run_affinity_watch(requestJson, jobId, onProgress);
  }
}

async function handleInit(id: number, module: WebAssembly.Module): Promise<void> {
  try {
    await init({ module_or_path: module });
    const start = performance.now();
    init_engine();
    const engineInitMs = performance.now() - start;
    initialized = true;
    workerScope.postMessage({ type: "init_ok", id, engineInitMs });
  } catch (error) {
    workerScope.postMessage({ type: "init_error", id, error: errorMessage(error) });
  }
}

workerScope.onmessage = (event: MessageEvent<WorkerRequest>) => {
  const message = event.data;

  if (message.type === "init") {
    void handleInit(message.id, message.module);
    return;
  }

  if (!initialized) {
    const error = "WASM engine worker received a request before initialization completed.";
    if (message.type === "rpc") {
      workerScope.postMessage({ type: "rpc_error", id: message.id, error });
    } else {
      workerScope.postMessage({ type: "job_error", jobId: message.jobId, kind: message.kind, error });
    }
    return;
  }

  if (message.type === "rpc") {
    try {
      const json = dispatchRpc(message.method, message.payloadJson, message.profileId);
      workerScope.postMessage({ type: "rpc_ok", id: message.id, result: JSON.parse(json) as unknown });
    } catch (error) {
      workerScope.postMessage({ type: "rpc_error", id: message.id, error: errorMessage(error) });
    }
    return;
  }

  const { jobId, kind, requestJson } = message;
  try {
    const finishedJson = dispatchJob(kind, requestJson, jobId, (progressJson) => {
      try {
        workerScope.postMessage({
          type: "progress",
          jobId,
          kind,
          progress: JSON.parse(progressJson) as unknown,
        });
      } catch {
        // Ignore malformed transient progress payloads so the search completes cleanly.
      }
    });
    workerScope.postMessage({
      type: "finished",
      jobId,
      kind,
      finished: JSON.parse(finishedJson) as unknown,
    });
  } catch (error) {
    workerScope.postMessage({
      type: "job_error",
      jobId,
      kind,
      error: errorMessage(error),
    });
  }
};
