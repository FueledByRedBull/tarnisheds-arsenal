import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { weaponProfile, search, solveBuild } = vi.hoisted(() => ({ weaponProfile: vi.fn(), search: vi.fn(), solveBuild: vi.fn() }));
vi.mock("./workflows", () => ({ runSearchRequestForRows: search }));

vi.mock("./api", () => ({
  api: { weaponProfile, solveBuild },
}));

import {
  cachedComparisonSearch,
  cachedSolveBuild,
  cachedWeaponProfile as cachedProfileWeaponProfile,
  clearAnalysisCaches,
  getAnalysisCacheGeneration,
  getCachedRankingsSearch,
  setAnalysisCacheVersion,
  setCachedRankingsSearch,
} from "./analysis-cache";
import { defaultRequest } from "./state";
import type { SolvedBuildDto, WeaponProfileDto } from "./types";

const profile: WeaponProfileDto = {
  canChangeAow: true,
  nativeSkillName: "Stamp (Upward Cut)",
  requirements: { strStat: 16, dex: 13, intStat: 9, fai: 9, arc: 7 },
  maxUpgrade: 25,
  isSomber: false,
  disablesTwoHandBonus: false,
  forcesTwoHanding: false,
  weight: 9,
  moveCount: 5,
  oneHandedPoise: { light: "5", heavy: "10", chargedHeavy: "30", jumpingLight: "7.5", jumpingHeavy: "20" },
  twoHandedPoise: { light: "6.5", heavy: "11", chargedHeavy: "33", jumpingLight: "9.75", jumpingHeavy: "22" },
  affinities: ["Standard"],
  compatibleAows: ["Lion's Claw"],
};

const cachedWeaponProfile = (
  weaponName: string,
  affinity: string | null,
  signal?: AbortSignal,
) => cachedProfileWeaponProfile("vanilla", weaponName, affinity, signal);

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}

describe("analysis cache", () => {
  beforeEach(() => {
    vi.useRealTimers();
    clearAnalysisCaches();
    weaponProfile.mockReset();
    search.mockReset();
    solveBuild.mockReset();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("reuses recent completed comparisons via LRU for the same request and data identity", async () => {
    search.mockResolvedValue([]);
    const signal = new AbortController().signal;
    await cachedComparisonSearch(defaultRequest, signal);
    await cachedComparisonSearch({ ...defaultRequest }, signal);
    expect(search).toHaveBeenCalledTimes(1);
    const changed = { ...defaultRequest, twoHanding: !defaultRequest.twoHanding };
    await cachedComparisonSearch(changed, signal);
    await cachedComparisonSearch(defaultRequest, signal);
    expect(search).toHaveBeenCalledTimes(2);
    setAnalysisCacheVersion("comparison-new-model");
    await cachedComparisonSearch(defaultRequest, signal);
    expect(search).toHaveBeenCalledTimes(3);
  });

  it("evicts the least-recently-used comparison search past capacity (16)", async () => {
    search.mockResolvedValue([]);
    const signal = new AbortController().signal;
    for (let index = 0; index < 16; index += 1) {
      await cachedComparisonSearch({ ...defaultRequest, topK: index + 1 }, signal);
    }
    // Touch entry 0 so entry 1 becomes least recently used.
    await cachedComparisonSearch({ ...defaultRequest, topK: 1 }, signal);
    await cachedComparisonSearch({ ...defaultRequest, topK: 17 }, signal);
    expect(search).toHaveBeenCalledTimes(17);

    // Entry 0 stayed cached; entry 1 was evicted.
    await cachedComparisonSearch({ ...defaultRequest, topK: 1 }, signal);
    expect(search).toHaveBeenCalledTimes(17);
    await cachedComparisonSearch({ ...defaultRequest, topK: 2 }, signal);
    expect(search).toHaveBeenCalledTimes(18);
  });

  it("stores, evicts (max 32), expires, and invalidates rankings search cache entries", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-01-01T00:00:00Z"));
    setAnalysisCacheVersion("rankings-v1");
    const generation = getAnalysisCacheGeneration();
    const rowValue = (setups: number) => ({ rows: [] as SolvedBuildDto[], setups });

    expect(getCachedRankingsSearch(defaultRequest)).toBeNull();
    setCachedRankingsSearch(defaultRequest, rowValue(7), generation);
    expect(getCachedRankingsSearch({ ...defaultRequest })).toEqual(rowValue(7));

    // Stale generation writes are ignored.
    setCachedRankingsSearch({ ...defaultRequest, topK: 99 }, rowValue(99), generation - 1);
    expect(getCachedRankingsSearch({ ...defaultRequest, topK: 99 })).toBeNull();

    // TTL expiration.
    vi.advanceTimersByTime(15 * 60 * 1000 + 1);
    expect(getCachedRankingsSearch(defaultRequest)).toBeNull();

    // LRU capacity (32).
    for (let index = 0; index < 32; index += 1) {
      setCachedRankingsSearch({ ...defaultRequest, topK: index + 1 }, rowValue(index + 1), generation);
    }
    expect(getCachedRankingsSearch({ ...defaultRequest, topK: 1 })).toEqual(rowValue(1));
    setCachedRankingsSearch({ ...defaultRequest, topK: 33 }, rowValue(33), generation);
    expect(getCachedRankingsSearch({ ...defaultRequest, topK: 1 })).toEqual(rowValue(1));
    expect(getCachedRankingsSearch({ ...defaultRequest, topK: 2 })).toBeNull();

    // Version change clears entries and bumps generation.
    setAnalysisCacheVersion("rankings-v2");
    expect(getAnalysisCacheGeneration()).toBeGreaterThan(generation);
    expect(getCachedRankingsSearch({ ...defaultRequest, topK: 1 })).toBeNull();
    setCachedRankingsSearch({ ...defaultRequest, topK: 1 }, rowValue(1), generation);
    expect(getCachedRankingsSearch({ ...defaultRequest, topK: 1 })).toBeNull();
  });

  it("does not retain cancelled, failed, or invalidated comparison work", async () => {
    const pending = deferred<SolvedBuildDto[]>();
    search.mockReturnValueOnce(pending.promise).mockRejectedValueOnce(new Error("failed")).mockResolvedValue([]);
    const controller = new AbortController();
    const result = cachedComparisonSearch(defaultRequest, controller.signal);
    controller.abort();
    pending.resolve([]);
    await expect(result).rejects.toThrow("Calculation stopped.");
    const signal = new AbortController().signal;
    await expect(cachedComparisonSearch(defaultRequest, signal)).rejects.toThrow("failed");
    await cachedComparisonSearch(defaultRequest, signal);
    expect(search).toHaveBeenCalledTimes(3);
    clearAnalysisCaches();
    const stale = deferred<SolvedBuildDto[]>();
    search.mockReturnValueOnce(stale.promise);
    const old = cachedComparisonSearch(defaultRequest, signal);
    clearAnalysisCaches();
    stale.resolve([]);
    await old;
    await cachedComparisonSearch(defaultRequest, signal);
    expect(search).toHaveBeenCalledTimes(5);
  });

  it("reuses a resolved cache hit without calling the loader again", async () => {
    weaponProfile.mockResolvedValue(profile);

    await expect(cachedWeaponProfile("Claymore", "Standard")).resolves.toEqual(profile);
    await expect(cachedWeaponProfile("Claymore", "Standard")).resolves.toEqual(profile);

    expect(weaponProfile).toHaveBeenCalledTimes(1);
  });

  it.each(["last subscriber", "profile change", "eviction"])("cancels shared native work on %s", async (reason) => {
    const pending = deferred<SolvedBuildDto | null>();
    solveBuild.mockReturnValueOnce(pending.promise).mockResolvedValue(null);
    const first = new AbortController();
    const second = new AbortController();
    const a = cachedSolveBuild(defaultRequest, "Uchigatana", "Keen", null, first.signal).catch(error => error);
    const b = cachedSolveBuild(defaultRequest, "Uchigatana", "Keen", null, second.signal).catch(error => error);
    const nativeSignal = solveBuild.mock.calls[0][4] as AbortSignal;
    expect(solveBuild).toHaveBeenCalledTimes(1);
    first.abort();
    expect(nativeSignal.aborted).toBe(false);
    if (reason === "eviction") {
      for (let index = 0; index < 128; index++) await cachedSolveBuild(defaultRequest, `Weapon ${index}`, null, null);
    }
    if (reason === "profile change") clearAnalysisCaches();
    else second.abort();
    expect(nativeSignal.aborted).toBe(true);
    pending.resolve(null);
    expect(await a).toBeInstanceOf(Error);
    expect(await b).toBeInstanceOf(Error);
  });

  it("keeps pending work through eviction, so a repeat request shares it", async () => {
    const pending = deferred<SolvedBuildDto | null>();
    solveBuild.mockReturnValueOnce(pending.promise).mockResolvedValue(null);
    const first = cachedSolveBuild(defaultRequest, "Uchigatana", "Keen", null, new AbortController().signal);
    for (let index = 0; index < 128; index++) await cachedSolveBuild(defaultRequest, `Weapon ${index}`, null, null);
    const repeat = cachedSolveBuild(defaultRequest, "Uchigatana", "Keen", null, new AbortController().signal);
    expect(solveBuild).toHaveBeenCalledTimes(129);
    pending.resolve(null);
    expect(await first).toBeNull();
    expect(await repeat).toBeNull();
  });

  it("keeps identical loadouts isolated across game profiles", async () => {
    weaponProfile.mockResolvedValue(profile);

    await cachedProfileWeaponProfile("vanilla", "Claymore", "Standard");
    await cachedProfileWeaponProfile("convergence", "Claymore", "Standard");

    expect(weaponProfile).toHaveBeenCalledTimes(2);
  });

  it("expires resolved entries after the TTL", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-01-01T00:00:00Z"));
    weaponProfile.mockResolvedValue(profile);

    await cachedWeaponProfile("Claymore", "Standard");
    vi.advanceTimersByTime(15 * 60 * 1000 - 1);
    await cachedWeaponProfile("Claymore", "Standard");
    expect(weaponProfile).toHaveBeenCalledTimes(1);

    vi.advanceTimersByTime(2);
    await cachedWeaponProfile("Claymore", "Standard");
    expect(weaponProfile).toHaveBeenCalledTimes(2);
  });

  it("evicts the least-recently-used resolved entry at capacity", async () => {
    weaponProfile.mockResolvedValue(profile);
    for (let index = 0; index < 128; index += 1) {
      await cachedWeaponProfile(`Weapon ${index}`, "Standard");
    }
    await cachedWeaponProfile("Weapon 0", "Standard");
    await cachedWeaponProfile("Weapon 128", "Standard");
    await cachedWeaponProfile("Weapon 0", "Standard");
    await cachedWeaponProfile("Weapon 1", "Standard");

    expect(weaponProfile).toHaveBeenCalledTimes(130);
  });

  it("invalidates every entry when the data version changes", async () => {
    weaponProfile.mockResolvedValue(profile);
    setAnalysisCacheVersion("cache-test-v1");
    await cachedWeaponProfile("Claymore", "Standard");
    setAnalysisCacheVersion("cache-test-v1");
    await cachedWeaponProfile("Claymore", "Standard");
    setAnalysisCacheVersion("cache-test-v2");
    await cachedWeaponProfile("Claymore", "Standard");

    expect(weaponProfile).toHaveBeenCalledTimes(2);
  });

  it("stays bounded across a long session while retaining the hottest entries", async () => {
    weaponProfile.mockResolvedValue(profile);
    for (let index = 0; index < 2_000; index += 1) {
      await cachedWeaponProfile(`Session Weapon ${index}`, "Standard");
    }
    for (let index = 1_872; index < 2_000; index += 1) {
      await cachedWeaponProfile(`Session Weapon ${index}`, "Standard");
    }
    expect(weaponProfile).toHaveBeenCalledTimes(2_000);

    await cachedWeaponProfile("Session Weapon 0", "Standard");
    expect(weaponProfile).toHaveBeenCalledTimes(2_001);
  });

  it("shares one in-flight request for duplicate subscribers", async () => {
    const pending = deferred<WeaponProfileDto>();
    weaponProfile.mockReturnValueOnce(pending.promise);

    const first = cachedWeaponProfile("Claymore", "Standard");
    const second = cachedWeaponProfile("Claymore", "Standard");
    pending.resolve(profile);

    await expect(first).resolves.toEqual(profile);
    await expect(second).resolves.toEqual(profile);
    expect(weaponProfile).toHaveBeenCalledTimes(1);
  });

  it("evicts rejected work so a retry can succeed", async () => {
    weaponProfile.mockRejectedValueOnce(new Error("cancelled"));
    weaponProfile.mockResolvedValueOnce(profile);

    await expect(cachedWeaponProfile("Claymore", "Standard")).rejects.toThrow("cancelled");
    await expect(cachedWeaponProfile("Claymore", "Standard")).resolves.toEqual(profile);
    expect(weaponProfile).toHaveBeenCalledTimes(2);
  });

  it("does not let an abandoned rejection evict newer work with the same key", async () => {
    const abandoned = deferred<WeaponProfileDto>();
    const replacement = deferred<WeaponProfileDto>();
    weaponProfile
      .mockReturnValueOnce(abandoned.promise)
      .mockReturnValueOnce(replacement.promise);

    const oldPromise = cachedWeaponProfile("Claymore", "Standard");
    clearAnalysisCaches();
    const newPromise = cachedWeaponProfile("Claymore", "Standard");
    abandoned.reject(new Error("cancelled"));
    await expect(oldPromise).rejects.toThrow("cancelled");

    const sharedReplacement = cachedWeaponProfile("Claymore", "Standard");
    replacement.resolve(profile);
    await expect(newPromise).resolves.toEqual(profile);
    await expect(sharedReplacement).resolves.toEqual(profile);
    expect(weaponProfile).toHaveBeenCalledTimes(2);
  });

  it("keeps shared work while one subscriber remains", async () => {
    const pending = deferred<WeaponProfileDto>();
    weaponProfile.mockReturnValueOnce(pending.promise);
    const firstController = new AbortController();
    const secondController = new AbortController();

    const first = cachedWeaponProfile("Claymore", "Standard", firstController.signal);
    const second = cachedWeaponProfile("Claymore", "Standard", secondController.signal);
    firstController.abort();

    await expect(first).rejects.toThrow("Calculation stopped.");
    const third = cachedWeaponProfile("Claymore", "Standard");
    pending.resolve(profile);
    await expect(second).resolves.toEqual(profile);
    await expect(third).resolves.toEqual(profile);
    expect(weaponProfile).toHaveBeenCalledTimes(1);
  });

  it("evicts in-flight work after every subscriber cancels", async () => {
    const abandoned = deferred<WeaponProfileDto>();
    weaponProfile.mockReturnValueOnce(abandoned.promise).mockResolvedValueOnce(profile);
    const firstController = new AbortController();
    const secondController = new AbortController();

    const first = cachedWeaponProfile("Claymore", "Standard", firstController.signal);
    const second = cachedWeaponProfile("Claymore", "Standard", secondController.signal);
    firstController.abort();
    secondController.abort();

    await expect(first).rejects.toThrow("Calculation stopped.");
    await expect(second).rejects.toThrow("Calculation stopped.");
    await expect(cachedWeaponProfile("Claymore", "Standard")).resolves.toEqual(profile);
    expect(weaponProfile).toHaveBeenCalledTimes(2);
    abandoned.resolve(profile);
  });

  it("does not cache a late completion after every subscriber cancels", async () => {
    const abandoned = deferred<WeaponProfileDto>();
    const replacement = { ...profile, maxUpgrade: 10, isSomber: true };
    weaponProfile.mockReturnValueOnce(abandoned.promise).mockResolvedValueOnce(replacement);
    const controller = new AbortController();

    const cancelled = cachedWeaponProfile("Claymore", "Standard", controller.signal);
    controller.abort();
    await expect(cancelled).rejects.toThrow("Calculation stopped.");
    await expect(cachedWeaponProfile("Claymore", "Standard")).resolves.toEqual(replacement);
    abandoned.resolve(profile);
    await abandoned.promise;
    await expect(cachedWeaponProfile("Claymore", "Standard")).resolves.toEqual(replacement);

    expect(weaponProfile).toHaveBeenCalledTimes(2);
  });
});
