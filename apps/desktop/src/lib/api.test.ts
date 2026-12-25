import { afterEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { api } from "./api";
import { defaultRequest } from "./state";
import type { SolvedBuildDto } from "./types";

// The real isTauri() reads the global flag the Tauri runtime defines.
vi.mock("@tauri-apps/api/core", async (importOriginal) => ({ ...await importOriginal<object>(), invoke: vi.fn() }));
afterEach(() => { vi.useRealTimers(); vi.unstubAllEnvs(); vi.unstubAllGlobals(); vi.resetAllMocks(); });

it("runs solve and upgrade concurrently and cancels only the aborted job", async () => {
  vi.useFakeTimers();
  vi.stubGlobal("isTauri", true);
  let solveFinished = false;
  const calls: Array<{ command: string; jobId?: string }> = [];
  vi.mocked(invoke).mockImplementation(async (command, args) => {
    const jobId = (args as { jobId?: string } | undefined)?.jobId;
    calls.push({ command, jobId });
    if (command === "start_solve_build") return { jobId: "solve" };
    if (command === "start_upgrade_series") return { jobId: "series" };
    if (command === "cancel_analysis") return true;
    if (command === "get_analysis_status") {
      const series = jobId === "series";
      return { finished: !series && !solveFinished ? null : {
        jobId: series ? "series" : "solve", kind: series ? "upgrade_series" : "solve_build",
        cancelled: !series, error: null, result: null, points: [{ upgrade: 0, metric: 10 }],
      } };
    }
    throw new Error(`Unexpected command ${command}`);
  });
  const controller = new AbortController();
  const solve = api.solveBuild(defaultRequest, "Uchigatana", "Keen", null, controller.signal).catch(error => error);
  await vi.advanceTimersByTimeAsync(0);
  controller.abort();
  const series = api.buildUpgradeSeries(defaultRequest, {} as SolvedBuildDto, 25);
  await vi.advanceTimersByTimeAsync(0);
  expect(calls).toContainEqual({ command: "cancel_analysis", jobId: "solve" });
  expect(calls.some(entry => entry.command === "start_upgrade_series")).toBe(true);
  expect(await series).toEqual([{ upgrade: 0, metric: 10 }]);
  solveFinished = true;
  await vi.advanceTimersByTimeAsync(200);
  expect(await solve).toMatchObject({ name: "AbortError" });
});

it("queues a fifth analysis calculation until one of the four pool slots finishes", async () => {
  vi.useFakeTimers();
  vi.stubGlobal("isTauri", true);
  let released = false;
  let nextId = 0;
  const startedIds: string[] = [];
  vi.mocked(invoke).mockImplementation(async (command, args) => {
    if (command === "start_upgrade_series") {
      const jobId = `series-${++nextId}`;
      startedIds.push(jobId);
      return { jobId };
    }
    if (command === "get_analysis_status") {
      const jobId = (args as { jobId: string }).jobId;
      return { finished: released || jobId === "series-5" ? {
        jobId, kind: "upgrade_series", cancelled: false, error: null, result: null, points: [{ upgrade: 0, metric: 10 }],
      } : null };
    }
    throw new Error(`Unexpected command ${command}`);
  });
  const solved = { weaponId: 100, upgrade: 25 } as SolvedBuildDto;
  const tasks = Array.from({ length: 5 }, () => api.buildUpgradeSeries(defaultRequest, solved, 25));
  await vi.advanceTimersByTimeAsync(0);
  expect(startedIds).toEqual(["series-1", "series-2", "series-3", "series-4"]);
  released = true;
  await vi.advanceTimersByTimeAsync(200);
  await Promise.all(tasks);
  expect(startedIds).toEqual(["series-1", "series-2", "series-3", "series-4", "series-5"]);
});

it("does not start native calculations for an already aborted caller", async () => {
  const controller = new AbortController();
  controller.abort();
  await expect(api.solveBuild(defaultRequest, "Uchigatana", null, null, controller.signal)).rejects.toMatchObject({ name: "AbortError" });
  expect(invoke).not.toHaveBeenCalled();
});

it("runs the frontier concurrently with other analyses and forwards the fixed context", async () => {
  vi.useFakeTimers();
  vi.stubGlobal("isTauri", true);
  let released = false;
  const points = [{ minimumArLossBps: 101, arLossPercent: 1.001 }];
  vi.mocked(invoke).mockImplementation(async (command, args) => {
    if (command === "start_upgrade_series") return { jobId: "series" };
    if (command === "start_ar_bleed_frontier") return { jobId: "frontier" };
    if (command === "get_analysis_status") {
      const frontier = (args as { jobId: string }).jobId === "frontier";
      return { finished: !frontier && !released ? null : {
        jobId: frontier ? "frontier" : "series",
        kind: frontier ? "ar_bleed_frontier" : "upgrade_series",
        cancelled: false, error: null, result: null, points: [], frontier: points,
      } };
    }
    throw new Error(`Unexpected command ${command}`);
  });
  const solved = { weaponId: 100, upgrade: 25 } as SolvedBuildDto;
  const series = api.buildUpgradeSeries(defaultRequest, solved, 25);
  const frontier = api.arBleedFrontier(defaultRequest, solved);
  await vi.advanceTimersByTimeAsync(0);
  expect(vi.mocked(invoke).mock.calls.some(([name]) => name === "start_ar_bleed_frontier")).toBe(true);
  expect(await frontier).toEqual(points);
  released = true;
  await vi.advanceTimersByTimeAsync(200);
  await series;
  expect(invoke).toHaveBeenCalledWith("start_ar_bleed_frontier", { request: { base: defaultRequest, solved } });
  const controller = new AbortController();
  controller.abort();
  await expect(api.arBleedFrontier(defaultRequest, solved, controller.signal)).rejects.toMatchObject({ name: "AbortError" });
});

describe("native and browser preview boundary", () => {
  it("requires the native runtime in a production renderer", async () => {
    vi.stubGlobal("window", {});
    vi.stubEnv("DEV", false);
    await expect(api.profiles()).rejects.toThrow("Tauri runtime is required");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("loads both fixture profiles only in the development browser preview", async () => {
    vi.stubGlobal("window", {});
    vi.stubEnv("DEV", true);
    expect((await api.profiles()).map(profile => profile.profile.id)).toEqual(["vanilla", "convergence"]);
    expect(invoke).not.toHaveBeenCalled();
  });

  it("reports a native failure without replacing it with preview results", async () => {
    vi.stubGlobal("isTauri", true);
    vi.stubEnv("DEV", true);
    vi.mocked(invoke).mockRejectedValueOnce({ message: "Snapshot rejected" });
    await expect(api.profiles()).rejects.toThrow("Snapshot rejected");
    expect(invoke).toHaveBeenCalledWith("get_profiles", undefined);
  });
});
