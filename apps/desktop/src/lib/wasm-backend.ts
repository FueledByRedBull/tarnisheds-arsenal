import wasmUrl from "../wasm-pkg/er_optimizer_wasm_bg.wasm?url";
import { errorMessage } from "./format";
import { cancelledError } from "./native-jobs";
import type {
  AffinityWatchFinishedDto,
  AffinityWatchProgressDto,
  AffinityWatchRequestDto,
  CatalogDto,
  OptimizeRequestDto,
  PathFinishedDto,
  PathProgressDto,
  SearchFinishedDto,
  SearchProgressDto,
  StartPathPreviewRequestDto,
  StartSearchResponseDto,
} from "./types";
import type { JobKind, RpcMethod, WorkerRequest, WorkerResponse } from "./wasm-worker";

const STATUS_WAIT_TIMEOUT_MS = 45;

let wasmModulePromise: Promise<WebAssembly.Module> | null = null;
let wasmCompileMs = 0;
let firstProfilesMs: number | null = null;
const firstCatalogMs: Record<string, number> = {};
let messageSeq = 0;
let jobSeq = 0;

interface PendingRpc {
  resolve: (value: unknown) => void;
  reject: (error: Error) => void;
}

interface WorkerSlot {
  worker: Worker | null;
  ready: Promise<Worker> | null;
  generation: number;
  pendingRpcs: Map<number, PendingRpc>;
  onJobMessage?: (message: Extract<WorkerResponse, { type: "progress" | "finished" | "job_error" }>) => void;
  onWorkerFailure?: (message: string) => void;
}

async function compileWasmModule(): Promise<WebAssembly.Module> {
  if (wasmModulePromise) return wasmModulePromise;
  wasmModulePromise = (async () => {
    const start = performance.now();
    let compiled: WebAssembly.Module;
    try {
      compiled = await WebAssembly.compileStreaming(fetch(wasmUrl));
    } catch {
      const response = await fetch(wasmUrl);
      if (!response.ok) {
        throw new Error(`Failed to load WASM engine (${response.status} ${response.statusText}).`);
      }
      const bytes = await response.arrayBuffer();
      compiled = await WebAssembly.compile(bytes);
    }
    wasmCompileMs = performance.now() - start;
    return compiled;
  })().catch((error: unknown) => {
    wasmModulePromise = null;
    throw error;
  });
  return wasmModulePromise;
}

function rejectPendingRpcs(slot: WorkerSlot, reason: string): void {
  const err = new Error(reason);
  for (const pending of slot.pendingRpcs.values()) {
    pending.reject(err);
  }
  slot.pendingRpcs.clear();
}

function createWorkerSlot(
  onJobMessage?: WorkerSlot["onJobMessage"],
  onWorkerFailure?: WorkerSlot["onWorkerFailure"],
): WorkerSlot {
  return {
    worker: null,
    ready: null,
    generation: 0,
    pendingRpcs: new Map(),
    onJobMessage,
    onWorkerFailure,
  };
}

function ensureWorkerReady(slot: WorkerSlot): Promise<Worker> {
  if (slot.ready) return slot.ready;

  const generation = ++slot.generation;
  const readyPromise = (async (): Promise<Worker> => {
    const module = await compileWasmModule();
    if (slot.generation !== generation) {
      throw new Error("WASM worker initialization superseded.");
    }

    const worker = new Worker(new URL("./wasm-worker.ts", import.meta.url), {
      type: "module",
    });
    slot.worker = worker;

    await new Promise<void>((resolve, reject) => {
      const initId = ++messageSeq;

      const handleFailure = (reason: string) => {
        if (slot.generation !== generation) return;
        rejectPendingRpcs(slot, reason);
        slot.worker?.terminate();
        slot.worker = null;
        slot.ready = null;
        reject(new Error(reason));
        slot.onWorkerFailure?.(reason);
      };

      worker.onmessage = (event: MessageEvent<WorkerResponse>) => {
        if (slot.generation !== generation) return;
        const msg = event.data;

        if (msg.type === "init_ok" && msg.id === initId) {
          resolve();
          return;
        }
        if (msg.type === "init_error" && msg.id === initId) {
          handleFailure(msg.error);
          return;
        }
        if (msg.type === "rpc_ok") {
          const pending = slot.pendingRpcs.get(msg.id);
          if (pending) {
            slot.pendingRpcs.delete(msg.id);
            pending.resolve(msg.result);
          }
          return;
        }
        if (msg.type === "rpc_error") {
          const pending = slot.pendingRpcs.get(msg.id);
          if (pending) {
            slot.pendingRpcs.delete(msg.id);
            pending.reject(new Error(msg.error));
          }
          return;
        }
        if (msg.type === "progress" || msg.type === "finished" || msg.type === "job_error") {
          slot.onJobMessage?.(msg);
        }
      };

      worker.onerror = (event) => {
        event.preventDefault();
        handleFailure(event.message || "WASM worker crashed unexpectedly.");
      };

      worker.onmessageerror = () => {
        handleFailure("Failed to deserialize message from WASM worker.");
      };

      const initRequest: WorkerRequest = { type: "init", id: initId, module };
      worker.postMessage(initRequest);
    });

    return worker;
  })().catch((error: unknown) => {
    if (slot.generation === generation) {
      slot.worker?.terminate();
      slot.worker = null;
      slot.ready = null;
    }
    throw error;
  });

  slot.ready = readyPromise;
  return readyPromise;
}

function terminateWorker(slot: WorkerSlot): void {
  slot.generation += 1;
  rejectPendingRpcs(slot, "WASM worker was terminated.");
  if (slot.worker) {
    slot.worker.terminate();
    slot.worker = null;
  }
  slot.ready = null;
}

type AnalysisRpcMethod = "solve_build" | "build_upgrade_series" | "ar_bleed_frontier";

const ANALYSIS_POOL_CONCURRENCY = 2;

interface AnalysisPoolSlot {
  workerSlot: WorkerSlot;
  busy: boolean;
  activeTask: QueuedAnalysisTask | null;
}

interface QueuedAnalysisTask {
  method: AnalysisRpcMethod;
  payloadJson: string;
  signal?: AbortSignal;
  settled: boolean;
  slot: AnalysisPoolSlot | null;
  resolve: (value: unknown) => void;
  reject: (error: unknown) => void;
  onAbort: () => void;
}

function createAnalysisPool(concurrency: number) {
  const slots: AnalysisPoolSlot[] = Array.from({ length: concurrency }, () => ({
    workerSlot: createWorkerSlot(),
    busy: false,
    activeTask: null,
  }));
  const queue: QueuedAnalysisTask[] = [];

  const drain = () => {
    while (queue.length > 0) {
      const slot = slots.find((candidate) => !candidate.busy);
      if (!slot) return;
      const task = queue.shift()!;
      if (task.settled) continue;
      if (task.signal?.aborted) {
        task.settled = true;
        task.signal.removeEventListener("abort", task.onAbort);
        task.reject(cancelledError());
        continue;
      }

      slot.busy = true;
      slot.activeTask = task;
      task.slot = slot;

      void callRpc(slot.workerSlot, task.method, { payloadJson: task.payloadJson }).then(
        (result) => {
          if (task.settled) return;
          task.settled = true;
          task.signal?.removeEventListener("abort", task.onAbort);
          slot.activeTask = null;
          slot.busy = false;
          task.resolve(result);
          drain();
        },
        (error: unknown) => {
          if (task.settled) return;
          task.settled = true;
          task.signal?.removeEventListener("abort", task.onAbort);
          slot.activeTask = null;
          slot.busy = false;
          task.reject(error);
          drain();
        },
      );
    }
  };

  return {
    run<T>(method: AnalysisRpcMethod, payloadJson: string, signal?: AbortSignal): Promise<T> {
      if (signal?.aborted) {
        return Promise.reject(cancelledError());
      }
      return new Promise<T>((resolve, reject) => {
        const task: QueuedAnalysisTask = {
          method,
          payloadJson,
          signal,
          settled: false,
          slot: null,
          resolve: (value) => resolve(value as T),
          reject,
          onAbort: () => {
            if (task.settled) return;
            task.settled = true;
            signal?.removeEventListener("abort", task.onAbort);
            if (task.slot) {
              const busySlot = task.slot;
              task.slot = null;
              busySlot.activeTask = null;
              busySlot.busy = false;
              terminateWorker(busySlot.workerSlot);
              reject(cancelledError());
              drain();
              return;
            }
            const index = queue.indexOf(task);
            if (index !== -1) queue.splice(index, 1);
            reject(cancelledError());
          },
        };
        signal?.addEventListener("abort", task.onAbort, { once: true });
        queue.push(task);
        drain();
      });
    },
  };
}

async function callRpc<T>(
  slot: WorkerSlot,
  method: RpcMethod,
  payload?: { payloadJson?: string; profileId?: string },
): Promise<T> {
  const worker = await ensureWorkerReady(slot);
  const id = ++messageSeq;
  return new Promise<T>((resolve, reject) => {
    slot.pendingRpcs.set(id, {
      resolve: (value) => resolve(value as T),
      reject,
    });
    const request: WorkerRequest = {
      type: "rpc",
      id,
      method,
      payloadJson: payload?.payloadJson,
      profileId: payload?.profileId,
    };
    try {
      worker.postMessage(request);
    } catch (error) {
      slot.pendingRpcs.delete(id);
      reject(error instanceof Error ? error : new Error(errorMessage(error)));
    }
  });
}

interface JobRecord<TProgress, TFinished> {
  jobId: string;
  progress: TProgress | null;
  finished: TFinished | null;
  waiters: Set<() => void>;
}

function notifyWaiters<TProgress, TFinished>(record: JobRecord<TProgress, TFinished>): void {
  if (record.waiters.size === 0) return;
  const callbacks = Array.from(record.waiters);
  record.waiters.clear();
  for (const callback of callbacks) callback();
}

function waitForUpdateOrTimeout<TProgress, TFinished>(
  record: JobRecord<TProgress, TFinished>,
  timeoutMs: number,
): Promise<void> {
  return new Promise<void>((resolve) => {
    let settled = false;
    const onWake = () => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      record.waiters.delete(onWake);
      resolve();
    };
    const timer = setTimeout(onWake, timeoutMs);
    record.waiters.add(onWake);
  });
}

interface ManagedJobQueue<TProgress, TFinished, TStatus> {
  start(requestJson: string, initialProgress: Omit<TProgress, "jobId">): StartSearchResponseDto;
  cancel(jobId: string): boolean;
  status(jobId: string): Promise<TStatus | null>;
  waitForFinished(jobId: string): Promise<TFinished>;
}

function createManagedJobQueue<
  TProgress extends { jobId: string },
  TFinished extends { jobId: string; cancelled: boolean; error: string | null },
>(
  label: string,
  prefix: string,
  kind: JobKind,
  emptyResult: (jobId: string, cancelled: boolean, error: string | null) => TFinished,
): ManagedJobQueue<TProgress, TFinished, { progress: TProgress | null; finished: TFinished | null }> {
  let active: JobRecord<TProgress, TFinished> | null = null;

  const finalize = (jobId: string, finished: TFinished) => {
    if (!active || active.jobId !== jobId || active.finished !== null) return;
    active.finished = finished;
    notifyWaiters(active);
  };

  const slot = createWorkerSlot(
    (msg) => {
      if (!active || active.jobId !== msg.jobId || active.finished !== null) return;
      if (msg.type === "progress") {
        active.progress = msg.progress as TProgress;
        notifyWaiters(active);
      } else if (msg.type === "finished") {
        finalize(msg.jobId, msg.finished as TFinished);
      } else {
        finalize(msg.jobId, emptyResult(msg.jobId, false, msg.error));
      }
    },
    (reason) => {
      if (active && active.finished === null) {
        finalize(active.jobId, emptyResult(active.jobId, false, reason));
      }
    },
  );

  return {
    start(requestJson: string, initialProgress: Omit<TProgress, "jobId">): StartSearchResponseDto {
      if (active && active.finished === null) {
        throw new Error(`${label} job is already running. Stop or wait for it before starting another.`);
      }
      jobSeq += 1;
      const jobId = `wasm-${prefix}-${jobSeq}`;
      const record: JobRecord<TProgress, TFinished> = {
        jobId,
        progress: { ...initialProgress, jobId } as TProgress,
        finished: null,
        waiters: new Set(),
      };
      active = record;

      void ensureWorkerReady(slot).then(
        (worker) => {
          if (active !== record || record.finished !== null) return;
          const message: WorkerRequest = { type: "job", jobId, kind, requestJson };
          try {
            worker.postMessage(message);
          } catch (error) {
            finalize(jobId, emptyResult(jobId, false, errorMessage(error)));
          }
        },
        (error: unknown) => {
          if (active !== record || record.finished !== null) return;
          finalize(jobId, emptyResult(jobId, false, errorMessage(error)));
        },
      );

      return { jobId };
    },

    cancel(jobId: string): boolean {
      if (!active || active.jobId !== jobId || active.finished !== null) return false;
      finalize(jobId, emptyResult(jobId, true, null));
      terminateWorker(slot);
      return true;
    },

    async status(jobId: string): Promise<{ progress: TProgress | null; finished: TFinished | null } | null> {
      if (!active || active.jobId !== jobId) return null;
      const record = active;
      if (record.finished === null) {
        await waitForUpdateOrTimeout(record, STATUS_WAIT_TIMEOUT_MS);
      }
      return {
        progress: record.progress,
        finished: record.finished,
      };
    },

    async waitForFinished(jobId: string): Promise<TFinished> {
      if (!active || active.jobId !== jobId) {
        throw new Error(`Unknown ${label.toLowerCase()} job ${jobId}.`);
      }
      const record = active;
      while (record.finished === null) {
        await new Promise<void>((resolve) => {
          record.waiters.add(resolve);
        });
      }
      return record.finished;
    },
  };
}

// Dedicated fast worker for metadata RPCs so heavy analysis never blocks or terminates it.
const metadataSlot = createWorkerSlot();

// Bounded 2-slot terminable pool for heavy single-shot analysis RPCs.
const analysisPool = createAnalysisPool(ANALYSIS_POOL_CONCURRENCY);

// Independent terminable worker queues matching runtime-invariants.md.
// Paths and Affinity Watch spawn lazily on first use.
const searchQueue = createManagedJobQueue<SearchProgressDto, SearchFinishedDto>(
  "Search",
  "search",
  "search",
  (jobId, cancelled, error) => ({ jobId, cancelled, rows: [], error, setups: 0 }),
);

const pathQueue = createManagedJobQueue<PathProgressDto, PathFinishedDto>(
  "Path",
  "path",
  "path_preview",
  (jobId, cancelled, error) => ({ jobId, cancelled, paths: [], error }),
);

const affinityQueue = createManagedJobQueue<AffinityWatchProgressDto, AffinityWatchFinishedDto>(
  "Affinity watch",
  "affinity",
  "affinity_watch",
  (jobId, cancelled, error) => ({ jobId, cancelled, payload: null, error }),
);

function jobIdArg(args?: Record<string, unknown>): string {
  return typeof args?.jobId === "string" ? args.jobId : "";
}

export async function wasmInvoke<T>(
  command: string,
  args?: Record<string, unknown>,
  signal?: AbortSignal,
): Promise<T> {
  switch (command) {
    case "get_profiles": {
      const start = performance.now();
      const result = await callRpc<T>(metadataSlot, "get_profiles");
      if (firstProfilesMs === null) firstProfilesMs = performance.now() - start;
      return result;
    }
    case "get_catalog": {
      const profileId = typeof args?.profileId === "string" ? args.profileId : "vanilla";
      const start = performance.now();
      const result = await callRpc<T>(metadataSlot, "get_catalog", { profileId });
      if (firstCatalogMs[profileId] === undefined) {
        firstCatalogMs[profileId] = performance.now() - start;
      }
      return result;
    }
    case "get_data_manifest": {
      const profileId = typeof args?.profileId === "string" ? args.profileId : "vanilla";
      return callRpc<T>(metadataSlot, "get_data_manifest", { profileId });
    }
    case "get_weapon_profile":
      return callRpc<T>(metadataSlot, "get_weapon_profile", {
        payloadJson: JSON.stringify(args?.request ?? {}),
      });
    case "compatible_aow_names_for_affinity":
      return callRpc<T>(metadataSlot, "compatible_aow_names_for_affinity", {
        payloadJson: JSON.stringify(args?.request ?? {}),
      });
    case "solve_build":
      return analysisPool.run<T>("solve_build", JSON.stringify(args?.request ?? {}), signal);
    case "build_upgrade_series":
      return analysisPool.run<T>("build_upgrade_series", JSON.stringify(args?.request ?? {}), signal);
    case "ar_bleed_frontier":
      return analysisPool.run<T>("ar_bleed_frontier", JSON.stringify(args?.request ?? {}), signal);
    case "start_search":
      return searchQueue.start(JSON.stringify(args?.request ?? {}), {
        checked: 0,
        total: 0,
        eligible: 0,
        bestScore: 0,
        elapsedMs: 0,
      }) as T;
    case "cancel_search":
      return searchQueue.cancel(jobIdArg(args)) as T;
    case "get_search_status":
      return (await searchQueue.status(jobIdArg(args))) as T;
    case "start_path_preview": {
      const payload = args?.request as StartPathPreviewRequestDto | undefined;
      const requests = payload?.requests ?? [];
      const total = Math.max(requests.reduce((sum, req) => sum + req.levelsAhead + 1, 0) + 1, 1);
      const first = requests[0];
      return pathQueue.start(JSON.stringify(payload ?? { requests: [] }), {
        checked: 0,
        total,
        title: first?.title ?? "Selected",
        level: first?.base.characterLevel ?? 0,
      }) as T;
    }
    case "cancel_path_preview":
      return pathQueue.cancel(jobIdArg(args)) as T;
    case "get_path_preview_status":
      return (await pathQueue.status(jobIdArg(args))) as T;
    case "start_affinity_watch": {
      const payload = args?.request as AffinityWatchRequestDto | undefined;
      const total = Math.max((payload?.levelsAhead ?? 0) + 1, 1);
      return affinityQueue.start(JSON.stringify(payload ?? {}), {
        checked: 0,
        total,
        affinity: payload?.solved?.affinity ?? "Standard",
        level: payload?.base?.characterLevel ?? 0,
      }) as T;
    }
    case "cancel_affinity_watch":
      return affinityQueue.cancel(jobIdArg(args)) as T;
    case "get_affinity_watch_status":
      return (await affinityQueue.status(jobIdArg(args))) as T;
    default:
      throw new Error(`Unknown WASM command ${command}`);
  }
}

export interface ErWasmBench {
  ready(): Promise<void>;
  invoke(command: string, args?: Record<string, unknown>): Promise<unknown>;
  runSearchDirect(request: OptimizeRequestDto): Promise<{ elapsedMs: number; finished: SearchFinishedDto }>;
  loadProfileTiming(profileId: string): Promise<{ elapsedMs: number; weaponCount: number; aowCount: number }>;
  getInitMetrics(): { wasmCompileMs: number; firstProfilesMs: number | null; firstCatalogMs: Record<string, number> };
}

declare global {
  var __ER_WASM_BENCH__: ErWasmBench | undefined;
}

if (import.meta.env.VITE_WASM_BENCH === "1") {
  const bench: ErWasmBench = {
    async ready() {
      await compileWasmModule();
      await ensureWorkerReady(metadataSlot);
      if (firstCatalogMs.vanilla === undefined) {
        await wasmInvoke<CatalogDto>("get_catalog", { profileId: "vanilla" });
      }
    },
    invoke: (command, args) => wasmInvoke(command, args),
    async runSearchDirect(request) {
      const start = performance.now();
      const { jobId } = searchQueue.start(JSON.stringify(request), {
        checked: 0,
        total: 0,
        eligible: 0,
        bestScore: 0,
        elapsedMs: 0,
      });
      const finished = await searchQueue.waitForFinished(jobId);
      const elapsedMs = performance.now() - start;
      return { elapsedMs, finished };
    },
    async loadProfileTiming(profileId) {
      const start = performance.now();
      const catalog = await wasmInvoke<CatalogDto>("get_catalog", { profileId });
      const elapsedMs = performance.now() - start;
      return {
        elapsedMs,
        weaponCount: catalog.weaponNames.length,
        aowCount: catalog.aowNames.length,
      };
    },
    getInitMetrics() {
      return {
        wasmCompileMs,
        firstProfilesMs,
        firstCatalogMs: { ...firstCatalogMs },
      };
    },
  };

  globalThis.__ER_WASM_BENCH__ = bench;
}
