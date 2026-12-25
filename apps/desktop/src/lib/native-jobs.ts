import { INITIAL_POLL_DELAY_MS, nextPollDelay } from "./polling";

export type FinishedJob = { jobId: string; cancelled: boolean; error: string | null };
export type NativeJobSuccess<T> = T extends FinishedJob
  ? Omit<T, "cancelled" | "error"> & { cancelled: false; error: null }
  : never;

// The frontend's one cancellation marker: the AbortError an AbortSignal itself raises.
export const cancelledError = () => new DOMException("Calculation stopped.", "AbortError");
export const isCancelled = (error: unknown) => error instanceof DOMException && error.name === "AbortError";

function createNativeJobSlot<S extends { finished: FinishedJob | null }>(
  status: (jobId: string) => Promise<S | null>,
  cancel: (jobId: string) => Promise<boolean>,
  progressKey: (status: S) => string,
) {
  let uncertainJobId: string | null = null;
  let pendingStatus: Promise<S | null> | null = null;
  const unknown = () => new Error("Worker state is unknown. Try again to reconnect, or restart the app before calculating.");

  async function watch(
    jobId: string,
    reject: (error: unknown) => void,
    signal?: AbortSignal,
    onStatus?: (status: S) => void,
    recovering = false,
  ): Promise<S["finished"] | undefined> {
    const timedOut = Symbol("worker state unknown");
    let expire!: (value: typeof timedOut) => void;
    const expired = new Promise<typeof timedOut>(resolve => { expire = resolve; });
    let recoveryTimer: ReturnType<typeof setTimeout> | undefined;
    let deadline = Infinity;
    let cancellationSent = false;
    let delay = INITIAL_POLL_DELAY_MS;
    let lastProgress: string | undefined;
    const requestCancellation = () => {
      if (recoveryTimer === undefined) {
        deadline = Date.now() + 3_000;
        recoveryTimer = setTimeout(() => expire(timedOut), 3_000);
      }
      if (cancellationSent) return;
      cancellationSent = true;
      void cancel(jobId).catch(reject);
    };
    signal?.addEventListener("abort", requestCancellation, { once: true });
    if (recovering || signal?.aborted) requestCancellation();
    try {
      while (Date.now() < deadline) {
        try {
          pendingStatus ??= status(jobId);
          const current = await Promise.race([pendingStatus, expired]);
          if (current === timedOut) return undefined;
          pendingStatus = null;
          // The registry removes only completed jobs; absence establishes no owner.
          if (!current) return null;
          if (current.finished) {
            if (current.finished.jobId !== jobId) throw new Error("Native status returned a different job.");
            return current.finished;
          }
          if (!cancellationSent) onStatus?.(current);
          const progress = progressKey(current);
          // The first status is the baseline, not a change.
          delay = nextPollDelay(delay, lastProgress !== undefined && progress !== lastProgress);
          lastProgress = progress;
        } catch (error) {
          pendingStatus = null;
          reject(error);
          requestCancellation();
        }
        await new Promise(resolve => setTimeout(resolve, Math.min(delay, Math.max(0, deadline - Date.now()))));
      }
      return undefined;
    } finally {
      if (recoveryTimer !== undefined) clearTimeout(recoveryTimer);
      signal?.removeEventListener("abort", requestCancellation);
    }
  }

  async function execute(
    start: () => Promise<{ jobId: string }>,
    signal: AbortSignal | undefined,
    onStatus: ((status: S) => void) | undefined,
    onStarted: ((jobId: string) => void) | undefined,
    abandon: () => void,
    resolve: (value: NativeJobSuccess<NonNullable<S["finished"]>>) => void,
    reject: (error: unknown) => void,
  ): Promise<void> {
    try {
      if (signal?.aborted) throw cancelledError();
      if (uncertainJobId) {
        const recovered = await watch(uncertainJobId, () => {}, undefined, undefined, true);
        if (recovered === undefined) throw unknown();
        uncertainJobId = null;
      }
      if (signal?.aborted) throw cancelledError();
      signal?.removeEventListener("abort", abandon);
      const { jobId } = await start();
      uncertainJobId = jobId;
      try {
        onStarted?.(jobId);
      } catch (error) {
        reject(error);
        const recovered = await watch(jobId, () => {}, undefined, undefined, true);
        if (recovered !== undefined) uncertainJobId = null;
        return;
      }
      const finished = await watch(jobId, reject, signal, onStatus);
      if (finished === undefined) throw unknown();
      uncertainJobId = null;
      if (signal?.aborted || finished?.cancelled) throw cancelledError();
      if (!finished) throw new Error("Native job disappeared before returning a result.");
      if (finished.error) throw new Error(finished.error);
      // Native null and empty errors both mean success; expose one normalized shape.
      resolve({ ...finished, cancelled: false, error: null } as NativeJobSuccess<NonNullable<S["finished"]>>);
    } catch (error) {
      reject(error);
    } finally {
      signal?.removeEventListener("abort", abandon);
    }
  }

  return {
    isUncertain: () => uncertainJobId !== null,
    execute,
  };
}

// Both queues retain native ownership independently of the caller's promise.
export function createNativeJobQueue<S extends { finished: FinishedJob | null }>(
  status: (jobId: string) => Promise<S | null>,
  cancel: (jobId: string) => Promise<boolean>,
  progressKey: (status: S) => string = () => "",
) {
  const slot = createNativeJobSlot(status, cancel, progressKey);
  let tail: Promise<void> = Promise.resolve();

  return (
    start: () => Promise<{ jobId: string }>,
    signal?: AbortSignal,
    onStatus?: (status: S) => void,
    onStarted?: (jobId: string) => void,
  ): Promise<NativeJobSuccess<NonNullable<S["finished"]>>> => new Promise((resolve, reject) => {
    // A request still waiting for its turn owns no native work, so aborting it ends it at once.
    const abandon = () => reject(cancelledError());
    if (signal?.aborted) abandon();
    else signal?.addEventListener("abort", abandon, { once: true });
    tail = tail.then(() => slot.execute(start, signal, onStatus, onStarted, abandon, resolve, reject));
  });
}

// Bounded multi-slot pool built on the same per-slot ownership and recovery state machine.
// Healthy idle slots are preferred so a stalled slot never blocks unrelated sibling work.
export function createBoundedNativeJobPool<S extends { finished: FinishedJob | null }>(
  concurrency: number,
  status: (jobId: string) => Promise<S | null>,
  cancel: (jobId: string) => Promise<boolean>,
  progressKey: (status: S) => string = () => "",
) {
  if (!Number.isInteger(concurrency) || concurrency < 1) {
    throw new RangeError("Pool concurrency must be a positive integer.");
  }
  type Slot = { runner: ReturnType<typeof createNativeJobSlot<S>>; busy: boolean };
  type QueuedTask = {
    start: () => Promise<{ jobId: string }>;
    signal?: AbortSignal;
    onStatus?: (status: S) => void;
    onStarted?: (jobId: string) => void;
    resolve: (value: NativeJobSuccess<NonNullable<S["finished"]>>) => void;
    reject: (error: unknown) => void;
    abandon: () => void;
    abandoned: boolean;
  };
  const slots: Slot[] = Array.from({ length: concurrency }, () => ({
    runner: createNativeJobSlot(status, cancel, progressKey),
    busy: false,
  }));
  const pending: QueuedTask[] = [];

  const pickIdleSlot = (): Slot | undefined =>
    slots.find(slot => !slot.busy && !slot.runner.isUncertain())
    ?? slots.find(slot => !slot.busy);

  const drain = () => {
    while (pending.length > 0) {
      const slot = pickIdleSlot();
      if (!slot) return;
      const task = pending.shift()!;
      if (task.abandoned || task.signal?.aborted) {
        task.signal?.removeEventListener("abort", task.abandon);
        if (!task.abandoned) {
          task.abandoned = true;
          task.reject(cancelledError());
        }
        continue;
      }
      slot.busy = true;
      void Promise.resolve().then(async () => {
        if (task.abandoned || task.signal?.aborted) {
          task.signal?.removeEventListener("abort", task.abandon);
          if (!task.abandoned) {
            task.abandoned = true;
            task.reject(cancelledError());
          }
          return;
        }
        await slot.runner.execute(
          task.start,
          task.signal,
          task.onStatus,
          task.onStarted,
          task.abandon,
          task.resolve,
          task.reject,
        );
      }).finally(() => {
        slot.busy = false;
        drain();
      });
    }
  };

  return (
    start: () => Promise<{ jobId: string }>,
    signal?: AbortSignal,
    onStatus?: (status: S) => void,
    onStarted?: (jobId: string) => void,
  ): Promise<NativeJobSuccess<NonNullable<S["finished"]>>> => new Promise((resolve, reject) => {
    if (signal?.aborted) {
      reject(cancelledError());
      return;
    }
    const task: QueuedTask = {
      start,
      signal,
      onStatus,
      onStarted,
      resolve,
      reject,
      abandoned: false,
      abandon: () => {
        if (task.abandoned) return;
        task.abandoned = true;
        const index = pending.indexOf(task);
        if (index !== -1) pending.splice(index, 1);
        signal?.removeEventListener("abort", task.abandon);
        reject(cancelledError());
      },
    };
    signal?.addEventListener("abort", task.abandon, { once: true });
    pending.push(task);
    drain();
  });
}
