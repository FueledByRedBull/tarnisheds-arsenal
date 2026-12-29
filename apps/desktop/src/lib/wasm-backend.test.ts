import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { WorkerRequest, WorkerResponse } from "./wasm-worker";

vi.mock("../wasm-pkg/er_optimizer_wasm_bg.wasm?url", () => ({
  default: "/mock-er.wasm",
}));

class FakeWorker {
  static instances: FakeWorker[] = [];
  static onMessageHook: ((worker: FakeWorker, message: WorkerRequest) => void) | null = null;

  onmessage: ((event: MessageEvent<WorkerResponse>) => void) | null = null;
  onerror: ((event: ErrorEvent) => void) | null = null;
  onmessageerror: ((event: MessageEvent) => void) | null = null;
  terminated = false;
  messages: WorkerRequest[] = [];
  readonly id: number;

  constructor(_url: URL | string, _options?: WorkerOptions) {
    FakeWorker.instances.push(this);
    this.id = FakeWorker.instances.length;
  }

  postMessage(message: WorkerRequest): void {
    this.messages.push(message);
    if (message.type === "init") {
      queueMicrotask(() => {
        if (this.terminated) return;
        this.emit({ type: "init_ok", id: message.id, engineInitMs: 1 });
      });
      return;
    }
    FakeWorker.onMessageHook?.(this, message);
  }

  terminate(): void {
    this.terminated = true;
  }

  emit(response: WorkerResponse): void {
    this.onmessage?.({ data: response } as MessageEvent<WorkerResponse>);
  }
}

async function flushMicrotasks(turns = 8): Promise<void> {
  for (let i = 0; i < turns; i += 1) {
    await Promise.resolve();
  }
}

function makePathRequest(levelsAheadList: number[]) {
  return {
    requests: levelsAheadList.map((levelsAhead, index) => ({
      title: `Path ${index + 1}`,
      base: { characterLevel: 100 },
      levelsAhead,
    })),
  };
}

function makeAffinityRequest(levelsAhead: number) {
  return {
    base: { characterLevel: 100 },
    solved: { affinity: "Heavy" },
    levelsAhead,
  };
}

describe("wasm-backend worker isolation and cancellation", () => {
  let wasmInvoke: typeof import("./wasm-backend").wasmInvoke;

  beforeEach(async () => {
    vi.resetModules();
    FakeWorker.instances = [];
    FakeWorker.onMessageHook = null;

    const fakeModule = {} as WebAssembly.Module;
    vi.stubGlobal("Worker", FakeWorker);
    vi.stubGlobal("fetch", vi.fn(async () => ({
      ok: true,
      status: 200,
      statusText: "OK",
      arrayBuffer: async () => new ArrayBuffer(0),
    })));
    vi.stubGlobal("WebAssembly", {
      compileStreaming: vi.fn(async () => fakeModule),
      compile: vi.fn(async () => fakeModule),
    });

    ({ wasmInvoke } = await import("./wasm-backend"));
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("isolates metadata RPCs on metadataSlot while both analysisPool slots are busy", async () => {
    const inFlightAnalysis: Array<{ worker: FakeWorker; id: number; method: string }> = [];

    FakeWorker.onMessageHook = (worker, message) => {
      if (message.type !== "rpc") return;
      if (message.method === "solve_build" || message.method === "ar_bleed_frontier") {
        inFlightAnalysis.push({ worker, id: message.id, method: message.method });
        return;
      }
      queueMicrotask(() => {
        worker.emit({
          type: "rpc_ok",
          id: message.id,
          result: { method: message.method, profileId: message.profileId ?? null },
        });
      });
    };

    const solvePromise = wasmInvoke("solve_build", { request: { id: "a1" } });
    const frontierPromise = wasmInvoke("ar_bleed_frontier", { request: { id: "a2" } });
    await flushMicrotasks();

    expect(inFlightAnalysis).toHaveLength(2);
    expect(inFlightAnalysis[0].worker).not.toBe(inFlightAnalysis[1].worker);

    // All metadata RPCs resolve immediately while both analysis slots remain blocked.
    const [catalog, weaponProfile, manifest] = await Promise.all([
      wasmInvoke("get_catalog", { profileId: "vanilla" }),
      wasmInvoke("get_weapon_profile", { request: { profileId: "vanilla", weaponName: "Uchigatana" } }),
      wasmInvoke("get_data_manifest", { profileId: "convergence" }),
    ]);

    expect(catalog).toEqual({ method: "get_catalog", profileId: "vanilla" });
    expect(weaponProfile).toEqual({ method: "get_weapon_profile", profileId: null });
    expect(manifest).toEqual({ method: "get_data_manifest", profileId: "convergence" });

    // Metadata ran on a third worker distinct from both analysis slots.
    expect(FakeWorker.instances).toHaveLength(3);
    const analysisWorkers = new Set(inFlightAnalysis.map((entry) => entry.worker));
    const metadataWorker = FakeWorker.instances.find((worker) => !analysisWorkers.has(worker));
    expect(metadataWorker).toBeDefined();
    expect(metadataWorker?.terminated).toBe(false);

    // Resolve the blocked analysis jobs cleanly.
    for (const entry of inFlightAnalysis) {
      entry.worker.emit({ type: "rpc_ok", id: entry.id, result: { ok: entry.method } });
    }
    await expect(solvePromise).resolves.toEqual({ ok: "solve_build" });
    await expect(frontierPromise).resolves.toEqual({ ok: "ar_bleed_frontier" });
  });

  it("aborts an in-flight analysis call, terminates only that worker lazily, and unblocks queued work", async () => {
    const rpcEvents: Array<{ worker: FakeWorker; id: number; method: string; payload?: string }> = [];

    FakeWorker.onMessageHook = (worker, message) => {
      if (message.type !== "rpc") return;
      rpcEvents.push({ worker, id: message.id, method: message.method, payload: message.payloadJson });
      if (message.method === "get_data_manifest") {
        queueMicrotask(() => {
          worker.emit({ type: "rpc_ok", id: message.id, result: { datasetId: "vanilla-1.17.2-r2" } });
        });
      }
    };

    // Warm metadataSlot first so we can verify aborting analysis never touches it.
    await expect(wasmInvoke("get_data_manifest", { profileId: "vanilla" }))
      .resolves.toEqual({ datasetId: "vanilla-1.17.2-r2" });
    const metadataWorker = FakeWorker.instances[0];

    const abortFirst = new AbortController();
    const first = wasmInvoke("ar_bleed_frontier", { request: { n: 1 } }, abortFirst.signal);
    const second = wasmInvoke("solve_build", { request: { n: 2 } });
    await flushMicrotasks();

    const firstEvent = rpcEvents.find((event) => event.method === "ar_bleed_frontier")!;
    const secondEvent = rpcEvents.find((event) => event.method === "solve_build")!;
    expect(firstEvent).toBeDefined();
    expect(secondEvent).toBeDefined();
    expect(FakeWorker.instances).toHaveLength(3);

    // Abort while no queued task exists: must NOT eagerly spawn a replacement worker.
    abortFirst.abort();
    await expect(first).rejects.toMatchObject({ name: "AbortError" });
    await flushMicrotasks();

    expect(firstEvent.worker.terminated).toBe(true);
    expect(secondEvent.worker.terminated).toBe(false);
    expect(metadataWorker.terminated).toBe(false);
    expect(FakeWorker.instances).toHaveLength(3);

    // Now start a replacement AND queue a 3rd analysis call; aborting the running one unblocks the queued one.
    const abortReplacement = new AbortController();
    const replacement = wasmInvoke("ar_bleed_frontier", { request: { n: 3 } }, abortReplacement.signal);
    await flushMicrotasks();
    expect(FakeWorker.instances).toHaveLength(4);
    const replacementEvent = rpcEvents.find((event) => event.payload === JSON.stringify({ n: 3 }))!;
    expect(replacementEvent).toBeDefined();

    const queued = wasmInvoke("build_upgrade_series", { request: { n: 4 } });
    await flushMicrotasks();
    expect(rpcEvents.find((event) => event.payload === JSON.stringify({ n: 4 }))).toBeUndefined();

    abortReplacement.abort();
    await expect(replacement).rejects.toMatchObject({ name: "AbortError" });
    await flushMicrotasks();

    expect(replacementEvent.worker.terminated).toBe(true);
    expect(secondEvent.worker.terminated).toBe(false);
    expect(metadataWorker.terminated).toBe(false);

    const queuedEvent = rpcEvents.find((event) => event.payload === JSON.stringify({ n: 4 }))!;
    expect(queuedEvent).toBeDefined();
    queuedEvent.worker.emit({ type: "rpc_ok", id: queuedEvent.id, result: { ok: 4 } });
    secondEvent.worker.emit({ type: "rpc_ok", id: secondEvent.id, result: { ok: 2 } });

    await expect(queued).resolves.toEqual({ ok: 4 });
    await expect(second).resolves.toEqual({ ok: 2 });
  });

  it("rejects a queued 3rd analysis call on abort without terminating running slots", async () => {
    const rpcEvents: Array<{ worker: FakeWorker; id: number; payload?: string }> = [];

    FakeWorker.onMessageHook = (worker, message) => {
      if (message.type !== "rpc") return;
      rpcEvents.push({ worker, id: message.id, payload: message.payloadJson });
    };

    const p1 = wasmInvoke("solve_build", { request: { n: 1 } });
    const p2 = wasmInvoke("solve_build", { request: { n: 2 } });
    await flushMicrotasks();
    expect(FakeWorker.instances).toHaveLength(2);

    const queuedController = new AbortController();
    const p3 = wasmInvoke("ar_bleed_frontier", { request: { n: 3 } }, queuedController.signal);
    const p4 = wasmInvoke("build_upgrade_series", { request: { n: 4 } });

    queuedController.abort();
    await expect(p3).rejects.toMatchObject({ name: "AbortError" });
    await flushMicrotasks();

    // Neither running worker was terminated and no extra worker was spawned.
    expect(FakeWorker.instances).toHaveLength(2);
    expect(FakeWorker.instances.every((worker) => !worker.terminated)).toBe(true);

    const e1 = rpcEvents.find((event) => event.payload === JSON.stringify({ n: 1 }))!;
    e1.worker.emit({ type: "rpc_ok", id: e1.id, result: { ok: 1 } });
    await expect(p1).resolves.toEqual({ ok: 1 });
    await flushMicrotasks();

    // p4 should be dispatched next in FIFO order.
    const e4 = rpcEvents.find((event) => event.payload === JSON.stringify({ n: 4 }))!;
    expect(e4).toBeDefined();
    expect(rpcEvents.find((event) => event.payload === JSON.stringify({ n: 3 }))).toBeUndefined();

    const e2 = rpcEvents.find((event) => event.payload === JSON.stringify({ n: 2 }))!;
    e2.worker.emit({ type: "rpc_ok", id: e2.id, result: { ok: 2 } });
    e4.worker.emit({ type: "rpc_ok", id: e4.id, result: { ok: 4 } });

    await expect(p2).resolves.toEqual({ ok: 2 });
    await expect(p4).resolves.toEqual({ ok: 4 });
  });

  it("lazily respawns job queue workers after cancel for search, path preview, and affinity watch", async () => {
    const jobEvents: Array<{ worker: FakeWorker; jobId: string; kind: string }> = [];

    FakeWorker.onMessageHook = (worker, message) => {
      if (message.type !== "job") return;
      jobEvents.push({ worker, jobId: message.jobId, kind: message.kind });
    };

    const queues = [
      {
        start: () => wasmInvoke<{ jobId: string }>("start_search", { request: {} }),
        cancel: (jobId: string) => wasmInvoke<boolean>("cancel_search", { jobId }),
        status: (jobId: string) => wasmInvoke<{ finished: { jobId: string; cancelled: boolean; error: string | null } | null }>("get_search_status", { jobId }),
        kind: "search",
        finish: (jobId: string) => ({ jobId, cancelled: false, rows: [], error: null, setups: 0 }),
      },
      {
        start: () => wasmInvoke<{ jobId: string }>("start_path_preview", { request: makePathRequest([2]) }),
        cancel: (jobId: string) => wasmInvoke<boolean>("cancel_path_preview", { jobId }),
        status: (jobId: string) => wasmInvoke<{ finished: { jobId: string; cancelled: boolean; error: string | null } | null }>("get_path_preview_status", { jobId }),
        kind: "path_preview",
        finish: (jobId: string) => ({ jobId, cancelled: false, paths: [], error: null }),
      },
      {
        start: () => wasmInvoke<{ jobId: string }>("start_affinity_watch", { request: makeAffinityRequest(3) }),
        cancel: (jobId: string) => wasmInvoke<boolean>("cancel_affinity_watch", { jobId }),
        status: (jobId: string) => wasmInvoke<{ finished: { jobId: string; cancelled: boolean; error: string | null } | null }>("get_affinity_watch_status", { jobId }),
        kind: "affinity_watch",
        finish: (jobId: string) => ({ jobId, cancelled: false, payload: null, error: null }),
      },
    ];

    for (const queue of queues) {
      const beforeStart = FakeWorker.instances.length;
      const first = await queue.start();
      await flushMicrotasks();

      expect(FakeWorker.instances).toHaveLength(beforeStart + 1);
      const firstWorker = FakeWorker.instances[FakeWorker.instances.length - 1];

      const cancelled = await queue.cancel(first.jobId);
      expect(cancelled).toBe(true);
      await flushMicrotasks();

      expect(firstWorker.terminated).toBe(true);
      // No eager respawn on cancel.
      expect(FakeWorker.instances).toHaveLength(beforeStart + 1);

      const firstStatus = await queue.status(first.jobId);
      expect(firstStatus.finished).toMatchObject({ jobId: first.jobId, cancelled: true, error: null });

      // Subsequent start lazily spawns a fresh worker and completes cleanly.
      const second = await queue.start();
      await flushMicrotasks();
      expect(FakeWorker.instances).toHaveLength(beforeStart + 2);
      const secondWorker = FakeWorker.instances[FakeWorker.instances.length - 1];
      expect(secondWorker).not.toBe(firstWorker);
      expect(secondWorker.terminated).toBe(false);

      const event = jobEvents.find((item) => item.jobId === second.jobId && item.kind === queue.kind)!;
      expect(event).toBeDefined();
      secondWorker.emit({
        type: "finished",
        jobId: second.jobId,
        kind: queue.kind as "search" | "path_preview" | "affinity_watch",
        finished: queue.finish(second.jobId),
      });

      const secondStatus = await queue.status(second.jobId);
      expect(secondStatus.finished).toMatchObject({ jobId: second.jobId, cancelled: false, error: null });
    }
  });

  it("sets initial path_preview progress total to sum(levelsAhead + 1) + 1", async () => {
    const { jobId } = await wasmInvoke<{ jobId: string }>("start_path_preview", {
      request: makePathRequest([2, 4, 0]),
    });

    const status = await wasmInvoke<{
      progress: { jobId: string; checked: number; total: number; title: string; level: number } | null;
      finished: unknown;
    }>("get_path_preview_status", { jobId });

    // (2 + 1) + (4 + 1) + (0 + 1) + 1 = 10
    expect(status.progress).toEqual({
      jobId,
      checked: 0,
      total: 10,
      title: "Path 1",
      level: 100,
    });
    expect(status.finished).toBeNull();
    await wasmInvoke("cancel_path_preview", { jobId });
  });
});
