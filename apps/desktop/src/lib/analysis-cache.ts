import { api } from "./api";
import { cancelledError } from "./native-jobs";
import { rowFingerprint, stableSignature } from "./session";
import { OptimizeRequestDto, SolvedBuildDto, UpgradePointDto, WeaponProfileDto } from "./types";
import { runSearchRequestForRows } from "./workflows";

type CacheKey = string;
type CacheEntry<T> = {
  promise: Promise<T>;
  expiresAt: number;
  pending: boolean;
  subscribers: number;
  controller: AbortController;
};

type RankingsCacheValue = { rows: SolvedBuildDto[]; setups: number };

const CACHE_TTL_MS = 15 * 60 * 1000;
const COMPARISON_CACHE_MAX_ENTRIES = 16;
const RANKINGS_CACHE_MAX_ENTRIES = 32;
const solveBuildCache = new Map<CacheKey, CacheEntry<SolvedBuildDto | null>>();
const upgradeSeriesCache = new Map<CacheKey, CacheEntry<UpgradePointDto[]>>();
const weaponProfileCache = new Map<CacheKey, CacheEntry<WeaponProfileDto>>();
const completedComparisonCache = new Map<CacheKey, { rows: SolvedBuildDto[]; expiresAt: number }>();
const rankingsSearchCache = new Map<CacheKey, RankingsCacheValue & { expiresAt: number }>();
let cacheDataVersion = "unknown";
let cacheGeneration = 0;

function trimLru<T>(cache: Map<CacheKey, T>, maxEntries: number): void {
  for (const oldKey of cache.keys()) {
    if (cache.size <= maxEntries) break;
    cache.delete(oldKey);
  }
}

export function getAnalysisCacheGeneration(): number {
  return cacheGeneration;
}

export function setAnalysisCacheVersion(dataVersion: string): void {
  if (cacheDataVersion === dataVersion) return;
  cacheDataVersion = dataVersion;
  clearAnalysisCaches();
}

export function clearAnalysisCaches(): void {
  cacheGeneration += 1;
  completedComparisonCache.clear();
  rankingsSearchCache.clear();
  for (const cache of [solveBuildCache, upgradeSeriesCache, weaponProfileCache]) {
    for (const entry of cache.values()) if (entry.pending) entry.controller.abort();
  }
  solveBuildCache.clear();
  upgradeSeriesCache.clear();
  weaponProfileCache.clear();
}

export function getCachedRankingsSearch(
  request: OptimizeRequestDto,
  dataVersion = cacheDataVersion,
): RankingsCacheValue | null {
  const key = stableSignature({ version: dataVersion, request });
  const entry = rankingsSearchCache.get(key);
  if (!entry) return null;
  if (entry.expiresAt <= Date.now()) {
    rankingsSearchCache.delete(key);
    return null;
  }
  rankingsSearchCache.delete(key);
  rankingsSearchCache.set(key, entry);
  return { rows: entry.rows, setups: entry.setups };
}

export function setCachedRankingsSearch(
  request: OptimizeRequestDto,
  value: RankingsCacheValue,
  expectedGeneration: number,
  dataVersion = cacheDataVersion,
): void {
  if (cacheGeneration !== expectedGeneration) return;
  const key = stableSignature({ version: dataVersion, request });
  rankingsSearchCache.delete(key);
  rankingsSearchCache.set(key, { rows: value.rows, setups: value.setups, expiresAt: Date.now() + CACHE_TTL_MS });
  trimLru(rankingsSearchCache, RANKINGS_CACHE_MAX_ENTRIES);
}

export async function cachedComparisonSearch(request: OptimizeRequestDto, signal: AbortSignal): Promise<SolvedBuildDto[]> {
  if (signal.aborted) throw cancelledError();
  const version = cacheDataVersion;
  const generation = cacheGeneration;
  const key = stableSignature({ version, request });
  const now = Date.now();
  const hit = completedComparisonCache.get(key);
  if (hit && hit.expiresAt > now) {
    completedComparisonCache.delete(key);
    completedComparisonCache.set(key, hit);
    return hit.rows;
  }
  if (hit) completedComparisonCache.delete(key);
  const rows = await runSearchRequestForRows(request, signal);
  if (signal.aborted) throw cancelledError();
  if (cacheGeneration === generation) {
    completedComparisonCache.delete(key);
    completedComparisonCache.set(key, { rows, expiresAt: Date.now() + CACHE_TTL_MS });
    trimLru(completedComparisonCache, COMPARISON_CACHE_MAX_ENTRIES);
  }
  return rows;
}

export function cachedWeaponProfile(profileId: string, weaponName: string, affinity: string | null, signal?: AbortSignal): Promise<WeaponProfileDto> {
  return cached(weaponProfileCache, 128, { profileId, weaponName, affinity }, () => api.weaponProfile(profileId, weaponName, affinity), signal);
}

export function cachedSolveBuild(
  base: OptimizeRequestDto,
  weaponName: string,
  affinity: string | null,
  aowName: string | null,
  signal?: AbortSignal,
): Promise<SolvedBuildDto | null> {
  return cached(solveBuildCache, 128, { base, weaponName, affinity, aowName }, signal =>
    api.solveBuild(base, weaponName, affinity, aowName, signal), signal);
}

export function cachedUpgradeSeries(
  base: OptimizeRequestDto,
  solved: SolvedBuildDto,
  maxUpgrade: number,
  signal?: AbortSignal,
): Promise<UpgradePointDto[]> {
  return cached(upgradeSeriesCache, 64, { base, solved: rowFingerprint(solved), maxUpgrade }, signal =>
    api.buildUpgradeSeries(base, solved, maxUpgrade, signal), signal);
}

function cached<T>(
  cache: Map<CacheKey, CacheEntry<T>>,
  maxEntries: number,
  keyParts: unknown,
  loader: (signal: AbortSignal) => Promise<T>,
  signal?: AbortSignal,
): Promise<T> {
  if (signal?.aborted) return Promise.reject(cancelledError());
  const key = stableSignature({ dataVersion: cacheDataVersion, keyParts });
  const now = Date.now();
  const entry = cache.get(key);
  if (entry && entry.expiresAt > now) {
    cache.delete(key);
    cache.set(key, entry);
    return subscribe(cache, key, entry, signal);
  }
  if (entry) cache.delete(key);
  const controller = new AbortController();
  const promise = loader(controller.signal).then((value) => {
    nextEntry.pending = false;
    if (controller.signal.aborted) throw cancelledError();
    return value;
  }).catch((error) => {
    nextEntry.pending = false;
    if (cache.get(key) === nextEntry) cache.delete(key);
    throw error;
  });
  const nextEntry: CacheEntry<T> = { promise, controller, expiresAt: now + CACHE_TTL_MS, pending: true, subscribers: 0 };
  cache.set(key, nextEntry);
  // Pending entries still have subscribers; evicting one would start a duplicate native job
  // for the same key, so only settled entries are evicted (oldest first).
  for (const [oldKey, old] of cache) {
    if (cache.size <= maxEntries) break;
    if (!old.pending) cache.delete(oldKey);
  }
  return subscribe(cache, key, nextEntry, signal);
}

function subscribe<T>(
  cache: Map<CacheKey, CacheEntry<T>>,
  key: CacheKey,
  entry: CacheEntry<T>,
  signal?: AbortSignal,
): Promise<T> {
  if (!entry.pending) return entry.promise;
  entry.subscribers += 1;
  let released = false;
  const release = () => {
    if (released) return;
    released = true;
    entry.subscribers -= 1;
    if (entry.pending && entry.subscribers === 0) {
      entry.controller.abort();
      if (cache.get(key) === entry) cache.delete(key);
    }
  };
  if (!signal) return entry.promise.finally(release);
  return new Promise<T>((resolve, reject) => {
    const abort = () => {
      release();
      reject(cancelledError());
    };
    signal.addEventListener("abort", abort, { once: true });
    entry.promise.then(
      (value) => {
        if (released) return;
        signal.removeEventListener("abort", abort);
        release();
        resolve(value);
      },
      (error: unknown) => {
        if (released) return;
        signal.removeEventListener("abort", abort);
        release();
        reject(error);
      },
    );
  });
}
