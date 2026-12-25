import { afterEach, describe, expect, it, vi } from "vitest";
import { createBoundedNativeJobPool, createNativeJobQueue } from "./native-jobs";

afterEach(() => vi.useRealTimers());

it.each([null, ""])("normalizes a successful terminal error %j to null", async (error) => {
  type Status = { finished: { jobId: string; cancelled: boolean; error: string | null; value: number } | null };
  const queue = createNativeJobQueue<Status>(async () => ({ finished: { jobId: "ok", cancelled: false, error, value: 42 } }), vi.fn());
  await expect(queue(async () => ({ jobId: "ok" }))).resolves.toEqual({ jobId: "ok", cancelled: false, error: null, value: 42 });
});

it("rejects even an empty-error cancellation rather than exposing it as success", async () => {
  type Status = { finished: { jobId: string; cancelled: boolean; error: string | null } | null };
  const queue = createNativeJobQueue<Status>(async () => ({ finished: { jobId: "cancel", cancelled: true, error: "" } }), vi.fn());
  await expect(queue(async () => ({ jobId: "cancel" }))).rejects.toMatchObject({ name: "AbortError" });
});

it("ends a queued request as soon as it is aborted, and never starts it", async () => {
  vi.useFakeTimers();
  type Status = { finished: { jobId: string; cancelled: boolean; error: string | null } | null };
  let release = false;
  const status = vi.fn(async (jobId: string) => ({ finished: release ? { jobId, cancelled: false, error: null } : null }));
  const start = vi.fn().mockResolvedValueOnce({ jobId: "running" });
  const queue = createNativeJobQueue<Status>(status, vi.fn());
  const running = queue(start);
  await vi.advanceTimersByTimeAsync(0);
  const controller = new AbortController();
  const queued = queue(start, controller.signal).catch(error => error);
  controller.abort();
  // Rejected while the earlier job is still running.
  expect(await queued).toMatchObject({ name: "AbortError" });
  release = true;
  await vi.advanceTimersByTimeAsync(1_000);
  await running;
  expect(start).toHaveBeenCalledTimes(1);
});

it("stops polling a worker failure and permits the next job", async () => {
  vi.useFakeTimers();
  type Status = { finished: { jobId: string; cancelled: boolean; error: string | null } | null };
  const status = vi.fn()
    .mockResolvedValueOnce({ finished: null })
    .mockResolvedValueOnce({ finished: {
      jobId: "failed", cancelled: false,
      error: "Calculation worker stopped unexpectedly. Retry the operation.",
    } })
    .mockResolvedValueOnce({ finished: { jobId: "next", cancelled: false, error: null } });
  const cancel = vi.fn();
  const start = vi.fn().mockResolvedValueOnce({ jobId: "failed" }).mockResolvedValueOnce({ jobId: "next" });
  const queue = createNativeJobQueue<Status>(status, cancel);
  const failed = queue(start).catch(error => error);
  await vi.advanceTimersByTimeAsync(1_000);
  expect(await failed).toMatchObject({ message: "Calculation worker stopped unexpectedly. Retry the operation." });
  await vi.advanceTimersByTimeAsync(10_000);
  expect(status).toHaveBeenCalledTimes(2);
  expect(cancel).not.toHaveBeenCalled();
  await expect(queue(start)).resolves.toMatchObject({ jobId: "next" });
  expect(status).toHaveBeenCalledTimes(3);
  expect(start).toHaveBeenCalledTimes(2);
});

it("bounds cancellation while a status reply is stalled, then reconciles that same reply", async () => {
  vi.useFakeTimers();
  type Status = { finished: { jobId: string; cancelled: boolean; error: null } | null };
  let complete!: (status: Status) => void;
  const status = vi.fn().mockImplementationOnce(() => new Promise<Status>(resolve => { complete = resolve; }))
    .mockResolvedValue({ finished: { jobId: "new", cancelled: false, error: null } });
  const queue = createNativeJobQueue<Status>(status, vi.fn().mockResolvedValue(true));
  const start = vi.fn().mockResolvedValueOnce({ jobId: "old" }).mockResolvedValue({ jobId: "new" });
  const controller = new AbortController();
  const old = queue(start, controller.signal).catch(error => error);
  await vi.advanceTimersByTimeAsync(0);
  controller.abort();
  await vi.advanceTimersByTimeAsync(3_000);
  expect(await old).toMatchObject({ message: expect.stringContaining("state is unknown") });
  const replacement = queue(start);
  await vi.advanceTimersByTimeAsync(0);
  expect(start).toHaveBeenCalledTimes(1);
  expect(status).toHaveBeenCalledTimes(1);
  complete({ finished: { jobId: "old", cancelled: true, error: null } });
  await expect(replacement).resolves.toMatchObject({ jobId: "new" });
  expect(start).toHaveBeenCalledTimes(2);
});

it("rejects a different job's terminal reply without releasing the current worker", async () => {
  vi.useFakeTimers();
  type Status = { finished: { jobId: string; cancelled: boolean; error: null } | null };
  let oldFinished = false;
  const status = vi.fn().mockResolvedValueOnce({ finished: { jobId: "unrelated", cancelled: false, error: null } })
    .mockImplementation(async (jobId: string) => ({
      finished: jobId === "new" || oldFinished ? { jobId, cancelled: false, error: null } : null,
    }));
  const cancel = vi.fn().mockResolvedValue(true);
  const start = vi.fn().mockResolvedValueOnce({ jobId: "old" }).mockResolvedValue({ jobId: "new" });
  const queue = createNativeJobQueue<Status>(status, cancel);
  const old = queue(start).catch(error => error);
  await vi.advanceTimersByTimeAsync(0);
  expect(await old).toMatchObject({ message: "Native status returned a different job." });
  const replacement = queue(start);
  await vi.advanceTimersByTimeAsync(200);
  expect(start).toHaveBeenCalledTimes(1);
  expect(cancel).toHaveBeenCalledExactlyOnceWith("old");
  oldFinished = true;
  await vi.advanceTimersByTimeAsync(1_000);
  await expect(replacement).resolves.toMatchObject({ jobId: "new" });
  expect(start).toHaveBeenCalledTimes(2);
});

describe("createBoundedNativeJobPool", () => {
  type Status = { finished: { jobId: string; cancelled: boolean; error: string | null } | null };

  it("rejects invalid concurrency values", () => {
    expect(() => createBoundedNativeJobPool<Status>(0, vi.fn(), vi.fn())).toThrow(RangeError);
    expect(() => createBoundedNativeJobPool<Status>(-2, vi.fn(), vi.fn())).toThrow(RangeError);
    expect(() => createBoundedNativeJobPool<Status>(1.5, vi.fn(), vi.fn())).toThrow(RangeError);
  });

  it("runs up to concurrency jobs in parallel and queues extras until a slot frees", async () => {
    vi.useFakeTimers();
    const finished = new Set<string>();
    const started: string[] = [];
    const status = vi.fn(async (jobId: string): Promise<Status> => ({
      finished: finished.has(jobId) ? { jobId, cancelled: false, error: null } : null,
    }));
    const pool = createBoundedNativeJobPool<Status>(2, status, vi.fn());
    const makeStart = (id: string) => vi.fn(async () => {
      started.push(id);
      return { jobId: id };
    });

    const p1 = pool(makeStart("j1"));
    const p2 = pool(makeStart("j2"));
    const p3 = pool(makeStart("j3"));
    const p4 = pool(makeStart("j4"));
    await vi.advanceTimersByTimeAsync(0);
    expect(started).toEqual(["j1", "j2"]);

    finished.add("j1");
    await vi.advanceTimersByTimeAsync(100);
    await expect(p1).resolves.toMatchObject({ jobId: "j1" });
    expect(started).toEqual(["j1", "j2", "j3"]);

    finished.add("j2");
    await vi.advanceTimersByTimeAsync(100);
    await expect(p2).resolves.toMatchObject({ jobId: "j2" });
    expect(started).toEqual(["j1", "j2", "j3", "j4"]);

    finished.add("j3");
    finished.add("j4");
    await vi.advanceTimersByTimeAsync(100);
    await expect(p3).resolves.toMatchObject({ jobId: "j3" });
    await expect(p4).resolves.toMatchObject({ jobId: "j4" });
  });

  it("rejects an aborted queued request immediately without starting it", async () => {
    vi.useFakeTimers();
    const finished = new Set<string>();
    const status = vi.fn(async (jobId: string): Promise<Status> => ({
      finished: finished.has(jobId) ? { jobId, cancelled: false, error: null } : null,
    }));
    const pool = createBoundedNativeJobPool<Status>(2, status, vi.fn());
    const started: string[] = [];
    const startFor = (id: string) => async () => { started.push(id); return { jobId: id }; };

    const p1 = pool(startFor("j1"));
    const p2 = pool(startFor("j2"));
    const controller = new AbortController();
    const queued = pool(startFor("skipped"), controller.signal).catch(error => error);
    const p4 = pool(startFor("j4"));
    await vi.advanceTimersByTimeAsync(0);
    expect(started).toEqual(["j1", "j2"]);

    controller.abort();
    expect(await queued).toMatchObject({ name: "AbortError" });

    finished.add("j1");
    finished.add("j2");
    finished.add("j4");
    await vi.advanceTimersByTimeAsync(200);
    await Promise.all([p1, p2, p4]);
    expect(started).toEqual(["j1", "j2", "j4"]);
  });

  it("rejects a task aborted synchronously before its microtask starts", async () => {
    vi.useFakeTimers();
    const start = vi.fn(async () => ({ jobId: "never" }));
    const pool = createBoundedNativeJobPool<Status>(2, vi.fn(), vi.fn());
    const controller = new AbortController();
    const task = pool(start, controller.signal).catch(error => error);
    controller.abort();
    expect(await task).toMatchObject({ name: "AbortError" });
    await vi.advanceTimersByTimeAsync(0);
    expect(start).not.toHaveBeenCalled();
  });

  it("keeps healthy sibling slots running when one slot has a stalled status or cancel failure", async () => {
    vi.useFakeTimers();
    let releaseStalled!: (status: Status) => void;
    const cancel = vi.fn(async (jobId: string) => {
      if (jobId === "stalled") throw new Error("cancel IPC failed");
      return true;
    });
    const status = vi.fn(async (jobId: string): Promise<Status> => {
      if (jobId === "stalled") return await new Promise<Status>(resolve => { releaseStalled = resolve; });
      return { finished: { jobId, cancelled: false, error: null } };
    });
    const pool = createBoundedNativeJobPool<Status>(2, status, cancel);
    const stalledController = new AbortController();
    const stalled = pool(async () => ({ jobId: "stalled" }), stalledController.signal).catch(error => error);
    await vi.advanceTimersByTimeAsync(0);
    stalledController.abort();
    await vi.advanceTimersByTimeAsync(3_000);
    expect(await stalled).toMatchObject({ message: "cancel IPC failed" });

    // Healthy slot 1 handles new requests immediately without waiting for stalled slot 0.
    await expect(pool(async () => ({ jobId: "healthy-1" }))).resolves.toMatchObject({ jobId: "healthy-1" });
    await expect(pool(async () => ({ jobId: "healthy-2" }))).resolves.toMatchObject({ jobId: "healthy-2" });

    // Reconcile slot 0 and verify full concurrency is restored.
    let releaseHold!: (status: Status) => void;
    status.mockImplementationOnce(async () => await new Promise<Status>(resolve => { releaseHold = resolve; }));
    const hold = pool(async () => ({ jobId: "hold" }));
    await vi.advanceTimersByTimeAsync(0);
    const recover = pool(async () => ({ jobId: "after-recovery" }));
    await vi.advanceTimersByTimeAsync(0);
    releaseStalled({ finished: { jobId: "stalled", cancelled: true, error: null } });
    await expect(recover).resolves.toMatchObject({ jobId: "after-recovery" });
    releaseHold({ finished: { jobId: "hold", cancelled: false, error: null } });
    await expect(hold).resolves.toMatchObject({ jobId: "hold" });
  });
});
