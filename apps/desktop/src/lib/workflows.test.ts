import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { clearAnalysisCaches } from "./analysis-cache";
import { api } from "./api";
import { defaultRequest, useDesktopStore } from "./state";
import { cancelRankingsSearch, runSearchFromStore, runSearchRequestForRows } from "./workflows";
import { solvedBuild } from "./test-fixtures";
import type { CatalogDto, SearchJobStatusDto, SolvedBuildDto } from "./types";

vi.mock("./api", () => ({ api: { startSearch: vi.fn(), searchStatus: vi.fn(), cancelSearch: vi.fn() } }));

beforeEach(() => {
  vi.useFakeTimers();
  vi.resetAllMocks();
  clearAnalysisCaches();
  useDesktopStore.setState({
    request: defaultRequest, catalog: null, rows: [], rowsSignature: null, resultsStale: false, notices: [], progress: null,
    isExporting: false, isSearching: false, activeJobId: null, activeSearchSignature: null, error: null,
  });
});
afterEach(() => vi.useRealTimers());

it.each(["comparison", "rankings"])("waits for cancelled native work before starting replacement %s", async (owner) => {
  let finished = false;
  vi.mocked(api.startSearch).mockResolvedValueOnce({ jobId: "old" }).mockResolvedValue({ jobId: "new" });
  vi.mocked(api.cancelSearch).mockResolvedValue(true);
  vi.mocked(api.searchStatus).mockImplementation(async (jobId) => ({
    progress: null,
    finished: jobId === "new" || finished ? { jobId, rows: [], cancelled: jobId === "old", error: null, setups: 0 } : null,
  }));
  const controller = new AbortController();
  const old = runSearchRequestForRows(defaultRequest, controller.signal).catch(error => error);
  await vi.advanceTimersByTimeAsync(0);
  controller.abort();
  const replacement = owner === "rankings"
    ? runSearchFromStore(defaultRequest)
    : runSearchRequestForRows(defaultRequest);
  await vi.advanceTimersByTimeAsync(0);
  expect(api.cancelSearch).toHaveBeenCalledWith("old");
  expect(api.startSearch).toHaveBeenCalledTimes(1);
  finished = true;
  await vi.advanceTimersByTimeAsync(200);
  expect(await old).toBeInstanceOf(Error);
  await replacement;
  expect(api.startSearch).toHaveBeenCalledTimes(2);
  expect(useDesktopStore.getState().error).toBeNull();
});

it("keeps a replacement queued when cancellation IPC fails until the worker finishes", async () => {
  let oldFinished = false;
  vi.mocked(api.startSearch).mockResolvedValueOnce({ jobId: "old" }).mockResolvedValue({ jobId: "new" });
  vi.mocked(api.cancelSearch).mockRejectedValueOnce(new Error("cancel IPC failed"));
  vi.mocked(api.searchStatus).mockImplementation(async (jobId) => ({
    progress: null,
    finished: jobId === "new" || (jobId === "old" && oldFinished)
      ? { jobId, rows: [], cancelled: false, error: null, setups: 0 }
      : null,
  }));
  const controller = new AbortController();
  const old = runSearchRequestForRows(defaultRequest, controller.signal).catch(error => error);
  await vi.advanceTimersByTimeAsync(0);
  controller.abort();
  const replacement = runSearchRequestForRows(defaultRequest);
  await vi.advanceTimersByTimeAsync(0);

  expect(api.cancelSearch).toHaveBeenCalledWith("old");
  expect(api.startSearch).toHaveBeenCalledTimes(1);
  expect(await old).toMatchObject({ message: "cancel IPC failed" });

  oldFinished = true;
  await vi.advanceTimersByTimeAsync(200);
  await expect(replacement).resolves.toEqual([]);
  expect(api.startSearch).toHaveBeenCalledTimes(2);
});

it("keeps a replacement queued across a status failure and recovers the running worker", async () => {
  let oldFinished = false;
  let failedInitialStatus = false;
  vi.mocked(api.startSearch).mockResolvedValueOnce({ jobId: "old" }).mockResolvedValue({ jobId: "new" });
  vi.mocked(api.cancelSearch).mockResolvedValue(true);
  vi.mocked(api.searchStatus).mockImplementation(async (jobId) => {
    if (jobId === "old" && !failedInitialStatus) {
      failedInitialStatus = true;
      throw new Error("status IPC failed");
    }
    return {
      progress: null,
      finished: jobId === "new" || (jobId === "old" && oldFinished)
        ? { jobId, rows: [], cancelled: jobId === "old", error: null, setups: 0 }
        : null,
    };
  });
  const old = runSearchRequestForRows(defaultRequest).catch(error => error);
  await vi.advanceTimersByTimeAsync(0);
  const replacement = runSearchRequestForRows(defaultRequest);
  await vi.advanceTimersByTimeAsync(0);

  expect(await old).toMatchObject({ message: "status IPC failed" });
  expect(api.cancelSearch).toHaveBeenCalledWith("old");
  expect(api.startSearch).toHaveBeenCalledTimes(1);

  oldFinished = true;
  await vi.advanceTimersByTimeAsync(200);
  await expect(replacement).resolves.toEqual([]);
  expect(api.startSearch).toHaveBeenCalledTimes(2);
});

it("bounds unknown-worker reconciliation and retries after a known missing job", async () => {
  let statusMode: "failed" | "missing" = "failed";
  vi.mocked(api.startSearch).mockResolvedValueOnce({ jobId: "old" }).mockResolvedValue({ jobId: "latest" });
  vi.mocked(api.cancelSearch).mockResolvedValue(true);
  vi.mocked(api.searchStatus).mockImplementation(async (jobId) => {
    if (jobId === "latest") {
      return { progress: null, finished: { jobId, rows: [], cancelled: false, error: null, setups: 0 } };
    }
    if (statusMode === "failed") throw new Error("status IPC failed");
    return null;
  });

  const old = runSearchRequestForRows(defaultRequest).catch(error => error);
  await vi.advanceTimersByTimeAsync(0);
  const blocked = runSearchRequestForRows(defaultRequest).catch(error => error);
  await vi.advanceTimersByTimeAsync(7_000);

  expect(await old).toMatchObject({ message: "status IPC failed" });
  expect((await blocked).message).toContain("Worker state is unknown");
  expect(api.startSearch).toHaveBeenCalledTimes(1);

  statusMode = "missing";
  await expect(runSearchRequestForRows(defaultRequest)).resolves.toEqual([]);
  expect(api.startSearch).toHaveBeenCalledTimes(2);
});

it("bounds reconciliation when cancellation fails and the worker stays running", async () => {
  let statusMode: "running" | "missing" = "running";
  vi.mocked(api.startSearch).mockResolvedValueOnce({ jobId: "old" }).mockResolvedValue({ jobId: "latest" });
  vi.mocked(api.cancelSearch).mockRejectedValue(new Error("cancel IPC failed"));
  vi.mocked(api.searchStatus).mockImplementation(async (jobId) => {
    if (jobId === "latest") {
      return { progress: null, finished: { jobId, rows: [], cancelled: false, error: null, setups: 0 } };
    }
    return statusMode === "running" ? { progress: null, finished: null } : null;
  });

  const controller = new AbortController();
  const old = runSearchRequestForRows(defaultRequest, controller.signal).catch(error => error);
  await vi.advanceTimersByTimeAsync(0);
  controller.abort();
  await vi.advanceTimersByTimeAsync(0);
  const blocked = runSearchRequestForRows(defaultRequest).catch(error => error);
  await vi.advanceTimersByTimeAsync(7_000);

  expect(await old).toMatchObject({ message: "cancel IPC failed" });
  expect((await blocked).message).toContain("Worker state is unknown");
  expect(api.startSearch).toHaveBeenCalledTimes(1);

  statusMode = "missing";
  await expect(runSearchRequestForRows(defaultRequest)).resolves.toEqual([]);
  expect(api.startSearch).toHaveBeenCalledTimes(2);
});

it("consumes a terminal status that races with cancellation IPC failure", async () => {
  let resolveOldStatus!: (status: {
    progress: null;
    finished: { jobId: string; rows: []; cancelled: boolean; error: null; setups: number };
  }) => void;
  let firstOldStatus = true;
  vi.mocked(api.startSearch).mockResolvedValueOnce({ jobId: "old" }).mockResolvedValue({ jobId: "new" });
  vi.mocked(api.cancelSearch).mockRejectedValueOnce(new Error("cancel IPC failed"));
  vi.mocked(api.searchStatus).mockImplementation(async (jobId) => {
    if (jobId === "old" && firstOldStatus) {
      firstOldStatus = false;
      return await new Promise(resolve => { resolveOldStatus = resolve; });
    }
    return {
      progress: null,
      finished: { jobId, rows: [], cancelled: jobId === "old", error: null, setups: 0 },
    };
  });

  const controller = new AbortController();
  const old = runSearchRequestForRows(defaultRequest, controller.signal).catch(error => error);
  await vi.advanceTimersByTimeAsync(0);
  controller.abort();
  const replacement = runSearchRequestForRows(defaultRequest);
  await vi.advanceTimersByTimeAsync(0);
  expect(api.cancelSearch).toHaveBeenCalledWith("old");

  resolveOldStatus({ progress: null, finished: { jobId: "old", rows: [], cancelled: false, error: null, setups: 0 } });
  await vi.advanceTimersByTimeAsync(0);
  expect(await old).toMatchObject({ message: "cancel IPC failed" });
  await expect(replacement).resolves.toEqual([]);
  expect(api.startSearch).toHaveBeenCalledTimes(2);
});

it("drops obsolete queued work and cancels a job whose start reply arrives late", async () => {
  let reply!: (value: { jobId: string }) => void;
  vi.mocked(api.startSearch).mockImplementationOnce(() => new Promise(resolve => { reply = resolve; }))
    .mockResolvedValue({ jobId: "latest" });
  vi.mocked(api.cancelSearch).mockResolvedValue(true);
  vi.mocked(api.searchStatus).mockImplementation(async (jobId) => ({
    progress: null, finished: { jobId, rows: [], cancelled: false, error: null, setups: 0 },
  }));
  const first = new AbortController();
  const obsolete = new AbortController();
  const early = runSearchRequestForRows(defaultRequest, first.signal).catch(error => error);
  await vi.advanceTimersByTimeAsync(0);
  first.abort();
  const skipped = runSearchRequestForRows(defaultRequest, obsolete.signal).catch(error => error);
  obsolete.abort();
  const latest = runSearchRequestForRows(defaultRequest);
  reply({ jobId: "late" });
  await vi.advanceTimersByTimeAsync(0);
  expect(await early).toBeInstanceOf(DOMException);
  expect(await skipped).toBeInstanceOf(DOMException);
  expect(await latest).toEqual([]);
  expect(api.cancelSearch).toHaveBeenCalledWith("late");
  expect(api.startSearch).toHaveBeenCalledTimes(2);
});

it("invalidates queued Rankings before it reaches the native backend", async () => {
  vi.mocked(api.startSearch).mockResolvedValue({ jobId: "comparison" });
  vi.mocked(api.searchStatus).mockResolvedValue({ progress: null, finished: null });
  const first = runSearchRequestForRows(defaultRequest);
  await vi.advanceTimersByTimeAsync(0);
  const rankings = runSearchFromStore(defaultRequest);
  useDesktopStore.getState().patchRequest({ twoHanding: !defaultRequest.twoHanding });
  vi.mocked(api.searchStatus).mockResolvedValue({
    progress: null, finished: { jobId: "comparison", rows: [], cancelled: false, error: null, setups: 0 },
  });
  await vi.advanceTimersByTimeAsync(200);
  await first;
  expect(await rankings).toBe(false);
  expect(api.startSearch).toHaveBeenCalledTimes(1);
  expect(useDesktopStore.getState().error).toBeNull();
});

it("allows another search after a rejected start", async () => {
  vi.mocked(api.startSearch).mockRejectedValueOnce(new Error("Invalid request"))
    .mockResolvedValue({ jobId: "valid" });
  vi.mocked(api.searchStatus).mockResolvedValue({
    progress: null, finished: { jobId: "valid", rows: [], cancelled: false, error: null, setups: 0 },
  });
  await expect(runSearchRequestForRows(defaultRequest)).rejects.toThrow("Invalid request");
  await expect(runSearchRequestForRows(defaultRequest)).resolves.toEqual([]);
});

for (const invalidation of ["profile switch", "request edit"] as const) {
  it.each(["success", "cancelled", "error", "progress"] as const)(
    `ignores late %s after ${invalidation} without clearing replacement state`, async (outcome) => {
      const oldRows: SolvedBuildDto[] = [];
      const newRows: SolvedBuildDto[] = [];
      let completeOld!: (status: SearchJobStatusDto) => void;
      let completeNew!: (status: SearchJobStatusDto) => void;
      const oldStatus = new Promise<SearchJobStatusDto>(resolve => { completeOld = resolve; });
      const newStatus = new Promise<SearchJobStatusDto>(resolve => { completeNew = resolve; });
      vi.mocked(api.startSearch).mockResolvedValueOnce({ jobId: "old" }).mockResolvedValue({ jobId: "new" });
      vi.mocked(api.cancelSearch).mockResolvedValue(true);
      vi.mocked(api.searchStatus).mockImplementationOnce(() => oldStatus).mockImplementation(async (jobId) =>
        jobId === "new" ? newStatus : {
          progress: null, finished: { jobId, rows: oldRows, cancelled: false, error: null, setups: 0 },
        });

      const old = runSearchFromStore(defaultRequest);
      await vi.advanceTimersByTimeAsync(0);
      if (invalidation === "profile switch") useDesktopStore.getState().beginProfileSwitch("convergence");
      else useDesktopStore.getState().patchRequest({ twoHanding: !defaultRequest.twoHanding });
      const retainedRows = useDesktopStore.getState().rows;
      const replacement = runSearchFromStore(useDesktopStore.getState().request);
      await vi.advanceTimersByTimeAsync(0);
      expect(api.startSearch).toHaveBeenCalledTimes(1);
      expect(api.cancelSearch).toHaveBeenCalledExactlyOnceWith("old");

      completeOld(outcome === "progress" ? {
        progress: { jobId: "old", checked: 10, total: 10, eligible: 1, bestScore: 999, elapsedMs: 100 },
        finished: null,
      } : {
        progress: null,
        finished: { jobId: "old", rows: oldRows, cancelled: outcome === "cancelled", error: outcome === "error" ? "obsolete failure" : null, setups: 0 },
      });
      await vi.advanceTimersByTimeAsync(200);
      expect(await old).toBe(false);
      expect(api.startSearch).toHaveBeenCalledTimes(2);
      expect(useDesktopStore.getState()).toMatchObject({
        isSearching: true, activeJobId: "new", progress: null, error: null, notices: [],
      });
      expect(useDesktopStore.getState().rows).toBe(retainedRows);

      completeNew({ progress: null, finished: { jobId: "new", rows: newRows, cancelled: false, error: null, setups: 0 } });
      expect(await replacement).toBe(true);
      expect(useDesktopStore.getState().rows).toBe(newRows);
      expect(useDesktopStore.getState()).toMatchObject({ isSearching: false, activeJobId: null, error: null });
    },
  );
}

it("does not publish a reply from a job that is no longer the active search", async () => {
  const lateRows = [solvedBuild()];
  let finish!: (status: SearchJobStatusDto) => void;
  vi.mocked(api.startSearch).mockResolvedValue({ jobId: "search" });
  vi.mocked(api.searchStatus).mockImplementation(() => new Promise(resolve => { finish = resolve; }));
  const search = runSearchFromStore(defaultRequest);
  await vi.advanceTimersByTimeAsync(0);
  expect(useDesktopStore.getState().activeJobId).toBe("search");

  useDesktopStore.getState().setActiveJobId(null);
  finish({ progress: null, finished: { jobId: "search", rows: lateRows, cancelled: false, error: null, setups: 1 } });
  expect(await search).toBe(false);
  expect(useDesktopStore.getState().rows).toEqual([]);
});

describe("cancelling the Rankings search", () => {
  it("cancels through the queue and keeps rows from a job that finished anyway", async () => {
    let release = false;
    vi.mocked(api.startSearch).mockResolvedValue({ jobId: "search" });
    vi.mocked(api.cancelSearch).mockImplementation(async () => { release = true; return false; });
    vi.mocked(api.searchStatus).mockImplementation(async (jobId) => ({
      progress: null,
      finished: release ? { jobId, rows: [solvedBuild()], cancelled: false, error: null, setups: 1 } : null,
    }));
    const search = runSearchFromStore(defaultRequest);
    await vi.advanceTimersByTimeAsync(0);

    cancelRankingsSearch();
    await vi.advanceTimersByTimeAsync(200);
    expect(await search).toBe(false);
    expect(api.cancelSearch).toHaveBeenCalledExactlyOnceWith("search");
    expect(useDesktopStore.getState()).toMatchObject({ rows: [], isSearching: false, activeJobId: null, error: null });
    expect(useDesktopStore.getState().notices.map((notice) => notice.message)).toEqual(["Search stopped. Previous results were retained."]);
  });

  it("reports a failed cancellation and reconciles the worker before the next search", async () => {
    let oldFinished = false;
    vi.mocked(api.startSearch).mockResolvedValueOnce({ jobId: "old" }).mockResolvedValue({ jobId: "new" });
    vi.mocked(api.cancelSearch).mockRejectedValueOnce(new Error("cancel IPC failed"));
    vi.mocked(api.searchStatus).mockImplementation(async (jobId) => ({
      progress: null,
      finished: jobId === "new" || oldFinished ? { jobId, rows: [], cancelled: false, error: null, setups: 0 } : null,
    }));
    const search = runSearchFromStore(defaultRequest);
    await vi.advanceTimersByTimeAsync(0);

    cancelRankingsSearch();
    expect(await search).toBe(false);
    expect(useDesktopStore.getState()).toMatchObject({ isSearching: false, activeJobId: null, error: "cancel IPC failed" });

    const next = runSearchFromStore(defaultRequest);
    await vi.advanceTimersByTimeAsync(200);
    expect(api.startSearch).toHaveBeenCalledTimes(1);
    oldFinished = true;
    await vi.advanceTimersByTimeAsync(200);
    expect(await next).toBe(true);
    expect(api.startSearch).toHaveBeenCalledTimes(2);
  });

  it("ends a search still waiting in the queue without native cancellation", async () => {
    vi.mocked(api.startSearch).mockResolvedValue({ jobId: "comparison" });
    vi.mocked(api.searchStatus).mockResolvedValue({ progress: null, finished: null });
    const comparison = runSearchRequestForRows(defaultRequest);
    await vi.advanceTimersByTimeAsync(0);
    const queued = runSearchFromStore(defaultRequest);

    cancelRankingsSearch();
    expect(await queued).toBe(false);
    expect(api.cancelSearch).not.toHaveBeenCalled();
    expect(useDesktopStore.getState()).toMatchObject({ isSearching: false, activeJobId: null });

    vi.mocked(api.searchStatus).mockResolvedValue({
      progress: null, finished: { jobId: "comparison", rows: [], cancelled: false, error: null, setups: 0 },
    });
    await vi.advanceTimersByTimeAsync(200);
    await expect(comparison).resolves.toEqual([]);
    expect(api.startSearch).toHaveBeenCalledTimes(1);
  });
});

async function finishSearch(outcome: { rows?: SolvedBuildDto[]; cancelled?: boolean; error?: string }) {
  vi.mocked(api.startSearch).mockResolvedValueOnce({ jobId: "search" });
  vi.mocked(api.searchStatus).mockResolvedValueOnce({
    progress: null,
    finished: { jobId: "search", rows: outcome.rows ?? [], cancelled: outcome.cancelled ?? false, error: outcome.error ?? null, setups: 1 },
  });
  const search = runSearchFromStore();
  await vi.advanceTimersByTimeAsync(200);
  return search;
}

describe("results after a search that returns no rows", () => {
  const rows = [solvedBuild()];

  it.each([
    ["stopped", { cancelled: true }],
    ["failed", { error: "Search failed" }],
  ])("keeps results current when a %s search ran on unchanged inputs", async (_name, outcome) => {
    expect(await finishSearch({ rows })).toBe(true);
    expect(await finishSearch(outcome)).toBe(false);
    expect(useDesktopStore.getState()).toMatchObject({ rows, resultsStale: false });
  });

  it.each([
    ["stopped", { cancelled: true }],
    ["failed", { error: "Search failed" }],
  ])("keeps results stale when a %s search ran on changed inputs", async (_name, outcome) => {
    await finishSearch({ rows });
    useDesktopStore.getState().patchRequest({ twoHanding: !defaultRequest.twoHanding });
    expect(await finishSearch(outcome)).toBe(false);
    expect(useDesktopStore.getState()).toMatchObject({ rows, resultsStale: true });
  });
});

describe("searching during a CSV export", () => {
  beforeEach(() => {
    vi.mocked(api.startSearch).mockResolvedValue({ jobId: "search" });
    vi.mocked(api.searchStatus).mockResolvedValue({
      progress: null, finished: { jobId: "search", rows: [], cancelled: false, error: null, setups: 1 },
    });
    useDesktopStore.setState({ isExporting: true, catalogStatus: "ready" });
  });

  it("waits for the export, then runs once", async () => {
    expect(await runSearchFromStore()).toBe(false);
    await vi.advanceTimersByTimeAsync(200);
    expect(api.startSearch).not.toHaveBeenCalled();
    expect(useDesktopStore.getState().isSearching).toBe(false);

    useDesktopStore.getState().setExporting(false);
    await vi.advanceTimersByTimeAsync(200);
    expect(api.startSearch).toHaveBeenCalledTimes(1);
    expect(useDesktopStore.getState()).toMatchObject({ isSearching: false, rowsSetups: 1 });

    useDesktopStore.getState().setExporting(true);
    useDesktopStore.getState().setExporting(false);
    await vi.advanceTimersByTimeAsync(200);
    expect(api.startSearch).toHaveBeenCalledTimes(1);
  });

  it("runs only the latest waiting request", async () => {
    const first = { ...defaultRequest, topK: 10 };
    const latest = { ...defaultRequest, topK: 30 };
    await runSearchFromStore(first);
    await runSearchFromStore(latest);

    useDesktopStore.getState().setExporting(false);
    await vi.advanceTimersByTimeAsync(200);
    expect(api.startSearch).toHaveBeenCalledTimes(1);
    expect(api.startSearch).toHaveBeenCalledWith(latest);
  });

  it("does not search when the export ended because game data is reloading", async () => {
    await runSearchFromStore();
    useDesktopStore.setState({ isExporting: false, catalogStatus: "loading" });
    await vi.advanceTimersByTimeAsync(200);
    expect(api.startSearch).not.toHaveBeenCalled();
  });

  it("shows that a search is queued until the export finishes", async () => {
    expect(useDesktopStore.getState().searchWaitingForExport).toBe(false);
    await runSearchFromStore();
    expect(useDesktopStore.getState().searchWaitingForExport).toBe(true);
    useDesktopStore.getState().setExporting(false);
    expect(useDesktopStore.getState().searchWaitingForExport).toBe(false);
  });

  it("drops a queued search when the profile or its data changed before the export finished", async () => {
    await runSearchFromStore();
    const { catalog, request } = useDesktopStore.getState();
    useDesktopStore.setState({ request: { ...request, profileId: "convergence" } });
    useDesktopStore.setState({ isExporting: false, catalogStatus: "ready" });
    await vi.advanceTimersByTimeAsync(200);

    useDesktopStore.setState({ isExporting: true, request });
    await runSearchFromStore();
    useDesktopStore.setState({ catalog: { ...catalog } as typeof catalog });
    useDesktopStore.setState({ isExporting: false });
    await vi.advanceTimersByTimeAsync(200);
    expect(api.startSearch).not.toHaveBeenCalled();
  });

  it("forgets a queued search when the profile switch clears it", async () => {
    await runSearchFromStore();
    useDesktopStore.setState({ searchWaitingForExport: false });
    useDesktopStore.setState({ isExporting: false });
    await vi.advanceTimersByTimeAsync(200);
    expect(api.startSearch).not.toHaveBeenCalled();
  });
});

describe("Rankings LRU cache in runSearchFromStore", () => {
  const catalogFor = (profileId: string, modelVersion = "model-v1") => ({
    dataManifest: {
      profile: { id: profileId, label: profileId, experimental: false, badge: null },
      schemaVersion: "v1",
      datasetVersion: "ds-1",
      modelVersion,
      rules: {
        standardMaxUpgrade: 25,
        somberMaxUpgrade: 10,
        separateUpgradeCaps: true,
        scadutreeScaling: true,
        extendedScalingGrades: false,
        statusBuildupScales: true,
      },
      capabilities: {
        classBudget: true,
        statusBuildup: true,
      },
    },
  }) as unknown as CatalogDto;

  it("reuses completed Rankings searches when catalog is loaded, and invalidates on version change", async () => {
    const firstRows = [solvedBuild({ weaponName: "Uchigatana" })];
    const secondRows = [solvedBuild({ weaponName: "Nagakiba" })];
    const altRequest = { ...defaultRequest, twoHanding: !defaultRequest.twoHanding };
    useDesktopStore.setState({ catalog: catalogFor("vanilla", "model-v1") });
    vi.mocked(api.startSearch).mockResolvedValueOnce({ jobId: "j1" }).mockResolvedValueOnce({ jobId: "j2" }).mockResolvedValueOnce({ jobId: "j3" });
    vi.mocked(api.searchStatus)
      .mockResolvedValueOnce({ progress: null, finished: { jobId: "j1", rows: firstRows, cancelled: false, error: null, setups: 12 } })
      .mockResolvedValueOnce({ progress: null, finished: { jobId: "j2", rows: secondRows, cancelled: false, error: null, setups: 15 } })
      .mockResolvedValueOnce({ progress: null, finished: { jobId: "j3", rows: firstRows, cancelled: false, error: null, setups: 12 } });

    expect(await runSearchFromStore(defaultRequest)).toBe(true);
    expect(await runSearchFromStore(altRequest)).toBe(true);
    expect(api.startSearch).toHaveBeenCalledTimes(2);

    // Toggling back hits the Rankings LRU cache without calling startSearch.
    expect(await runSearchFromStore(defaultRequest)).toBe(true);
    expect(api.startSearch).toHaveBeenCalledTimes(2);
    expect(useDesktopStore.getState()).toMatchObject({ rows: firstRows, rowsSetups: 12, isSearching: false, resultsStale: false });

    // A new catalog/model version misses the cache.
    useDesktopStore.setState({ catalog: catalogFor("vanilla", "model-v2") });
    expect(await runSearchFromStore(defaultRequest)).toBe(true);
    expect(api.startSearch).toHaveBeenCalledTimes(3);
  });

  it("does not cache cancelled or failed Rankings searches", async () => {
    useDesktopStore.setState({ catalog: catalogFor("vanilla") });
    vi.mocked(api.startSearch)
      .mockResolvedValueOnce({ jobId: "cancelled" })
      .mockResolvedValueOnce({ jobId: "failed" })
      .mockResolvedValueOnce({ jobId: "ok" });
    vi.mocked(api.searchStatus)
      .mockResolvedValueOnce({ progress: null, finished: { jobId: "cancelled", rows: [], cancelled: true, error: null, setups: 0 } })
      .mockResolvedValueOnce({ progress: null, finished: { jobId: "failed", rows: [], cancelled: false, error: "boom", setups: 0 } })
      .mockResolvedValueOnce({ progress: null, finished: { jobId: "ok", rows: [solvedBuild()], cancelled: false, error: null, setups: 3 } });

    expect(await runSearchFromStore(defaultRequest)).toBe(false);
    expect(await runSearchFromStore(defaultRequest)).toBe(false);
    expect(await runSearchFromStore(defaultRequest)).toBe(true);
    expect(api.startSearch).toHaveBeenCalledTimes(3);
  });

  it("cancels an in-flight Rankings search on cache hit and prevents stale overwrites", async () => {
    const cachedRows = [solvedBuild({ weaponName: "Cached" })];
    const staleRows = [solvedBuild({ weaponName: "Stale" })];
    const slowRequest = { ...defaultRequest, topK: 50 };
    let resolveSlow!: (status: SearchJobStatusDto) => void;
    useDesktopStore.setState({ catalog: catalogFor("vanilla") });

    vi.mocked(api.startSearch).mockResolvedValueOnce({ jobId: "warm" }).mockResolvedValueOnce({ jobId: "slow" });
    vi.mocked(api.cancelSearch).mockResolvedValue(true);
    vi.mocked(api.searchStatus)
      .mockResolvedValueOnce({ progress: null, finished: { jobId: "warm", rows: cachedRows, cancelled: false, error: null, setups: 7 } })
      .mockImplementationOnce(() => new Promise<SearchJobStatusDto>(resolve => { resolveSlow = resolve; }));

    // Warm the cache for defaultRequest.
    expect(await runSearchFromStore(defaultRequest)).toBe(true);

    // Start a slow uncached search.
    const slow = runSearchFromStore(slowRequest);
    await vi.advanceTimersByTimeAsync(0);
    expect(useDesktopStore.getState().activeJobId).toBe("slow");

    // Toggle back to defaultRequest: instant cache hit cancels "slow" and publishes cachedRows.
    expect(await runSearchFromStore(defaultRequest)).toBe(true);
    expect(api.cancelSearch).toHaveBeenCalledExactlyOnceWith("slow");
    expect(useDesktopStore.getState()).toMatchObject({ rows: cachedRows, rowsSetups: 7, isSearching: false, activeJobId: null, error: null });

    // Late completion of "slow" cannot overwrite cachedRows.
    resolveSlow({ progress: null, finished: { jobId: "slow", rows: staleRows, cancelled: false, error: null, setups: 99 } });
    expect(await slow).toBe(false);
    expect(useDesktopStore.getState()).toMatchObject({ rows: cachedRows, rowsSetups: 7, isSearching: false, error: null });
    expect(api.startSearch).toHaveBeenCalledTimes(2);
  });

  it("bypasses the Rankings LRU cache for runSearchRequestForRows", async () => {
    useDesktopStore.setState({ catalog: catalogFor("vanilla") });
    vi.mocked(api.startSearch).mockResolvedValueOnce({ jobId: "warm" }).mockResolvedValueOnce({ jobId: "direct" });
    vi.mocked(api.searchStatus)
      .mockResolvedValueOnce({ progress: null, finished: { jobId: "warm", rows: [], cancelled: false, error: null, setups: 1 } })
      .mockResolvedValueOnce({ progress: null, finished: { jobId: "direct", rows: [], cancelled: false, error: null, setups: 1 } });

    expect(await runSearchFromStore(defaultRequest)).toBe(true);
    await expect(runSearchRequestForRows(defaultRequest)).resolves.toEqual([]);
    expect(api.startSearch).toHaveBeenCalledTimes(2);
  });

  it("bypasses the Rankings LRU cache on an explicit rerun of already-current results", async () => {
    useDesktopStore.setState({ catalog: catalogFor("vanilla") });
    vi.mocked(api.startSearch).mockResolvedValueOnce({ jobId: "first" }).mockResolvedValueOnce({ jobId: "rerun" });
    vi.mocked(api.searchStatus)
      .mockResolvedValueOnce({ progress: null, finished: { jobId: "first", rows: [solvedBuild()], cancelled: false, error: null, setups: 1 } })
      .mockResolvedValueOnce({ progress: null, finished: { jobId: "rerun", rows: [solvedBuild()], cancelled: false, error: null, setups: 1 } });

    expect(await runSearchFromStore(defaultRequest)).toBe(true);
    expect(await runSearchFromStore(defaultRequest)).toBe(true);
    expect(api.startSearch).toHaveBeenCalledTimes(2);
  });
});
