import { create } from "zustand";
import { MAX_COMPARE_PINS, readCompareBench, writeCompareBench } from "./compare-bench";
import { catalogVersion, verifyPresetResults } from "./preset-activation";
import { carriedHandling, parseStoredRequest, repairSummary, restoreSavedRequest, restoreSessionQuery, startingRequest } from "./restore";
import { requirementsAreEmpty, StanceMoveChoice } from "./requirements";
import { isRecord } from "./stored-build";
import {
  AffinityWatchPayloadDto,
  AffinityWatchProgressDto,
  BuildPreset,
  CatalogDto,
  DataManifestDto,
  CompareControls,
  ObjectiveId,
  Notice,
  OptimizeRequestDto,
  PathPreviewDto,
  PathProgressDto,
  PathModeId,
  SearchProgressDto,
  SolvedBuildDto,
  WorkspaceTab,
} from "./types";
import { hasCombatStatLocks, statLine, statLocksAt } from "./combat-stats";
import {
  applyProfileRules, buildOptimizeRequest, classMeta, classSwitchStats, CUSTOM_STATS_CLASS, currentStatTotal, DEFAULT_CLASS_NAME, knownWithoutCatalog,
  rowFingerprint, stableSignature, upgradeCapPatch, usesFixedStats,
} from "./session";

export interface DesktopState {
  activeWorkspace: WorkspaceTab;
  profiles: DataManifestDto[];
  catalog: CatalogDto | null;
  catalogStatus: "loading" | "ready" | "error";
  catalogError: string | null;
  request: OptimizeRequestDto;
  /** The query each profile last had, restored when the player switches back to it. */
  profileQueries: Record<string, ProfileQuery>;
  /** A profile's first query while its catalog loads; the catalog then gives it the profile's default class. */
  startingQuery: OptimizeRequestDto | null;
  loadoutSelectionRevision: number;
  rows: SolvedBuildDto[];
  /** Objective the current rows were ranked by; null when they did not come from a search. */
  rowsObjective: ObjectiveId | null;
  /** Scored setups the search behind the current rows ranked; null when they did not come from one. */
  rowsSetups: number | null;
  /** The ranking a search replaced, so rows can show how far they moved. */
  rankBaseline: { objective: ObjectiveId; rows: SolvedBuildDto[] } | null;
  resultsStale: boolean;
  /** Signature of the request whose search produced the current rows; null when they did not come from one. */
  rowsSignature: string | null;
  selected: SolvedBuildDto | null;
  compareTarget: SolvedBuildDto | null;
  restoredCompareTarget: SolvedBuildDto | null;
  compareBench: SolvedBuildDto[];
  selectedFingerprint: string | null;
  mobileInspectorOpen: boolean;
  lockedStatMode: boolean;
  compareControls: CompareControls;
  pathHorizon: number;
  /** A trace asked for from outside Paths (the palette) that Paths has not started yet. */
  pathTraceRequested: boolean;
  pathMode: PathModeId;
  /** The mode the shown paths were planned in; a mode switch keeps them until the next run. */
  pathsMode: PathModeId;
  /** The move whose stance Rankings shows in its own column and Build detail lists; null hides the column. */
  stanceColumn: StanceMoveChoice | null;
  affinityHorizon: number;
  notices: Notice[];
  isPathBusy: boolean;
  pathGeneration: number;
  activePathSignature: string | null;
  activePathJobId: string | null;
  pathProgress: PathProgressDto | null;
  pathSignature: string | null;
  paths: PathPreviewDto[];
  isAffinityBusy: boolean;
  affinityGeneration: number;
  activeAffinitySignature: string | null;
  activeAffinityJobId: string | null;
  affinityProgress: AffinityWatchProgressDto | null;
  affinitySignature: string | null;
  affinityPayload: AffinityWatchPayloadDto | null;
  error: string | null;
  isSearching: boolean;
  isExporting: boolean;
  /** A search was asked for during a CSV export and runs when it finishes. */
  searchWaitingForExport: boolean;
  searchGeneration: number;
  activeSearchSignature: string | null;
  activeJobId: string | null;
  progress: SearchProgressDto | null;
  setWorkspace: (workspace: WorkspaceTab) => void;
  setProfiles: (profiles: DataManifestDto[]) => void;
  beginProfileSwitch: (profileId: string) => void;
  setCatalogLoading: () => void;
  setCatalog: (catalog: CatalogDto) => void;
  setCatalogFailure: (message: string) => void;
  patchRequest: (patch: Partial<OptimizeRequestDto>) => void;
  applyClass: (className: string) => void;
  setRows: (rows: SolvedBuildDto[], setups: number) => void;
  selectRow: (row: SolvedBuildDto | null) => void;
  setMobileInspectorOpen: (open: boolean) => void;
  setCompareTarget: (row: SolvedBuildDto | null) => void;
  toggleCompareBench: (row: SolvedBuildDto) => void;
  clearCompareBench: () => void;
  patchCompareControls: (patch: Partial<CompareControls>) => void;
  setPathHorizon: (horizon: number) => void;
  requestPathTrace: (horizon: number) => void;
  /** Claims a pending trace request; true for the one caller that should start the trace. */
  consumePathTraceRequest: () => boolean;
  setPathMode: (mode: PathModeId) => void;
  setStanceColumn: (move: StanceMoveChoice | null) => void;
  setAffinityHorizon: (horizon: number) => void;
  setLockedStatMode: (lockedStatMode: boolean) => void;
  useRowAsLocks: (row: SolvedBuildDto) => void;
  applyExactBuild: (row: SolvedBuildDto) => void;
  pushNotice: (notice: Notice) => void;
  dismissNotice: (notice: Notice) => void;
  setError: (error: string | null) => void;
  setSearching: (isSearching: boolean) => void;
  /** A search ended without rows: the retained rows stay current only if they came from this request. */
  recheckResultsStale: (signature: string) => void;
  setExporting: (isExporting: boolean) => void;
  setSearchWaitingForExport: (waiting: boolean) => void;
  beginSearch: (signature: string) => number;
  setActiveJobId: (activeJobId: string | null) => void;
  setProgress: (progress: SearchProgressDto | null) => void;
  beginPath: (signature: string) => number;
  setActivePathJobId: (activePathJobId: string | null) => void;
  setPathProgress: (pathProgress: PathProgressDto | null) => void;
  setPaths: (paths: PathPreviewDto[], signature: string | null) => void;
  beginAffinity: (signature: string) => number;
  setActiveAffinityJobId: (activeAffinityJobId: string | null) => void;
  setAffinityProgress: (affinityProgress: AffinityWatchProgressDto | null) => void;
  setAffinityPayload: (affinityPayload: AffinityWatchPayloadDto | null, signature: string | null) => void;
  loadBuildPreset: (preset: BuildPreset, signal?: AbortSignal) => Promise<BuildPreset | null>;
}

export const defaultRequest: OptimizeRequestDto = {
  profileId: "vanilla",
  className: DEFAULT_CLASS_NAME,
  characterLevel: 9,
  vig: 12,
  mnd: 11,
  end: 13,
  strStat: 12,
  dex: 15,
  intStat: 9,
  fai: 8,
  arc: 8,
  minStr: 0,
  minDex: 0,
  minInt: 0,
  minFai: 0,
  minArc: 0,
  lockStr: null,
  lockDex: null,
  lockInt: null,
  lockFai: null,
  lockArc: null,
  standardMaxUpgrade: 25,
  somberMaxUpgrade: 10,
  exactUpgrade: false,
  twoHanding: false,
  dlcScaling: false,
  scadutreeLevel: 0,
  weaponName: null,
  affinity: null,
  aowName: null,
  weaponTypeKey: null,
  somberFilter: "all",
  filters: { version: 1, entries: [] },
  resultGrouping: "automatic",
  objective: "max_ar",
  topK: 25,
};

type ProfileQuery = { request: OptimizeRequestDto; lockedStatMode: boolean };

/** The catalog, for the workspaces: the shell mounts them only once it has loaded. */
export function useLoadedCatalog(): CatalogDto {
  const catalog = useDesktopStore((state) => state.catalog);
  if (!catalog) throw new Error("Game data is not loaded.");
  return catalog;
}

/** The query's profile rules: the catalog's once loaded, the profile list's while it loads. */
export function activeProfileRules(state: Pick<DesktopState, "catalog" | "profiles" | "request">): DataManifestDto["rules"] | undefined {
  return state.catalog?.dataManifest.rules
    ?? state.profiles.find((entry) => entry.profile.id === state.request.profileId)?.rules;
}

const QUERY_STORAGE_PREFIX = "tarnisheds-arsenal.query.v1.";
const queryStorageKey = (profileId: string) => `${QUERY_STORAGE_PREFIX}${profileId}`;

// A profile's saved query, checked like an imported preset request. A query that fails the
// checks, or names another profile, is removed and reported, never carried across profiles.
function readStoredQuery(profileId: string): { query: ProfileQuery | null; discarded: boolean } {
  let raw: string | null;
  try {
    raw = localStorage.getItem(queryStorageKey(profileId));
  } catch {
    return { query: null, discarded: false };
  }
  if (raw === null) return { query: null, discarded: false };
  try {
    const value: unknown = JSON.parse(raw);
    if (!isRecord(value) || value.version !== 1 || typeof value.lockedStatMode !== "boolean") throw new Error();
    const parsed = parseStoredRequest(value.request, profileId);
    if (!parsed.ok) throw new Error();
    // Vanilla's classes are known before its catalog loads; a mod's own class is checked
    // against its catalog when that loads.
    if (profileId === "vanilla" && !knownWithoutCatalog(parsed.request.className)) throw new Error();
    return { query: { request: parsed.request, lockedStatMode: value.lockedStatMode }, discarded: false };
  } catch {
    try { localStorage.removeItem(queryStorageKey(profileId)); } catch { /* The next save replaces it. */ }
    return { query: null, discarded: true };
  }
}

// The crash screen promises a fresh workspace, and a saved query may be what broke it.
export function clearSavedQueries() {
  try {
    const keys = Array.from({ length: localStorage.length }, (_, index) => localStorage.key(index));
    for (const key of keys) if (key?.startsWith(QUERY_STORAGE_PREFIX)) localStorage.removeItem(key);
  } catch {
    // Storage is unavailable, so nothing saved can be restored either.
  }
}

// Saves the shown profile's query as it changes, until the returned function is called. Only a
// loaded profile's query is written, so a switch in progress never overwrites another one.
export function persistProfileQueries(): () => void {
  return useDesktopStore.subscribe((state, previous) => {
    if (state.catalogStatus !== "ready" || state.catalog?.dataManifest.profile.id !== state.request.profileId) return;
    if (state.request === previous.request && state.lockedStatMode === previous.lockedStatMode && previous.catalogStatus === "ready") return;
    try {
      localStorage.setItem(queryStorageKey(state.request.profileId),
        JSON.stringify({ version: 1, request: state.request, lockedStatMode: state.lockedStatMode }));
    } catch {
      // Persistence is optional; the query stays in memory for this session.
    }
  });
}

const defaultCompareControls: CompareControls = {
  filters: { version: 1, entries: [] },
  weaponName: null,
  aowName: null,
  matchSelectedAow: true,
  includeSmithing: true,
  includeSomber: true,
};

function invalidateAllJobs(state: DesktopState) {
  return {
    isSearching: false,
    searchGeneration: state.searchGeneration + 1,
    activeSearchSignature: null,
    activeJobId: null,
    progress: null,
    ...invalidateAnalysisJobs(state),
  };
}

function invalidateAnalysisJobs(state: DesktopState) {
  return {
    restoredCompareTarget: null,
    ...invalidatePathJob(state),
    ...invalidateAffinityJob(state),
  };
}

// Invalidating a job also discards its results: they belong to the inputs it ran on.
function invalidatePathJob(state: DesktopState) {
  return {
    isPathBusy: false,
    pathGeneration: state.pathGeneration + 1,
    activePathSignature: null,
    activePathJobId: null,
    pathProgress: null,
    paths: [],
    pathSignature: null,
    pathTraceRequested: false,
  };
}

function invalidateAffinityJob(state: DesktopState) {
  return {
    isAffinityBusy: false,
    affinityGeneration: state.affinityGeneration + 1,
    activeAffinitySignature: null,
    activeAffinityJobId: null,
    affinityProgress: null,
    affinityPayload: null,
    affinitySignature: null,
  };
}

export const useDesktopStore = create<DesktopState>()((set, get) => ({
  activeWorkspace: "rankings",
  profiles: [],
  catalog: null,
  catalogStatus: "loading",
  catalogError: null,
  notices: [],
  error: null,
  setWorkspace: (activeWorkspace) => set((state) => ({
    activeWorkspace: activeWorkspace !== "rankings" && usesFixedStats(state.catalog, state.request.className)
      ? "rankings" : activeWorkspace,
    mobileInspectorOpen: false,
  })),
  setProfiles: (profiles) => set({ profiles }),
  beginProfileSwitch: (profileId) =>
    set((state) => {
      const rules = state.profiles.find((entry) => entry.profile.id === profileId)?.rules;
      // Profiles never share data: each profile keeps its own query and gets it back on return,
      // and only handling settings reach a first visit. Results are not kept: they rerun on demand.
      const switching = state.catalog !== null && state.request.profileId !== profileId;
      const profileQueries = switching
        ? { ...state.profileQueries, [state.request.profileId]: { request: state.request, lockedStatMode: state.lockedStatMode } }
        : state.profileQueries;
      // A failed load leaves no catalog; the profile it was left for still gets its query back.
      // Loading the profile already shown is a retry, which keeps the query being edited, unless
      // nothing was edited yet (startup), when the profile's saved query comes back.
      const sameProfile = state.request.profileId === profileId;
      const keepEdited = sameProfile && state.request !== defaultRequest;
      const stored = keepEdited || profileQueries[profileId] ? { query: null, discarded: false } : readStoredQuery(profileId);
      const remembered = keepEdited ? undefined : profileQueries[profileId] ?? stored.query ?? undefined;
      const profileName = (id: string) => state.profiles.find((entry) => entry.profile.id === id)?.profile.displayName ?? id;
      // A profile with no query of its own starts from the default query, keeping only the
      // handling settings of the query being left, under the profile's own upgrade caps. A
      // remembered or edited query gets the profile's rules from setCatalog's restore, which
      // says what they changed.
      const request = remembered ? remembered.request
        : keepEdited ? state.request
          : applyProfileRules({ ...defaultRequest, profileId, ...carriedHandling(state.request) }, rules, true);
      return ({
      ...invalidateAllJobs(state),
      activeWorkspace: "rankings",
      catalog: null,
      catalogStatus: "loading",
      catalogError: null,
      profileQueries,
      lockedStatMode: remembered?.lockedStatMode ?? (sameProfile && state.lockedStatMode),
      loadoutSelectionRevision: state.loadoutSelectionRevision + 1,
      request,
      startingQuery: remembered || keepEdited ? null : request,
      rows: [],
      rowsObjective: null,
      rowsSetups: null,
      rowsSignature: null,
      rankBaseline: null,
      resultsStale: false,
      searchWaitingForExport: false,
      selected: null,
      compareTarget: null,
      compareBench: [],
      selectedFingerprint: null,
      mobileInspectorOpen: false,
      compareControls: { ...defaultCompareControls },
      notices: [
        ...(switching || remembered ? [{
          scope: "global" as const,
          tone: "info" as const,
          clearsOnSearch: true,
          message: remembered
            ? `Restored your query for ${profileName(profileId)}. Search to rank it again.`
            : `Your query for ${profileName(state.request.profileId)} is kept for when you switch back.`,
        }] : []),
        ...(stored.discarded ? [{
          scope: "global" as const,
          tone: "warning" as const,
          message: `Your saved query for ${profileName(profileId)} could not be read and was discarded.`,
        }] : []),
      ],
      error: null,
      });
    }),
  setCatalogLoading: () => set({ catalogStatus: "loading", catalogError: null }),
  setCatalog: (catalog) => {
    const restoredComparisons = readCompareBench(catalog);
    const recomputing: Notice = { scope: "global", tone: "info", message: "Recomputing your pinned comparison builds on current game data..." };
    set((state) => {
      const current = { ...state.request, profileId: catalog.dataManifest.profile.id };
      // A query restored from storage or memory may name things this data no longer has; a
      // profile's first query only needs the profile's default class.
      const { request, repairs } = state.request === state.startingQuery
        ? { request: startingRequest(current, catalog), repairs: [] }
        : restoreSessionQuery(current, catalog);
      const reconciled: Notice[] = repairs.length ? [{ scope: "global", tone: "info", clearsOnSearch: true,
        message: `Your saved query was adjusted to the current game data: ${repairSummary(repairs)}.` }] : [];
      return {
        catalog,
        catalogStatus: "ready",
        catalogError: null,
        loadoutSelectionRevision: state.loadoutSelectionRevision + 1,
        request,
        startingQuery: null,
        compareBench: restoredComparisons.rows,
        notices: [...state.notices, ...reconciled, ...restoredComparisons.notices,
          ...(restoredComparisons.staleRows.length ? [recomputing] : [])],
      };
    });
    if (restoredComparisons.staleRows.length) void recomputeStoredPins(catalog, restoredComparisons.staleRows, recomputing);
  },
  setCatalogFailure: (catalogError) => set({ catalogStatus: "error", catalogError }),
  pushNotice: (notice) =>
    set((state) => ({
      notices: [...state.notices.filter((entry) => entry.scope !== notice.scope), notice],
    })),
  dismissNotice: (notice) =>
    set((state) => ({ notices: state.notices.filter((entry) => entry !== notice) })),
  setError: (error) => set({ error }),
  request: defaultRequest,
  profileQueries: {},
  startingQuery: null,
  loadoutSelectionRevision: 0,
  lockedStatMode: false,
  pathHorizon: 40,
  pathMode: "no_respec",
  pathsMode: "no_respec",
  stanceColumn: null,
  affinityHorizon: 40,
  patchRequest: (patch) =>
    set((state) => ({
      ...invalidateAllJobs(state),
      // Re-selecting Automatic replaces pending defaults even when its value is already null.
      loadoutSelectionRevision: state.loadoutSelectionRevision + Number(
        ["weaponName", "affinity", "aowName", "weaponTypeKey", "somberFilter", "filters"]
          .some(key => Object.hasOwn(patch, key)),
      ),
      request: applyProfileRules(
        { ...state.request, ...patch, profileId: state.request.profileId },
        state.catalog?.dataManifest.rules,
      ),
      compareTarget: null,
      resultsStale: state.rows.length > 0,
      notices: state.notices.filter((notice) => notice.scope !== "rankings"),
    })),
  applyClass: (className) =>
    set((state) => {
      // Custom stats keeps the entered stats; its level is their total.
      if (className === CUSTOM_STATS_CLASS) {
        return {
          ...invalidateAllJobs(state),
          request: { ...state.request, className, characterLevel: currentStatTotal(state.request) },
          compareTarget: null,
          resultsStale: state.rows.length > 0,
        };
      }
      // Entered stats are kept, raised to the new class's base where below it; Reset stats
      // returns them to the base values.
      const meta = classMeta(state.catalog, className);
      const request = { ...state.request, className, ...classSwitchStats(meta, state.request) };
      return {
        ...invalidateAllJobs(state),
        request: { ...request, characterLevel: meta.baseLevel + currentStatTotal(request) - meta.baseTotal },
        compareTarget: null,
        resultsStale: state.rows.length > 0,
      };
    }),
  setPathHorizon: (pathHorizon) =>
    set((state) => ({
      ...invalidatePathJob(state),
      pathHorizon,
    })),
  pathTraceRequested: false,
  requestPathTrace: (pathHorizon) =>
    set((state) => ({
      ...invalidatePathJob(state),
      pathHorizon,
      pathTraceRequested: true,
    })),
  consumePathTraceRequest: () => {
    const requested = get().pathTraceRequested;
    if (requested) set({ pathTraceRequested: false });
    return requested;
  },
  // The shown plan stays, labelled as a previous run, until a plan in the new mode replaces it.
  setPathMode: (pathMode) =>
    set((state) => ({
      ...invalidatePathJob(state),
      paths: state.paths,
      pathSignature: state.pathSignature,
      pathMode,
    })),
  setStanceColumn: (stanceColumn) => set({ stanceColumn }),
  setAffinityHorizon: (affinityHorizon) =>
    set((state) => ({
      ...invalidateAffinityJob(state),
      affinityHorizon,
    })),
  setLockedStatMode: (lockedStatMode) =>
    set((state) => ({
      ...invalidateAllJobs(state),
      lockedStatMode,
      resultsStale: state.rows.length > 0,
      compareTarget: null,
    })),
  // Pins STR to ARC only: the weapon, skill, upgrade and filters stay as the query had them.
  useRowAsLocks: (row) =>
    set((state) => ({
      ...invalidateAllJobs(state),
      request: { ...state.request, ...statLocksAt(row.stats) },
      lockedStatMode: true,
      compareTarget: null,
      selectedFingerprint: rowFingerprint(row),
      resultsStale: state.rows.length > 0,
      notices: [
        ...state.notices.filter((notice) => notice.scope !== "rankings"),
        { scope: "rankings", tone: "info", message: `Exact stats set to ${row.weaponName}'s ${statLine(row.stats)}. Use Clear exact stats beside the stats to search freely again.` },
      ],
    })),
  // A chosen trade-off point is one exact build: its loadout, upgrade and STR to ARC.
  applyExactBuild: (row) =>
    set((state) => ({
      ...invalidateAllJobs(state),
      loadoutSelectionRevision: state.loadoutSelectionRevision + 1,
      request: {
        ...state.request,
        weaponName: row.weaponName,
        affinity: row.affinity,
        aowName: row.aowName,
        weaponTypeKey: null,
        filters: { version: 1, entries: [] },
        somberFilter: "all",
        ...upgradeCapPatch(state.catalog?.dataManifest.rules.separateUpgradeCaps ?? true, row.isSomber, row.upgrade),
        exactUpgrade: true,
        ...statLocksAt(row.stats),
        // The point was chosen from the trade-offs, which ignore the search requirements; keeping
        // them could leave the exact build with no result.
        requirements: undefined,
      },
      lockedStatMode: true,
      compareTarget: null,
      selectedFingerprint: rowFingerprint(row),
      resultsStale: state.rows.length > 0,
      notices: [
        ...state.notices.filter((notice) => notice.scope !== "rankings"),
        { scope: "rankings", tone: "info", message: `Searching ${row.weaponName} +${row.upgrade} at exactly ${statLine(row.stats)}${requirementsAreEmpty(state.request.requirements) ? "" : ", without your build requirements"}. Use Clear exact stats beside the stats to search freely again.` },
      ],
    })),
  loadBuildPreset: async (preset, signal) => {
    const state = get();
    const catalog = state.catalog;
    if (!catalog) throw new Error("Current catalog metadata is unavailable. Wait for game data before loading a saved build.");
    if (preset.profileId !== state.request.profileId) throw new Error(`Switch to ${preset.profileId} before loading this build.`);
    const restored = restoreSavedRequest(preset.request, catalog);
    if (restored.ok === false) throw new Error(restored.message);
    const { request, repairs } = restored;
    if (signal?.aborted) return null;
    const repaired: Notice[] = repairs.length ? [{ scope: "global", tone: "warning",
      message: `The saved inputs were adjusted to the current game data: ${repairSummary(repairs)}. The saved record is unchanged.` }] : [];
    // Rows saved on other game data are recalculated like current ones; old numbers are never shown.
    const stale = preset.dataVersion !== catalogVersion(catalog);
    const candidate = { ...preset, request };
    // A build saved without pins leaves the current pins alone; one with pins replaces them.
    const keepPins = candidate.compareBench.length === 0;
    if (!keepPins) storedPinRecompute?.abort();
    const controller = new AbortController();
    const abort = () => controller.abort();
    signal?.addEventListener("abort", abort, { once: true });
    const verificationNotice: Notice = { scope: "global", tone: "info", message: `Verifying saved build ${preset.name}...` };
    set({
      ...invalidateAllJobs(state),
      loadoutSelectionRevision: state.loadoutSelectionRevision + 1,
      request,
      lockedStatMode: hasCombatStatLocks(request), rows: [], rowsObjective: null, rowsSetups: null, rowsSignature: null, rankBaseline: null, resultsStale: false,
      selected: null, compareTarget: null, restoredCompareTarget: null,
      compareControls: { ...defaultCompareControls }, compareBench: keepPins ? state.compareBench : [], selectedFingerprint: null,
      error: null,
      notices: [verificationNotice, ...repaired],
    });
    const context = get();
    const isCurrent = () => {
      const latest = get();
      return !controller.signal.aborted && latest.catalog === catalog && latest.request === context.request
        // Kept pins are not this load's to publish, so their background recalculation may replace them.
        && latest.searchGeneration === context.searchGeneration && (keepPins || latest.compareBench === context.compareBench)
        // Switching tabs leaves the loaded inputs as they are, so it does not stop the verification.
        && latest.selectedFingerprint === context.selectedFingerprint && latest.compareControls === context.compareControls;
    };
    const stop = useDesktopStore.subscribe(() => { if (!isCurrent()) controller.abort(); });
    try {
      const verified = await verifyPresetResults(candidate, catalog, controller.signal);
      if (!isCurrent()) return null;
      stop();
      const replacedPins = keepPins || !state.compareBench.length ? ""
        : ` Its pinned builds replaced the ${state.compareBench.length} you had pinned.`;
      const persistenceNotices = keepPins ? [] : writeCompareBench(catalog, verified.compareBench);
      // The verified build answers the loaded inputs, so a stopped search on them keeps it current.
      const loaded = get();
      set({ rows: verified.selectedBuild ? [verified.selectedBuild] : [], selected: verified.selectedBuild,
        rowsSignature: stableSignature(buildOptimizeRequest(catalog, loaded.request, loaded.lockedStatMode)),
        compareTarget: verified.compareTarget, restoredCompareTarget: verified.compareTarget,
        ...(keepPins ? {} : { compareBench: verified.compareBench }), selectedFingerprint: rowFingerprint(verified.selectedBuild),
        notices: [{ scope: "global", tone: "success", clearsOnSearch: true,
          message: stale ? `Loaded ${preset.name}; results recomputed on current game data (saved on ${preset.dataVersion}).${replacedPins}`
            : `Loaded ${preset.name}; saved results verified on current data.${replacedPins}` }, ...repaired, ...persistenceNotices] });
      return verified;
    } catch (error) {
      if (isCurrent()) {
        controller.abort();
        set({ notices: [{ scope: "global", tone: "warning", message: "Saved results could not be verified. Inputs are loaded; the original saved record is unchanged." }, ...repaired] });
        throw error;
      }
      return null;
    } finally {
      stop();
      signal?.removeEventListener("abort", abort);
      if (get().notices.includes(verificationNotice)) {
        set(current => ({ notices: current.notices.filter(notice => notice !== verificationNotice) }));
      }
    }
  },
  isExporting: false,
  setExporting: (isExporting) => set({ isExporting }),
  searchWaitingForExport: false,
  setSearchWaitingForExport: (searchWaitingForExport) => set({ searchWaitingForExport }),
  rows: [],
  rowsObjective: null,
  rowsSetups: null,
  rowsSignature: null,
  rankBaseline: null,
  resultsStale: false,
  selected: null,
  selectedFingerprint: null,
  mobileInspectorOpen: false,
  setMobileInspectorOpen: (mobileInspectorOpen) => set({ mobileInspectorOpen }),
  isSearching: false,
  searchGeneration: 0,
  activeSearchSignature: null,
  activeJobId: null,
  progress: null,
  setRows: (rows, setups) =>
    set((state) => {
      const selected =
        rows.find((row) => rowFingerprint(row) === state.selectedFingerprint) ??
        rows[0] ??
        null;
      return {
        rows,
        rowsObjective: state.request.objective,
        rowsSetups: setups,
        rowsSignature: state.activeSearchSignature,
        rankBaseline: state.rows.length && state.rowsObjective ? { objective: state.rowsObjective, rows: state.rows } : null,
        resultsStale: false,
        selected,
        selectedFingerprint: rowFingerprint(selected),
      };
    }),
  selectRow: (selected) =>
    set((state) => {
      const selectedFingerprint = rowFingerprint(selected);
      if (selectedFingerprint === state.selectedFingerprint) return { selected };
      return {
        ...invalidateAnalysisJobs(state),
        compareTarget: null,
        selected,
        selectedFingerprint,
      };
    }),
  setSearching: (isSearching) => set({ isSearching }),
  recheckResultsStale: (signature) =>
    set((state) => ({ resultsStale: state.rows.length > 0 && state.rowsSignature !== signature })),
  beginSearch: (activeSearchSignature) => {
    let generation = 0;
    set((state) => {
      generation = state.searchGeneration + 1;
      return {
        ...invalidateAnalysisJobs(state),
        compareTarget: null,
        isSearching: true,
        resultsStale: state.rows.length > 0,
        notices: state.notices.filter((notice) => !notice.clearsOnSearch),
        searchGeneration: generation,
        activeSearchSignature,
        activeJobId: null,
        progress: null,
      };
    });
    return generation;
  },
  setActiveJobId: (activeJobId) => set({ activeJobId }),
  setProgress: (progress) => set({ progress }),
  compareTarget: null,
  // A saved comparison remains an input while Compare refreshes its analysis.
  restoredCompareTarget: null,
  compareBench: [],
  compareControls: { ...defaultCompareControls },
  // Paths key on the target's content, so re-resolving the same target keeps their run.
  setCompareTarget: (compareTarget) =>
    set((state) => stableSignature(compareTarget) === stableSignature(state.compareTarget) ? state : {
      ...invalidatePathJob(state),
      compareTarget,
    }),
  toggleCompareBench: (row) =>
    set((state) => {
      const fingerprint = rowFingerprint(row);
      const exists = state.compareBench.some((entry) => rowFingerprint(entry) === fingerprint);
      if (!exists && state.compareBench.length >= MAX_COMPARE_PINS) {
        return { notices: [...state.notices, {
          scope: "global", tone: "warning", message: `Compare holds ${MAX_COMPARE_PINS} pinned builds. Unpin one before pinning another.`,
        }] };
      }
      const compareBench = exists
        ? state.compareBench.filter((entry) => rowFingerprint(entry) !== fingerprint)
        : [...state.compareBench, row];
      const notices = [...state.notices, ...writeCompareBench(state.catalog, compareBench)];
      return {
        ...invalidatePathJob(state),
        compareBench,
        notices,
        compareTarget: null,
        restoredCompareTarget: null,
        ...(exists ? {} : { compareControls: { ...defaultCompareControls } }),
      };
    }),
  clearCompareBench: () =>
    set((state) => {
      storedPinRecompute?.abort();
      const notices = [...state.notices, ...writeCompareBench(state.catalog, [])];
      return {
        ...invalidatePathJob(state),
        notices,
        compareBench: [],
        compareTarget: null,
        restoredCompareTarget: null,
      };
    }),
  patchCompareControls: (patch) =>
    set((state) => {
      const compareControls = { ...state.compareControls, ...patch };
      return {
        ...invalidatePathJob(state),
        compareControls,
        compareTarget: null,
        restoredCompareTarget: null,
      };
    }),
  isPathBusy: false,
  pathGeneration: 0,
  activePathSignature: null,
  activePathJobId: null,
  pathProgress: null,
  pathSignature: null,
  paths: [],
  beginPath: (activePathSignature) => {
    let generation = 0;
    set((state) => {
      generation = state.pathGeneration + 1;
      return {
        isPathBusy: true,
        error: null,
        notices: state.notices.filter((notice) => notice.scope !== "paths"),
        pathGeneration: generation,
        activePathSignature,
        activePathJobId: null,
        pathProgress: null,
      };
    });
    return generation;
  },
  setActivePathJobId: (activePathJobId) => set({ activePathJobId }),
  setPathProgress: (pathProgress) => set({ pathProgress }),
  setPaths: (paths, pathSignature) => set((state) => ({ paths, pathSignature, pathsMode: state.pathMode })),
  isAffinityBusy: false,
  affinityGeneration: 0,
  activeAffinitySignature: null,
  activeAffinityJobId: null,
  affinityProgress: null,
  affinitySignature: null,
  affinityPayload: null,
  beginAffinity: (activeAffinitySignature) => {
    let generation = 0;
    set((state) => {
      generation = state.affinityGeneration + 1;
      return {
        isAffinityBusy: true,
        error: null,
        notices: state.notices.filter((notice) => notice.scope !== "affinity_watch"),
        affinityGeneration: generation,
        activeAffinitySignature,
        activeAffinityJobId: null,
        affinityProgress: null,
      };
    });
    return generation;
  },
  setActiveAffinityJobId: (activeAffinityJobId) => set({ activeAffinityJobId }),
  setAffinityProgress: (affinityProgress) => set({ affinityProgress }),
  setAffinityPayload: (affinityPayload, affinitySignature) =>
    set({ affinityPayload, affinitySignature }),
}));

// Pins stored with other game data are recalculated with their exact equipment, upgrade and
// stats before they are shown. Stored pins carry no query, so the current one supplies class,
// two-handing, blessing and DLC scaling. A catalog change discards the result; pins changed
// meanwhile are kept first and the recalculated ones are appended. Clearing pins or loading a
// saved build that brings its own pins replaces them, so either one cancels the merge.
let storedPinRecompute: AbortController | null = null;
async function recomputeStoredPins(catalog: CatalogDto, staleRows: SolvedBuildDto[], recomputing: Notice) {
  const context = useDesktopStore.getState();
  const controller = new AbortController();
  storedPinRecompute?.abort();
  storedPinRecompute = controller;
  const isCurrent = () => !controller.signal.aborted && useDesktopStore.getState().catalog === catalog;
  const stop = useDesktopStore.subscribe(() => { if (!isCurrent()) controller.abort(); });
  const preset: BuildPreset = { version: 2, id: "", name: "", profileId: catalog.dataManifest.profile.id, request: context.request,
    selectedBuild: null, compareTarget: null, compareBench: [], dataVersion: catalogVersion(catalog), createdAt: "", updatedAt: "" };
  try {
    const rows: SolvedBuildDto[] = [];
    for (const row of staleRows) {
      try {
        rows.push(...(await verifyPresetResults({ ...preset, compareBench: [row] }, catalog, controller.signal)).compareBench);
      } catch {
        if (!isCurrent()) return;
      }
    }
    if (!isCurrent()) return;
    const dropped = staleRows.length - rows.length;
    useDesktopStore.setState((state) => {
      const known = new Set(state.compareBench.map(rowFingerprint));
      const restored = rows.filter((row) => !known.has(rowFingerprint(row)) && known.add(rowFingerprint(row)));
      const compareBench = [...state.compareBench, ...restored].slice(0, MAX_COMPARE_PINS);
      const cut = state.compareBench.length + restored.length - compareBench.length;
      const verb = (count: number) => count === 1 ? "was" : "were";
      const message = "Recomputed your pinned comparison builds on current game data using your current class, two-handing,"
        + " blessing and DLC scaling settings."
        + (dropped ? ` ${dropped} could not be recomputed and ${verb(dropped)} removed.` : "")
        + (cut ? ` ${cut} did not fit the ${MAX_COMPARE_PINS}-pin limit and ${verb(cut)} not restored.` : "");
      return {
        // Compare re-derives its summary target from the new pins; a target restored with a saved build stays.
        ...(compareBench.length > state.compareBench.length && state.compareTarget !== state.restoredCompareTarget
          ? { ...invalidatePathJob(state), compareTarget: state.restoredCompareTarget } : {}),
        compareBench,
        notices: [...state.notices.filter((notice) => notice !== recomputing),
          { scope: "global", tone: dropped || cut ? "warning" : "success", message }, ...writeCompareBench(catalog, compareBench)],
      };
    });
  } finally {
    stop();
    if (storedPinRecompute === controller) storedPinRecompute = null;
    if (useDesktopStore.getState().notices.includes(recomputing)) {
      useDesktopStore.setState((state) => ({ notices: state.notices.filter((notice) => notice !== recomputing) }));
    }
  }
}
