import { beforeEach, describe, expect, it, vi } from "vitest";

import { activeProfileRules, defaultRequest, persistProfileQueries, useDesktopStore } from "./state";
import { applyProfileRules, buildOptimizeRequest, stableSignature } from "./session";
import { parsePresetText } from "./presets";
import { api } from "./api";
import { STARTING_CLASS_METADATA } from "./session";
import { statLine, statLocksAt } from "./combat-stats";
import { solvedBuild } from "./test-fixtures";
import type { CatalogDto, SolvedBuildDto } from "./types";

it.each(["paths", "affinity_watch"] as const)("starting %s clears its previous outcome without hiding other notices", (scope) => {
  useDesktopStore.setState({
    error: "Previous analysis failed",
    notices: [
      { scope, tone: "warning", message: "Previous analysis stopped" },
      { scope: "global", tone: "warning", message: "Saved rows were discarded" },
    ],
  });
  const state = useDesktopStore.getState();
  if (scope === "paths") state.beginPath("new-path");
  else state.beginAffinity("new-affinity");
  expect(useDesktopStore.getState().error).toBeNull();
  expect(useDesktopStore.getState().notices).toEqual([
    { scope: "global", tone: "warning", message: "Saved rows were discarded" },
  ]);
});

const row = solvedBuild();

const routeRow: SolvedBuildDto = {
  ...row,
  weaponTypeName: "Katana",
  requirements: { strStat: 11, dex: 15, intStat: 0, fai: 0, arc: 0 },
  effectiveScaling: { str: 0.2, dex: 1.4, int: 0, fai: 0, arc: 0 },
  aowRoute: {
    routeId: "light", routeLabel: "Light", routePriority: 0, buffActivationActionId: null,
    actions: [{
      actionId: "attack", actionOrder: 0, staminaCost: 10,
      hits: [{
        sheetRow: 1, hitOrder: 0, rawName: "Unsheathe", damage: row.ar, poiseDamage: 10,
        statusBuildup: { bleed: 45, frost: 0, poison: 0, scarletRot: 0, sleep: 0, madness: 0, death: 0 },
        physicalAttackAttribute: "Slash", buffActive: false, warnings: [],
        effects: [{
          effectId: 1, effectName: "Attack", role: "damage", activationTiming: "hit",
          isSupported: true, reason: "", attackPower: row.ar,
          statusBuildup: { bleed: 0, frost: 0, poison: 0, scarletRot: 0, sleep: 0, madness: 0, death: 0 },
        }],
      }],
    }],
    firstHitDamage: 300, totalDamage: row.ar, totalPoiseDamage: 10,
    totalStatusBuildup: { bleed: 45, frost: 0, poison: 0, scarletRot: 0, sleep: 0, madness: 0, death: 0 },
    totalStaminaCost: 10,
  },
};

const settingsNotice = "Recomputed your pinned comparison builds on current game data using your current class, two-handing,"
  + " blessing and DLC scaling settings.";

function restoreCompareRows(rows: unknown[], profile = catalog("vanilla")) {
  const payload = JSON.stringify({
    version: 1, datasetVersion: profile.dataManifest.datasetVersion,
    schemaVersion: profile.dataManifest.schemaVersion, modelVersion: profile.dataManifest.modelVersion, rows,
  });
  vi.stubGlobal("localStorage", { getItem: () => payload });
  try {
    useDesktopStore.setState({ compareBench: [], notices: [] });
    useDesktopStore.getState().setCatalog(profile);
    return useDesktopStore.getState();
  } finally {
    vi.unstubAllGlobals();
  }
}

describe("desktop result lifecycle", () => {
  beforeEach(() => {
    useDesktopStore.setState({
      catalog: null,
      catalogStatus: "loading",
      catalogError: null,
      request: { ...defaultRequest },
      rows: [],
      resultsStale: false,
      selected: null,
      compareTarget: null,
      restoredCompareTarget: null,
      selectedFingerprint: null,
      paths: [],
      pathSignature: null,
      affinityPayload: null,
      affinitySignature: null,
      notices: [],
      isSearching: false,
    });
  });

  it("retains previous rows and labels them stale when result inputs change", () => {
    const state = useDesktopStore.getState();
    state.setRows([row], 1);
    state.setCompareTarget(row);
    state.patchRequest({ objective: "max_physical_ar" });

    const changed = useDesktopStore.getState();
    expect(changed.rows).toEqual([row]);
    expect(changed.selected).toEqual(row);
    expect(changed.compareTarget).toBeNull();
    expect(changed.resultsStale).toBe(true);
  });

  it("keeps a Paths run when the comparison target is set to the same build", () => {
    useDesktopStore.getState().setCompareTarget(row);
    useDesktopStore.setState({ isPathBusy: true, activePathJobId: "running" });
    const before = useDesktopStore.getState();
    before.setCompareTarget({ ...row });
    expect(useDesktopStore.getState()).toBe(before);
    before.setCompareTarget({ ...row, upgrade: row.upgrade - 1 });
    expect(useDesktopStore.getState()).toMatchObject({ isPathBusy: false, activePathJobId: null, pathGeneration: before.pathGeneration + 1 });
  });

  it("marks replacement rows current after a successful search", () => {
    const state = useDesktopStore.getState();
    state.setRows([row], 1);
    state.patchRequest({ twoHanding: true });
    expect(useDesktopStore.getState().resultsStale).toBe(true);

    useDesktopStore.getState().setRows([{ ...row, score: 510 }], 42);
    expect(useDesktopStore.getState()).toMatchObject({ resultsStale: false, rowsSetups: 42 });
  });

  it("keeps saved comparisons and analysis ownership until the selected build changes", () => {
    const state = useDesktopStore.getState();
    state.setRows([row], 1);
    const target = { ...row, affinity: "Standard" };
    useDesktopStore.setState({ compareTarget: target, restoredCompareTarget: target });
    state.beginPath("saved-path");
    state.setActivePathJobId("path-job");
    const before = useDesktopStore.getState();

    state.selectRow({ ...row });
    expect(useDesktopStore.getState()).toMatchObject({
      restoredCompareTarget: target, pathGeneration: before.pathGeneration,
      activePathJobId: "path-job", isPathBusy: true,
    });

    state.selectRow({ ...row, stats: { ...row.stats, dex: row.stats.dex + 1 } });
    const changed = useDesktopStore.getState();
    expect(changed.restoredCompareTarget).toBeNull();
    expect(changed.pathGeneration).toBeGreaterThan(before.pathGeneration);
    expect(changed.activePathJobId).toBeNull();
    expect(changed.isPathBusy).toBe(false);
  });

  it("drops the comparison target when a different build is selected and keeps it for the same build", () => {
    const state = useDesktopStore.getState();
    state.setRows([row], 1);
    const rival = { ...row, affinity: "Standard" };
    state.setCompareTarget(rival);

    state.selectRow({ ...row });
    expect(useDesktopStore.getState().compareTarget).toEqual(rival);

    state.selectRow({ ...row, stats: { ...row.stats, dex: row.stats.dex + 1 } });
    expect(useDesktopStore.getState().compareTarget).toBeNull();
  });

  it("hands a requested path trace to Paths once, at the requested horizon", () => {
    const state = useDesktopStore.getState();
    state.setRows([row], 1);
    state.beginPath("old-path");
    state.setPaths([{ title: "Selected", solved: row, steps: [] }], "old-path");

    state.requestPathTrace(12);
    expect(useDesktopStore.getState()).toMatchObject({ pathHorizon: 12, isPathBusy: false, paths: [], pathSignature: null });

    expect(useDesktopStore.getState().consumePathTraceRequest()).toBe(true);
    expect(useDesktopStore.getState().consumePathTraceRequest()).toBe(false);
  });

  it.each(["committed edit", "replacement search"])("drops an unclaimed path trace request on %s", (action) => {
    const state = useDesktopStore.getState();
    state.setRows([row], 1);
    state.requestPathTrace(12);
    if (action === "committed edit") state.patchRequest({ twoHanding: true });
    else state.beginSearch("replacement");
    expect(useDesktopStore.getState().consumePathTraceRequest()).toBe(false);
  });

  it.each(["committed edit", "replacement search"])("invalidates analysis ownership and retained results on %s", (action) => {
    const state = useDesktopStore.getState();
    state.setRows([row], 1);
    state.setCompareTarget(row);
    state.beginPath("old-path");
    state.setActivePathJobId("path-job");
    state.beginAffinity("old-affinity");
    state.setActiveAffinityJobId("affinity-job");
    state.setPaths([{ title: "Selected", solved: row, steps: [] }], "old-path");
    state.setAffinityPayload({ lines: [], breakpoints: [] }, "old-affinity");
    const before = useDesktopStore.getState();
    if (action === "committed edit") state.patchRequest({ topK: 30 });
    else state.beginSearch("new-search");
    const after = useDesktopStore.getState();
    expect(after.pathGeneration).toBeGreaterThan(before.pathGeneration);
    expect(after.affinityGeneration).toBeGreaterThan(before.affinityGeneration);
    expect(after).toMatchObject({ resultsStale: true, selected: row, compareTarget: null,
      isPathBusy: false, activePathJobId: null, pathSignature: null, paths: [],
      isAffinityBusy: false, activeAffinityJobId: null, affinitySignature: null, affinityPayload: null });
  });

  it.each(["lockDex", "lockInt", "lockFai", "lockArc"] as const)("preserves an imported %s-only lock through hydration and request construction", async (lock) => {
    const preset = parsePresetText(JSON.stringify({
      version: 2, id: "partial-lock", name: "Partial lock", profileId: "vanilla",
      request: { ...defaultRequest, [lock]: 40 }, selectedBuild: null, compareTarget: null, compareBench: [],
      dataVersion: "vanilla:9:dataset:model", createdAt: "2026-01-01T00:00:00.000Z", updatedAt: "2026-01-01T00:00:00.000Z",
    }));
    useDesktopStore.setState({ catalog: catalog("vanilla") });
    await useDesktopStore.getState().loadBuildPreset(preset);
    const loaded = useDesktopStore.getState();
    const outgoing = buildOptimizeRequest(loaded.catalog, loaded.request, loaded.lockedStatMode);
    expect(loaded.lockedStatMode).toBe(true);
    expect(outgoing[lock]).toBe(40);
    expect(outgoing.lockStr).toBeNull();
  });

  it("keeps multi-filters composable and preserves pins for a custom comparison", () => {
    const state = useDesktopStore.getState();
    state.patchRequest({ weaponName: "Uchigatana", affinity: "Keen" });
    state.patchRequest({
      filters: { version: 1, entries: [{ dimension: "weapon_type", id: "weapon-type:katana", mode: "include" }] },
    });
    expect(useDesktopStore.getState().request).toMatchObject({
      weaponTypeKey: null,
      weaponName: "Uchigatana",
      affinity: "Keen",
      aowName: null,
    });

    useDesktopStore.getState().patchRequest({ weaponName: "Uchigatana" });
    expect(useDesktopStore.getState().request.filters.entries).toHaveLength(1);

    useDesktopStore.setState({ selected: row, compareBench: [row] });
    useDesktopStore.getState().patchCompareControls({
      filters: { version: 1, entries: [{ dimension: "weapon_type", id: "weapon-type:katana", mode: "include" }] },
    });
    expect(useDesktopStore.getState().compareBench).toEqual([row]);
    expect(useDesktopStore.getState().selected).toEqual(row);

    useDesktopStore.getState().toggleCompareBench(row);
    expect(useDesktopStore.getState().compareBench).toEqual([]);
    useDesktopStore.getState().toggleCompareBench(row);
    expect(useDesktopStore.getState()).toMatchObject({
      compareBench: [row],
      compareControls: {
        filters: { version: 1, entries: [] },
        weaponName: null,
        aowName: null,
        matchSelectedAow: true,
        includeSmithing: true,
        includeSomber: true,
      },
      selected: row,
    });
  });

  it("refuses a ninth pin with a notice and keeps the first eight", () => {
    useDesktopStore.setState({ catalog: null, compareBench: [], notices: [] });
    const rows = Array.from({ length: 9 }, (_, index) => ({ ...row, weaponId: index + 1 }));
    for (const entry of rows) useDesktopStore.getState().toggleCompareBench(entry);
    expect(useDesktopStore.getState().compareBench).toEqual(rows.slice(0, 8));
    expect(useDesktopStore.getState().notices.at(-1)?.message).toBe("Compare holds 8 pinned builds. Unpin one before pinning another.");
  });

  it("renames a restored Convergence class without resetting its stats", () => {
    const profile = catalog("convergence");
    const base = { vig: 13, mnd: 13, end: 11, strStat: 10, dex: 10, intStat: 13, fai: 13, arc: 8 };
    profile.classes = [{ name: "Stormcaller", baseLevel: 12, baseTotal: 91, baseStats: base }];
    const stats = { ...base, intStat: 40 };
    useDesktopStore.setState({ request: { ...defaultRequest, className: "Storm Caller", characterLevel: 39, ...stats } });
    useDesktopStore.getState().setCatalog(profile);
    expect(useDesktopStore.getState().request).toMatchObject({ className: "Stormcaller", characterLevel: 39, ...stats });
  });

  it("clears restored names and filters the loaded catalog no longer has, with one notice", () => {
    const profile = catalog("vanilla");
    profile.filterDimensions = [{ id: "affinity", label: "Affinity", options: [{ id: "affinity:0", label: "Standard", count: 1 }] }];
    const stale = { ...defaultRequest, weaponName: "Moonveil", affinity: "Bloody", aowName: "Old Skill", weaponTypeKey: "Hammer",
      filters: { version: 1 as const, entries: [
        { dimension: "affinity" as const, id: "affinity:0", mode: "include" as const },
        { dimension: "affinity" as const, id: "affinity:9", mode: "exclude" as const },
        { dimension: "weapon_type" as const, id: "weapon-type:3", mode: "include" as const },
      ] } };
    useDesktopStore.setState({ request: stale, notices: [] });
    useDesktopStore.getState().setCatalog(profile);
    const state = useDesktopStore.getState();
    expect(state.request).toMatchObject({ weaponName: null, affinity: null, aowName: null, weaponTypeKey: null,
      filters: { version: 1, entries: [{ dimension: "affinity", id: "affinity:0", mode: "include" }] } });
    const adjusted = state.notices.filter((notice) => notice.message.startsWith("Your saved query was adjusted"));
    expect(adjusted).toHaveLength(1);
    expect(adjusted[0]).toMatchObject({ tone: "info", message: expect.stringContaining("weapon 'Moonveil' no longer exists") });
    expect(adjusted[0].message).toContain("2 filters no longer exist");
  });

  it("keeps a restored query the loaded catalog still has, without a notice", () => {
    const profile = catalog("vanilla");
    profile.affinityNames = ["Standard"];
    profile.filterDimensions = [{ id: "affinity", label: "Affinity", options: [{ id: "affinity:0", label: "Standard", count: 1 }] }];
    const kept = { ...defaultRequest, weaponName: "Uchigatana", affinity: "Standard", aowName: "Unsheathe", weaponTypeKey: "katana",
      filters: { version: 1 as const, entries: [
        { dimension: "affinity" as const, id: "affinity:0", mode: "include" as const },
        // Coverage filters are not catalog dimensions, but they still filter the search.
        { dimension: "coverage" as const, id: "coverage:aow-damage", mode: "exclude" as const },
      ] } };
    useDesktopStore.setState({ request: kept, notices: [] });
    useDesktopStore.getState().setCatalog(profile);
    expect(useDesktopStore.getState().request).toMatchObject(kept);
    expect(useDesktopStore.getState().notices).toEqual([]);
  });

  it("records recoverable catalog loading failures", () => {
    const state = useDesktopStore.getState();
    state.setCatalogFailure("manifest checksum mismatch");
    expect(useDesktopStore.getState()).toMatchObject({
      catalogStatus: "error",
      catalogError: "manifest checksum mismatch",
    });

    useDesktopStore.getState().setCatalogLoading();
    expect(useDesktopStore.getState()).toMatchObject({
      catalogStatus: "loading",
      catalogError: null,
    });
  });

  it("restores pinned rows directly only for the same profile, schema, dataset and model and recomputes others", async () => {
    const values = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (key: string) => values.get(key) ?? null,
      setItem: (key: string, value: string) => values.set(key, value),
    });
    const recomputed = { ...row, ar: { ...row.ar, total: 501 }, score: 501 };
    const solve = vi.spyOn(api, "solveBuild").mockResolvedValue(recomputed);
    const messages = () => useDesktopStore.getState().notices.map((notice) => notice.message);
    try {
      const profile = catalog("vanilla");
      useDesktopStore.setState({ compareBench: [] });
      useDesktopStore.getState().setCatalog(profile);
      useDesktopStore.getState().toggleCompareBench(row);
      useDesktopStore.getState().setCatalog(structuredClone(profile));
      expect(useDesktopStore.getState().compareBench).toEqual([row]);
      expect(solve).not.toHaveBeenCalled();
      for (const change of [{ schemaVersion: 5 }, { datasetVersion: "next" }, { modelVersion: "next" }]) {
        useDesktopStore.setState({ notices: [] });
        const next = { ...profile, dataManifest: { ...profile.dataManifest, ...change } };
        useDesktopStore.getState().setCatalog(next);
        // Saved numbers are never shown while the pins are recalculated.
        expect(useDesktopStore.getState().compareBench).toEqual([]);
        expect(messages()).toEqual(["Recomputing your pinned comparison builds on current game data..."]);
        await vi.waitFor(() => expect(useDesktopStore.getState().compareBench).toEqual([recomputed]));
        expect(messages()).toEqual([settingsNotice]);
        expect(JSON.parse(values.get("tarnisheds-arsenal.compareBench.v1.vanilla")!)).toMatchObject({
          schemaVersion: next.dataManifest.schemaVersion, datasetVersion: next.dataManifest.datasetVersion,
          modelVersion: next.dataManifest.modelVersion, rows: [recomputed],
        });
      }
      expect(solve).toHaveBeenLastCalledWith(expect.objectContaining({ exactUpgrade: true, lockDex: 40, standardMaxUpgrade: 25 }),
        row.weaponName, row.affinity, row.aowName, expect.any(AbortSignal));
      useDesktopStore.getState().setCatalog(catalog("convergence"));
      expect(useDesktopStore.getState().compareBench).toEqual([]);
      // A pin the current data cannot recalculate is dropped; the others are kept.
      values.set("tarnisheds-arsenal.compareBench.v1.vanilla", JSON.stringify({
        version: 1, datasetVersion: profile.dataManifest.datasetVersion, rows: [row, { ...row, weaponName: "Removed" }],
      }));
      solve.mockImplementation(async (_base, weaponName) => weaponName === "Removed" ? null : recomputed);
      useDesktopStore.setState({ notices: [] });
      useDesktopStore.getState().setCatalog(profile);
      expect(useDesktopStore.getState().compareBench).toEqual([]);
      await vi.waitFor(() => expect(useDesktopStore.getState().compareBench).toEqual([recomputed]));
      expect(messages()).toEqual([`${settingsNotice} 1 could not be recomputed and was removed.`]);
      expect(JSON.parse(values.get("tarnisheds-arsenal.compareBench.v1.vanilla")!).rows).toEqual([recomputed]);
    } finally {
      solve.mockRestore();
      vi.unstubAllGlobals();
    }
  });

  it("merges recalculated stored pins after pins changed meanwhile, within the pin limit", async () => {
    const values = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (key: string) => values.get(key) ?? null,
      setItem: (key: string, value: string) => values.set(key, value),
    });
    const stored = ["Alpha", "Beta", "Gamma"].map((weaponName) => ({ ...row, weaponName }));
    values.set("tarnisheds-arsenal.compareBench.v1.vanilla", JSON.stringify({
      version: 1, datasetVersion: "old", schemaVersion: 4, modelVersion: "old", rows: [row, ...stored],
    }));
    const solve = vi.spyOn(api, "solveBuild").mockImplementation(async (_base, weaponName) => ({ ...row, weaponName, score: 600 }));
    try {
      useDesktopStore.setState({ compareBench: [], notices: [] });
      useDesktopStore.getState().setCatalog(catalog("vanilla"));
      // Six new pins, one of them the same build as a stored pin, leave room for two of the other three.
      const pinned = [row, ...Array.from({ length: 5 }, (_, index) => ({ ...row, weaponId: index + 10 }))];
      for (const entry of pinned) useDesktopStore.getState().toggleCompareBench(entry);
      await vi.waitFor(() => expect(useDesktopStore.getState().compareBench).toHaveLength(8));
      const expected = [...pinned, ...stored.slice(0, 2).map((entry) => ({ ...entry, score: 600 }))];
      expect(useDesktopStore.getState().compareBench).toEqual(expected);
      expect(useDesktopStore.getState().notices.at(-1)).toMatchObject({ tone: "warning",
        message: `${settingsNotice} 1 did not fit the 8-pin limit and was not restored.` });
      expect(JSON.parse(values.get("tarnisheds-arsenal.compareBench.v1.vanilla")!)).toMatchObject({ datasetVersion: "vanilla-test", rows: expected });
    } finally {
      solve.mockRestore();
      vi.unstubAllGlobals();
    }
  });

  it("discards a stored pin recalculation when the profile switches", async () => {
    const profile = catalog("vanilla");
    const stored = JSON.stringify({ version: 1, datasetVersion: "old", schemaVersion: 4, modelVersion: "old", rows: [row] });
    const setItem = vi.fn();
    vi.stubGlobal("localStorage", { getItem: () => stored, setItem });
    let finish!: (value: SolvedBuildDto) => void;
    const solve = vi.spyOn(api, "solveBuild").mockImplementation(() => new Promise(resolve => { finish = resolve; }));
    try {
      useDesktopStore.setState({ compareBench: [], notices: [] });
      useDesktopStore.getState().setCatalog(profile);
      await vi.waitFor(() => expect(solve).toHaveBeenCalledTimes(1));
      useDesktopStore.getState().beginProfileSwitch("convergence");
      expect((solve.mock.calls[0][4] as AbortSignal).aborted).toBe(true);
      finish(row);
      await new Promise(resolve => setTimeout(resolve, 0));
      expect(useDesktopStore.getState().compareBench).toEqual([]);
      expect(useDesktopStore.getState().notices.some((notice) => notice.message.startsWith("Recomput"))).toBe(false);
      expect(setItem).not.toHaveBeenCalledWith("tarnisheds-arsenal.compareBench.v1.vanilla", expect.anything());
    } finally {
      solve.mockRestore();
      vi.unstubAllGlobals();
    }
  });

  it("keeps a comparison target restored while stored pins are recalculated", async () => {
    const stored = JSON.stringify({ version: 1, datasetVersion: "old", schemaVersion: 4, modelVersion: "old", rows: [row] });
    vi.stubGlobal("localStorage", { getItem: () => stored, setItem: vi.fn() });
    let finish!: (value: SolvedBuildDto) => void;
    const solve = vi.spyOn(api, "solveBuild").mockImplementation(() => new Promise(resolve => { finish = resolve; }));
    const target = { ...row, weaponName: "Saved target" };
    try {
      useDesktopStore.setState({ compareBench: [], notices: [] });
      useDesktopStore.getState().setCatalog(catalog("vanilla"));
      await vi.waitFor(() => expect(solve).toHaveBeenCalledTimes(1));
      // A saved build without pins restores its target while the recalculation runs.
      useDesktopStore.setState({ compareTarget: target, restoredCompareTarget: target });
      finish(row);
      await vi.waitFor(() => expect(useDesktopStore.getState().compareBench).toEqual([row]));
      expect(useDesktopStore.getState().compareTarget).toBe(target);
      expect(useDesktopStore.getState().restoredCompareTarget).toBe(target);
    } finally {
      solve.mockRestore();
      vi.unstubAllGlobals();
    }
  });

  it("clearing pins cancels the stored pin recalculation", async () => {
    const stored = JSON.stringify({ version: 1, datasetVersion: "old", schemaVersion: 4, modelVersion: "old", rows: [row] });
    vi.stubGlobal("localStorage", { getItem: () => stored, setItem: vi.fn() });
    let finish!: (value: SolvedBuildDto) => void;
    const solve = vi.spyOn(api, "solveBuild").mockImplementation(() => new Promise(resolve => { finish = resolve; }));
    try {
      useDesktopStore.setState({ compareBench: [], notices: [] });
      useDesktopStore.getState().setCatalog(catalog("vanilla"));
      await vi.waitFor(() => expect(solve).toHaveBeenCalledTimes(1));
      useDesktopStore.getState().clearCompareBench();
      expect((solve.mock.calls[0][4] as AbortSignal).aborted).toBe(true);
      finish(row);
      await new Promise(resolve => setTimeout(resolve, 0));
      expect(useDesktopStore.getState().compareBench).toEqual([]);
    } finally {
      solve.mockRestore();
      vi.unstubAllGlobals();
    }
  });

  it("restores supported comparison rows including complete routes and optional older fields", () => {
    const unnamedSkill = { ...row, aowId: 65535, aowName: null, score: 3.4028235e38 };
    const restored = restoreCompareRows([row, routeRow, unnamedSkill]);
    expect(restored.compareBench).toEqual([row, routeRow, unnamedSkill]);
    expect(restored.notices).toEqual([]);
    const convergence = { ...row, isSomber: true, upgrade: 15 };
    expect(restoreCompareRows([convergence], catalog("convergence")).compareBench).toEqual([convergence]);
    expect(restoreCompareRows([{ ...convergence, upgrade: 16 }], catalog("convergence")).compareBench).toEqual([]);
    const statBounds = { ...row, stats: { strStat: 0, dex: 99, intStat: 0, fai: 99, arc: 0 } };
    expect(restoreCompareRows([statBounds]).compareBench).toEqual([statBounds]);
  });

  it("discards malformed comparison records while retaining valid records and warning", () => {
    const invalid: unknown[] = [
      { ...row, weaponId: -1 }, { ...row, weaponId: 1.5 }, { ...row, weaponId: 2 ** 32 },
      { ...row, isSomber: "false" }, { ...row, upgrade: 25.5 }, { ...row, upgrade: 26 },
      { ...row, isSomber: true, upgrade: 11 }, { ...row, score: 1e100 },
      { ...row, aowId: 65536 }, { ...row, aowId: -1 }, { ...row, aowName: 3 },
      { ...row, stats: { ...row.stats, dex: 100 } }, { ...row, stats: { ...row.stats, dex: -1 } },
      { ...row, stats: { ...row.stats, dex: 4.5 } }, { ...row, ar: { total: 500 } },
      { ...row, ar: { ...row.ar, physical: "500" } }, { ...row, bleedBuildup: "45" },
      { ...row, aowFullSequenceDamage: null }, { ...row, aowRoute: {} },
      { ...routeRow, requirements: { strStat: 1 } }, { ...routeRow, effectiveScaling: { dex: 1 } },
      { ...row, weaponTypeName: 2 },
    ];
    for (const [index, candidate] of invalid.entries()) {
      const restored = restoreCompareRows([candidate, row]);
      expect(restored.compareBench, `malformed record ${index}`).toEqual([row]);
      expect(restored.notices.at(-1), `notice for record ${index}`).toMatchObject({ scope: "global", tone: "warning" });
    }
  });

  it("rejects malformed numbers, arrays and metadata throughout restored route data", () => {
    const mutations: ((value: SolvedBuildDto) => void)[] = [
      (value) => { delete (value as Partial<SolvedBuildDto>).frostBuildup; },
      (value) => { value.aowRoute!.actions = null as never; },
      (value) => { value.aowRoute!.routePriority = -1; },
      (value) => { value.aowRoute!.totalDamage.magic = NaN; },
      (value) => { value.aowRoute!.totalStaminaCost = Infinity; },
      (value) => { value.aowRoute!.buffActivationActionId = 1 as never; },
      (value) => { value.aowRoute!.actions[0].actionOrder = 65536; },
      (value) => { value.aowRoute!.actions[0].staminaCost = "10" as never; },
      (value) => { value.aowRoute!.actions[0].hits[0].sheetRow = 0.5; },
      (value) => { value.aowRoute!.actions[0].hits[0].buffActive = null as never; },
      (value) => { value.aowRoute!.actions[0].hits[0].warnings = [1] as never; },
      (value) => { value.aowRoute!.actions[0].hits[0].statusBuildup = {} as never; },
      (value) => { value.aowRoute!.actions[0].hits[0].effects[0].effectId = 2 ** 32; },
      (value) => { value.aowRoute!.actions[0].hits[0].effects[0].isSupported = "yes" as never; },
      (value) => { value.aowRoute!.actions[0].hits[0].effects[0].attackPower = {} as never; },
    ];
    for (const [index, mutate] of mutations.entries()) {
      const invalid = JSON.parse(JSON.stringify(routeRow)) as SolvedBuildDto;
      mutate(invalid);
      expect(restoreCompareRows([invalid, row]).compareBench, `route mutation ${index}`).toEqual([row]);
    }
  });

  it("requires every serialized DTO field except supported optional metadata", () => {
    function requiredPaths(value: unknown, prefix: string[] = []): string[][] {
      if (typeof value !== "object" || value === null) return [];
      return Object.entries(value).flatMap(([key, child]) => {
        const path = [...prefix, key];
        const optional = prefix.length === 0 && ["weaponTypeName", "requirements", "effectiveScaling"].includes(key);
        const own = Array.isArray(value) || optional ? [] : [path];
        return [...own, ...requiredPaths(child, path)];
      });
    }
    for (const path of requiredPaths(routeRow)) {
      // JSON cloning also separates repeated damage objects so each nested guard is exercised.
      const invalid = JSON.parse(JSON.stringify(routeRow)) as Record<string, unknown>;
      let parent = invalid;
      for (const key of path.slice(0, -1)) parent = parent[key] as Record<string, unknown>;
      delete parent[path.at(-1)!];
      expect(restoreCompareRows([invalid, row]).compareBench, `missing ${path.join(".")}`).toEqual([row]);
    }
  });

  it("rejects nonfinite JSON numbers and keeps the supported eight-row limit", () => {
    const profile = catalog("vanilla");
    const payload = JSON.stringify({
      version: 1, datasetVersion: profile.dataManifest.datasetVersion,
      schemaVersion: profile.dataManifest.schemaVersion, modelVersion: profile.dataManifest.modelVersion,
      rows: [{ ...row, score: "overflow" }, row],
    }).replace('"score":"overflow"', '"score":1e400');
    vi.stubGlobal("localStorage", { getItem: () => payload });
    try {
      useDesktopStore.getState().setCatalog(profile);
      expect(useDesktopStore.getState().compareBench).toEqual([row]);
    } finally {
      vi.unstubAllGlobals();
    }
    const valid = Array.from({ length: 9 }, (_, index) => ({ ...row, weaponId: index + 1 }));
    expect(restoreCompareRows([{}, ...valid]).compareBench).toEqual(valid.slice(0, 8));
  });

  it("keeps Paths and Affinity Watch horizons independent", () => {
    const state = useDesktopStore.getState();
    state.setPathHorizon(25);
    state.setAffinityHorizon(80);

    expect(useDesktopStore.getState().pathHorizon).toBe(25);
    expect(useDesktopStore.getState().affinityHorizon).toBe(80);

    useDesktopStore.getState().setPathHorizon(12);
    expect(useDesktopStore.getState().affinityHorizon).toBe(80);
  });

  it("keeps comparison changes usable in memory when optional persistence fails", () => {
    vi.stubGlobal("localStorage", { getItem: () => null, setItem: () => { throw new Error("storage full"); } });
    try {
      useDesktopStore.getState().setCatalog(catalog("vanilla"));
      useDesktopStore.setState({ compareBench: [], notices: [] });
      useDesktopStore.getState().toggleCompareBench(row);
      expect(useDesktopStore.getState().compareBench).toEqual([row]);
      expect(useDesktopStore.getState().notices.at(-1)).toMatchObject({ tone: "warning" });
      useDesktopStore.getState().patchCompareControls({ weaponName: "Uchigatana" });
      expect(useDesktopStore.getState().compareBench).toEqual([row]);
      useDesktopStore.getState().toggleCompareBench(row);
      useDesktopStore.getState().clearCompareBench();
      expect(useDesktopStore.getState().compareBench).toEqual([]);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("switches profiles as one fail-closed state transition", () => {
    const state = useDesktopStore.getState();
    state.setProfiles([catalog("vanilla").dataManifest, catalog("convergence").dataManifest]);
    state.setRows([row], 1);
    state.setCompareTarget(row);
    state.setWorkspace("compare");
    useDesktopStore.setState({ lockedStatMode: true, request: {
      ...useDesktopStore.getState().request,
      lockStr: 96, lockDex: 15, lockInt: 9, lockFai: 8, lockArc: 8,
    } });
    const before = useDesktopStore.getState();

    before.beginProfileSwitch("convergence");
    const switched = useDesktopStore.getState();

    expect(switched.request.profileId).toBe("convergence");
    expect(switched.lockedStatMode).toBe(false);
    expect(switched.request).toMatchObject({ lockStr: null, lockDex: null, lockInt: null, lockFai: null, lockArc: null });
    expect(switched.request.standardMaxUpgrade).toBe(15);
    expect(switched.request.somberMaxUpgrade).toBe(15);
    expect(switched.request.dlcScaling).toBe(false);
    expect(switched.request.scadutreeLevel).toBe(0);
    expect(switched.activeWorkspace).toBe("rankings");
    expect(switched.catalogStatus).toBe("loading");
    expect(switched.rows).toEqual([]);
    expect(switched.selected).toBeNull();
    expect(switched.compareTarget).toBeNull();
    expect(switched.searchGeneration).toBe(before.searchGeneration + 1);
    expect(switched.pathGeneration).toBe(before.pathGeneration + 1);
    expect(switched.affinityGeneration).toBe(before.affinityGeneration + 1);
  });

  it("keeps each profile's query and restores it, without results, on return", () => {
    useDesktopStore.getState().setProfiles([catalog("vanilla").dataManifest, catalog("convergence").dataManifest]);
    useDesktopStore.setState({ catalog: catalog("vanilla"), profileQueries: {}, lockedStatMode: true, rows: [row],
      request: { ...defaultRequest, weaponName: "Uchigatana", lockDex: 40 } });

    useDesktopStore.getState().beginProfileSwitch("convergence");
    const away = useDesktopStore.getState();
    expect(away.request).toMatchObject({ profileId: "convergence", weaponName: null, lockDex: null });
    expect(away.notices[0].message).toBe("Your query for vanilla is kept for when you switch back.");

    useDesktopStore.setState({ catalog: catalog("convergence") });
    useDesktopStore.getState().beginProfileSwitch("vanilla");
    const back = useDesktopStore.getState();
    expect(back.request).toMatchObject({ profileId: "vanilla", weaponName: "Uchigatana", lockDex: 40 });
    expect(back.lockedStatMode).toBe(true);
    expect(back.rows).toEqual([]);
    expect(back.notices[0].message).toBe("Restored your query for vanilla. Search to rank it again.");
  });

  it("restores a profile's query after the profile it was left for failed to load", () => {
    useDesktopStore.getState().setProfiles([catalog("vanilla").dataManifest, catalog("convergence").dataManifest]);
    useDesktopStore.setState({ catalog: catalog("vanilla"), profileQueries: {},
      request: { ...defaultRequest, weaponName: "Uchigatana", lockDex: 40 } });
    useDesktopStore.getState().beginProfileSwitch("convergence");
    useDesktopStore.getState().setCatalogFailure("Convergence failed to load");

    useDesktopStore.getState().beginProfileSwitch("vanilla");
    expect(useDesktopStore.getState().request).toMatchObject({ profileId: "vanilla", weaponName: "Uchigatana", lockDex: 40 });
  });

  it("keeps the query being edited when the same profile's load is retried", () => {
    useDesktopStore.getState().setProfiles([catalog("vanilla").dataManifest]);
    useDesktopStore.setState({ catalog: null, profileQueries: {}, lockedStatMode: true,
      request: { ...defaultRequest, weaponName: "Uchigatana", lockDex: 40, objective: "max_ar_plus_bleed" } });
    useDesktopStore.getState().setCatalogFailure("Vanilla failed to load");

    useDesktopStore.getState().beginProfileSwitch("vanilla");
    const retried = useDesktopStore.getState();
    expect(retried.request).toMatchObject({ weaponName: "Uchigatana", lockDex: 40, objective: "max_ar_plus_bleed" });
    expect(retried.lockedStatMode).toBe(true);
  });

  it("normalizes unsupported objectives when a profile catalog arrives", () => {
    useDesktopStore.setState({
      request: { ...defaultRequest, profileId: "convergence", objective: "aow_full_sequence" },
    });

    useDesktopStore.getState().setCatalog(catalog("convergence"));

    expect(useDesktopStore.getState().request).toMatchObject({
      profileId: "convergence",
      objective: "max_ar",
    });
  });

  it("rejects unavailable Convergence controls in every request patch", () => {
    useDesktopStore.getState().setCatalog(catalog("convergence"));
    useDesktopStore.getState().patchRequest({
      standardMaxUpgrade: 25,
      somberMaxUpgrade: 25,
      dlcScaling: true,
      scadutreeLevel: 20,
      somberFilter: "somber_only",
    });

    expect(useDesktopStore.getState().request).toMatchObject({
      standardMaxUpgrade: 15,
      somberMaxUpgrade: 15,
      dlcScaling: false,
      scadutreeLevel: 0,
      somberFilter: "all",
    });
  });

  it.each(["vanilla", "convergence"])("applying an exact Somber build keeps %s's upgrade caps as its rules define them", (profileId) => {
    useDesktopStore.getState().setCatalog(catalog(profileId));
    useDesktopStore.getState().applyExactBuild({ ...row, isSomber: true, upgrade: 7 });
    const { request, lockedStatMode } = useDesktopStore.getState();
    // Convergence has one shared cap; Vanilla's Standard cap is left as it was.
    expect({ standardMaxUpgrade: request.standardMaxUpgrade, somberMaxUpgrade: request.somberMaxUpgrade }).toEqual(profileId === "convergence"
      ? { standardMaxUpgrade: 7, somberMaxUpgrade: 7 }
      : { standardMaxUpgrade: defaultRequest.standardMaxUpgrade, somberMaxUpgrade: 7 });
    expect(request).toMatchObject({ weaponName: row.weaponName, affinity: row.affinity, exactUpgrade: true, ...statLocksAt(row.stats) });
    expect(lockedStatMode).toBe(true);
  });

  it("applying an exact build drops the search requirements and says so", () => {
    useDesktopStore.getState().setCatalog(catalog("vanilla"));
    useDesktopStore.getState().patchRequest({ requirements: { minBleedBuildup: 90, minAr: null, stance: null } });
    useDesktopStore.getState().applyExactBuild(row);
    const { request, notices } = useDesktopStore.getState();
    expect(request.requirements).toBeUndefined();
    expect(notices.map((notice) => notice.message).join(" ")).toContain(", without your build requirements.");
  });

  it.each(["vanilla", "convergence"])("locking a Somber row on %s sets only its exact stats", (profileId) => {
    useDesktopStore.getState().setCatalog(catalog(profileId));
    const before = useDesktopStore.getState().request;
    useDesktopStore.getState().useRowAsLocks({ ...row, isSomber: true, upgrade: 7 });
    const state = useDesktopStore.getState();
    // Loadout and upgrade caps stay as entered, so Clear exact stats undoes the whole lock.
    expect(state.request).toEqual({ ...before, ...statLocksAt(row.stats) });
    expect(state.lockedStatMode).toBe(true);
    expect(state.notices.map((notice) => notice.message)).toContain(
      `Exact stats set to ${row.weaponName}'s ${statLine(row.stats)}. Use Clear exact stats beside the stats to search freely again.`);
  });

  it("starts a first visit from the new profile's default class with its stats, not the class being left", () => {
    const vanilla = catalog("vanilla");
    const convergence = catalog("convergence");
    convergence.classes = [
      { name: "Prisoner", baseLevel: 1, baseTotal: 80,
        baseStats: { vig: 10, mnd: 10, end: 10, strStat: 10, dex: 10, intStat: 10, fai: 10, arc: 10 } },
      { name: "Samurai", baseLevel: 7, baseTotal: 86,
        baseStats: { vig: 13, mnd: 9, end: 14, strStat: 11, dex: 16, intStat: 8, fai: 8, arc: 7 } },
    ];
    useDesktopStore.getState().setProfiles([vanilla.dataManifest, convergence.dataManifest]);
    useDesktopStore.setState({ catalog: vanilla, profileQueries: {}, request: { ...defaultRequest } });
    useDesktopStore.getState().applyClass("Prisoner");
    expect(useDesktopStore.getState().request.className).toBe("Prisoner");
    useDesktopStore.getState().beginProfileSwitch("convergence");
    useDesktopStore.getState().setCatalog(convergence);
    expect(useDesktopStore.getState().request).toMatchObject({ className: "Samurai", characterLevel: 7,
      ...convergence.classes[1].baseStats });
  });

  it("starts a first visit to a profile from its defaults and keeps only the handling settings", () => {
    const vanilla = catalog("vanilla");
    const convergence = catalog("convergence");
    convergence.classes = [{ name: "Retainer", baseLevel: 9, baseTotal: 88,
      baseStats: { vig: 15, mnd: 10, end: 11, strStat: 14, dex: 13, intStat: 9, fai: 9, arc: 7 } }];
    useDesktopStore.getState().setProfiles([vanilla.dataManifest, convergence.dataManifest]);
    useDesktopStore.setState({ catalog: vanilla, profileQueries: {}, notices: [], request: { ...defaultRequest,
      className: "Prisoner", characterLevel: 30, dex: 40, minDex: 20, weaponName: "Uchigatana", objective: "max_ar_plus_bleed",
      twoHanding: true, exactUpgrade: true, resultGrouping: "loadout", topK: 80 } });

    useDesktopStore.getState().beginProfileSwitch("convergence");
    useDesktopStore.getState().setCatalog(convergence);

    const state = useDesktopStore.getState();
    expect(state.request).toMatchObject({ twoHanding: true, exactUpgrade: true, resultGrouping: "loadout", topK: 80 });
    expect(state.request).toMatchObject({ profileId: "convergence", className: "Retainer", characterLevel: 9,
      ...convergence.classes[0].baseStats, minDex: 0, weaponName: null, objective: "max_ar", standardMaxUpgrade: 15 });
    expect(state.notices.some((notice) => notice.message.includes("adjusted"))).toBe(false);
  });

  it("says when a restored query's class is unavailable and it starts from another", () => {
    useDesktopStore.setState({ request: { ...defaultRequest, className: "Missing class", dex: 40 }, startingQuery: null, notices: [] });
    useDesktopStore.getState().setCatalog(catalog("vanilla"));
    expect(useDesktopStore.getState().request).toMatchObject({ className: "Samurai", dex: 15 });
    expect(useDesktopStore.getState().notices.map((notice) => notice.message)).toContain(
      "Your saved query was adjusted to the current game data: starting class 'Missing class' is unavailable, so the query starts from Samurai.");
  });

  it("uses exact entered stats and retains +15 caps for a profile without class budgets", async () => {
    const profile = catalog("convergence");
    profile.dataManifest.capabilities.classBudget = false;
    profile.classes = [{ name: "Custom stats", baseLevel: 0, baseTotal: 0,
      baseStats: { vig: 0, mnd: 0, end: 0, strStat: 0, dex: 0, intStat: 0, fai: 0, arc: 0 } }];
    useDesktopStore.getState().setCatalog(profile);
    const request = { ...useDesktopStore.getState().request, strStat: 1, dex: 99 };
    const fixed = buildOptimizeRequest(profile, request, false);
    expect(fixed).toMatchObject({ className: "Custom stats", strStat: 1, dex: 99, lockStr: 1, lockDex: 99,
      lockInt: request.intStat, lockFai: request.fai, lockArc: request.arc });
    expect(fixed.characterLevel).toBe(request.vig + request.mnd + request.end + 1 + 99 + request.intStat + request.fai + request.arc);
    useDesktopStore.getState().setWorkspace("paths");
    expect(useDesktopStore.getState().activeWorkspace).toBe("rankings");
    expect(applyProfileRules({ ...request, somberMaxUpgrade: 15 }, profile.dataManifest.rules).somberMaxUpgrade).toBe(15);
    await useDesktopStore.getState().loadBuildPreset({ version: 2, id: "old-profile", name: "Old profile inputs",
      profileId: "convergence", request: { ...request, className: "Custom stats", somberMaxUpgrade: 15 },
      selectedBuild: null, compareTarget: null, compareBench: [], dataVersion: "old",
      createdAt: "2026-01-01", updatedAt: "2026-01-01" });
    expect(useDesktopStore.getState().request).toMatchObject({ className: "Custom stats", strStat: 1, dex: 99, somberMaxUpgrade: 15 });
  });

  it("loads a stored Convergence Custom stats build next to the mod's classes and keeps it exact", async () => {
    const profile = catalog("convergence");
    profile.dataManifest.capabilities.classBudget = true;
    profile.classes = [
      { name: "Retainer", baseLevel: 9, baseTotal: 88,
        baseStats: { vig: 15, mnd: 10, end: 11, strStat: 14, dex: 13, intStat: 9, fai: 9, arc: 7 } },
      { name: "Custom stats", baseLevel: 0, baseTotal: 0,
        baseStats: { vig: 0, mnd: 0, end: 0, strStat: 0, dex: 0, intStat: 0, fai: 0, arc: 0 } },
    ];
    useDesktopStore.getState().setCatalog(profile);
    expect(useDesktopStore.getState().request.className).toBe("Retainer");
    const stored = { ...defaultRequest, profileId: "convergence", className: "Custom stats",
      vig: 20, mnd: 20, end: 20, strStat: 40, dex: 40, intStat: 40, fai: 20, arc: 20,
      characterLevel: 220, standardMaxUpgrade: 15, somberMaxUpgrade: 15 };
    await useDesktopStore.getState().loadBuildPreset({ version: 2, id: "custom", name: "Custom stats build",
      profileId: "convergence", request: stored, selectedBuild: null, compareTarget: null, compareBench: [],
      dataVersion: "old", createdAt: "2026-01-01", updatedAt: "2026-01-01" });
    const loaded = useDesktopStore.getState().request;
    expect(loaded).toMatchObject({ className: "Custom stats", strStat: 40, dex: 40, intStat: 40, fai: 20, arc: 20 });
    // The native solve receives the same exact budget as before classes existed.
    expect(buildOptimizeRequest(profile, loaded)).toMatchObject({ characterLevel: 220,
      lockStr: 40, lockDex: 40, lockInt: 40, lockFai: 20, lockArc: 20 });
    useDesktopStore.getState().setWorkspace("paths");
    expect(useDesktopStore.getState().activeWorkspace).toBe("rankings");

    // Every entered stat is above Retainer's base, so the switch keeps them all.
    useDesktopStore.getState().applyClass("Retainer");
    expect(useDesktopStore.getState().request).toMatchObject({ className: "Retainer", characterLevel: 141, strStat: 40, arc: 20 });
    useDesktopStore.getState().patchRequest({ strStat: 30 });
    useDesktopStore.getState().applyClass("Custom stats");
    expect(useDesktopStore.getState().request).toMatchObject({ className: "Custom stats", strStat: 30, characterLevel: 210 });
  });

  it("keeps entered stats on a class change, raising only those below the new class's base", () => {
    useDesktopStore.getState().setCatalog(catalog("vanilla"));
    const hero = STARTING_CLASS_METADATA.find((entry) => entry.name === "Hero")!;
    useDesktopStore.getState().patchRequest({ strStat: 9, dex: 40 });
    useDesktopStore.getState().applyClass("Hero");
    const request = useDesktopStore.getState().request;
    expect(request).toMatchObject({ className: "Hero", strStat: hero.baseStats.strStat, dex: 40 });
    const total = (["vig", "mnd", "end", "strStat", "dex", "intStat", "fai", "arc"] as const)
      .reduce((sum, key) => sum + request[key], 0);
    expect(request.characterLevel).toBe(hero.baseLevel + total - hero.baseTotal);
  });

  it("dismisses one notice and leaves the others", () => {
    const kept = { scope: "global" as const, tone: "warning" as const, message: "Kept" };
    const dismissed = { scope: "rankings" as const, tone: "success" as const, message: "Dismissed" };
    useDesktopStore.setState({ notices: [kept, dismissed] });
    useDesktopStore.getState().dismissNotice(dismissed);
    expect(useDesktopStore.getState().notices).toEqual([kept]);
  });

  it("clears restore and profile notices when a search starts", () => {
    const restored = { scope: "global" as const, tone: "success" as const, message: "Loaded a build", clearsOnSearch: true };
    const warning = { scope: "global" as const, tone: "warning" as const, message: "Saved rows were discarded" };
    useDesktopStore.setState({ notices: [restored, warning] });
    useDesktopStore.getState().beginSearch("next-search");
    expect(useDesktopStore.getState().notices).toEqual([warning]);
  });

  it("keeps the shown paths and their mode through a mode switch until the next plan", () => {
    const path = { title: "selected", solved: row, steps: [] };
    useDesktopStore.getState().setPaths([path], "no-respec-plan");
    expect(useDesktopStore.getState().pathsMode).toBe("no_respec");
    useDesktopStore.getState().setPathMode("optimum_envelope");
    expect(useDesktopStore.getState()).toMatchObject({
      paths: [path], pathSignature: "no-respec-plan", pathMode: "optimum_envelope", pathsMode: "no_respec",
    });
    useDesktopStore.getState().setPaths([path], "envelope-plan");
    expect(useDesktopStore.getState().pathsMode).toBe("optimum_envelope");
    useDesktopStore.getState().setPathMode("no_respec");
  });
});

describe("saved result activation boundary", () => {
  function activationPreset(className = "Samurai") {
    const profile = catalog("vanilla");
    profile.classes = Object.values(STARTING_CLASS_METADATA);
    const manifest = profile.dataManifest;
    useDesktopStore.setState({ catalog: profile, request: { ...defaultRequest }, rows: [], selected: null,
      compareBench: [], compareTarget: null, restoredCompareTarget: null, selectedFingerprint: null, notices: [], error: null });
    return parsePresetText(JSON.stringify({ version: 2, id: "activation", name: "Activation", profileId: "vanilla",
      request: { ...defaultRequest, className }, selectedBuild: null, compareTarget: null, compareBench: [],
      dataVersion: `vanilla:${manifest.schemaVersion}:${manifest.datasetVersion}:${manifest.modelVersion}`,
      createdAt: "2026-01-01", updatedAt: "2026-01-01" }));
  }

  it("keeps current pins when the loaded build has none and drops unknown request fields", async () => {
    const preset = activationPreset();
    Object.assign(preset.request, { extension: "x".repeat(1000) });
    Object.assign(preset.request.filters, { extension: true });
    useDesktopStore.setState({ compareBench: [row] });
    await useDesktopStore.getState().loadBuildPreset(preset);
    const state = useDesktopStore.getState();
    expect(state.compareBench).toEqual([row]);
    expect(Object.keys(state.request).sort()).toEqual(Object.keys(defaultRequest).sort());
    expect(state.request.filters).toEqual({ version: 1, entries: [] });
  });

  it("keeps a loaded build current when a search on its unchanged inputs stops", async () => {
    const preset = activationPreset();
    preset.selectedBuild = row;
    const solve = vi.spyOn(api, "solveBuild").mockResolvedValue(row);
    try {
      await useDesktopStore.getState().loadBuildPreset(preset);
      const loaded = useDesktopStore.getState();
      const signature = stableSignature(buildOptimizeRequest(loaded.catalog, loaded.request, loaded.lockedStatMode));
      loaded.beginSearch(signature);
      expect(useDesktopStore.getState().resultsStale).toBe(true);
      useDesktopStore.getState().recheckResultsStale(signature);
      expect(useDesktopStore.getState()).toMatchObject({ rows: [row], resultsStale: false });
    } finally {
      solve.mockRestore();
    }
  });

  it("replaces current pins with a loaded build's pins and says so", async () => {
    const preset = activationPreset();
    const pinned = { ...row, weaponId: 2 };
    preset.compareBench = [pinned];
    useDesktopStore.setState({ compareBench: [row] });
    vi.stubGlobal("localStorage", { setItem: vi.fn() });
    const solve = vi.spyOn(api, "solveBuild").mockResolvedValue(pinned);
    try {
      await useDesktopStore.getState().loadBuildPreset(preset);
      expect(useDesktopStore.getState().compareBench).toEqual([pinned]);
      expect(useDesktopStore.getState().notices[0].message).toBe(
        "Loaded Activation; saved results verified on current data. Its pinned builds replaced the 1 you had pinned.");
    } finally {
      solve.mockRestore();
      vi.unstubAllGlobals();
    }
  });

  it.each(["Unknown", "Obsolete class"])("rejects %s before changing state or storage", async (className) => {
    const preset = activationPreset(className);
    const before = useDesktopStore.getState();
    const write = vi.fn();
    vi.stubGlobal("localStorage", { setItem: write });
    try {
      await expect(Promise.resolve(useDesktopStore.getState().loadBuildPreset(preset))).rejects.toThrow(/class/i);
      expect(useDesktopStore.getState()).toBe(before);
      expect(write).not.toHaveBeenCalled();
    } finally { vi.unstubAllGlobals(); }
  });

  it.each(["target", "other"])("invalidates derived paths when removing a %s pin", (which) => {
    const other = { ...row, weaponId: row.weaponId + 1 };
    useDesktopStore.setState({ compareBench: [row, other], compareTarget: row,
      restoredCompareTarget: row, paths: [{ title: "Pinned", solved: row, steps: [] }],
      pathSignature: "old", activePathJobId: "pending", isPathBusy: true });
    const generation = useDesktopStore.getState().pathGeneration;
    useDesktopStore.getState().toggleCompareBench(which === "target" ? row : other);
    expect(useDesktopStore.getState()).toMatchObject({ compareBench: [which === "target" ? other : row],
      compareTarget: null, restoredCompareTarget: null, paths: [], pathSignature: null,
      activePathJobId: null, isPathBusy: false, pathGeneration: generation + 1 });
  });

  it("fits a loaded build's inputs to the current data and says what changed", async () => {
    const preset = activationPreset();
    preset.request = { ...preset.request, weaponName: "Vanished Blade", affinity: "Keen", objective: "aow_full_sequence",
      filters: { version: 1, entries: [{ dimension: "affinity", id: "affinity:vanished", mode: "include" }] } };
    await useDesktopStore.getState().loadBuildPreset(preset);
    const state = useDesktopStore.getState();
    expect(state.request).toMatchObject({ weaponName: null, affinity: null, objective: "max_ar", filters: { version: 1, entries: [] } });
    expect(state.notices.map((notice) => notice.message)).toContain("The saved inputs were adjusted to the current game data: "
      + "weapon 'Vanished Blade' no longer exists; 1 filter no longer exists; "
      + "AoW Sequence is not available in this profile, so results rank by Max AR. The saved record is unchanged.");
    expect(preset.request.weaponName).toBe("Vanished Blade");
  });

  it("canonicalizes a unique case-insensitive class without inventing a replacement", async () => {
    await useDesktopStore.getState().loadBuildPreset(activationPreset("samurai"));
    expect(useDesktopStore.getState().request.className).toBe("Samurai");
  });

  it("recomputes imported totals with exact saved equipment and stats before publication", async () => {
    const preset = activationPreset();
    preset.selectedBuild = { ...row, ar: { ...row.ar, total: 999999 } };
    const solve = vi.spyOn(api, "solveBuild").mockResolvedValue(row);
    try {
      await useDesktopStore.getState().loadBuildPreset(preset);
      expect(solve).toHaveBeenCalledWith(expect.objectContaining({ exactUpgrade: true, standardMaxUpgrade: 25,
        lockStr: 18, lockDex: 40, lockInt: 9, lockFai: 8, lockArc: 8, filters: { version: 1, entries: [] } }),
        row.weaponName, row.affinity, row.aowName, expect.any(AbortSignal));
      expect(useDesktopStore.getState().selected?.ar.total).toBe(500);
      expect(preset.selectedBuild.ar.total).toBe(999999);
    } finally { solve.mockRestore(); }
  });

  it("recomputes a build saved on other game data instead of loading inputs only", async () => {
    const preset = activationPreset();
    preset.dataVersion = "vanilla:4:old:old";
    preset.selectedBuild = { ...row, ar: { ...row.ar, total: 999999 } };
    const solve = vi.spyOn(api, "solveBuild").mockResolvedValue(row);
    try {
      await useDesktopStore.getState().loadBuildPreset(preset);
      expect(useDesktopStore.getState()).toMatchObject({ selected: row, rows: [row] });
      expect(useDesktopStore.getState().notices.map(notice => notice.message)).toEqual([
        "Loaded Activation; results recomputed on current game data (saved on vanilla:4:old:old)."]);
    } finally { solve.mockRestore(); }
  });

  it("loads inputs only when a build saved on other game data cannot be recomputed", async () => {
    const preset = activationPreset();
    preset.dataVersion = "vanilla:4:old:old";
    preset.request.dex = 30;
    preset.selectedBuild = { ...row, weaponName: "Removed weapon" };
    const write = vi.fn();
    vi.stubGlobal("localStorage", { setItem: write });
    const solve = vi.spyOn(api, "solveBuild").mockResolvedValue(null);
    try {
      await expect(useDesktopStore.getState().loadBuildPreset(preset)).rejects.toThrow(/cannot be verified/);
      expect(useDesktopStore.getState()).toMatchObject({ selected: null, rows: [], request: { dex: 30 } });
      expect(useDesktopStore.getState().notices.map(notice => notice.message)).toEqual([
        "Saved results could not be verified. Inputs are loaded; the original saved record is unchanged."]);
      expect(write).not.toHaveBeenCalled();
    } finally {
      solve.mockRestore();
      vi.unstubAllGlobals();
    }
  });

  it("never publishes supplied results while verification is pending or after context changes", async () => {
    const preset = activationPreset();
    preset.selectedBuild = row;
    let finish!: (value: SolvedBuildDto) => void;
    const solve = vi.spyOn(api, "solveBuild").mockImplementation(() => new Promise(resolve => { finish = resolve; }));
    try {
      const loading = useDesktopStore.getState().loadBuildPreset(preset);
      expect(useDesktopStore.getState().selected).toBeNull();
      useDesktopStore.getState().patchRequest({ dex: 55 });
      finish(row);
      await loading;
      expect(useDesktopStore.getState().request.dex).toBe(55);
      expect(useDesktopStore.getState().selected).toBeNull();
      expect(useDesktopStore.getState().notices.some(notice => notice.message.startsWith("Verifying saved"))).toBe(false);
    } finally { solve.mockRestore(); }
  });

  it("keeps verifying a loaded build when the player switches tabs and back", async () => {
    const preset = activationPreset();
    preset.selectedBuild = row;
    let finish!: (value: SolvedBuildDto) => void;
    const solve = vi.spyOn(api, "solveBuild").mockImplementation(() => new Promise(resolve => { finish = resolve; }));
    try {
      useDesktopStore.setState({ activeWorkspace: "rankings" });
      const loading = useDesktopStore.getState().loadBuildPreset(preset);
      useDesktopStore.getState().setWorkspace("compare");
      useDesktopStore.getState().setWorkspace("rankings");
      finish(row);
      expect(await loading).not.toBeNull();
      expect(useDesktopStore.getState()).toMatchObject({ selected: row, rows: [row] });
      expect(useDesktopStore.getState().notices.map(notice => notice.message)).toEqual([
        "Loaded Activation; saved results verified on current data."]);
    } finally { solve.mockRestore(); }
  });

  it("finishes loading a build without pins while stored pins are recalculated", async () => {
    const preset = activationPreset();
    preset.selectedBuild = row;
    const storedPin = { ...row, weaponName: "Stored pin" };
    const stored = JSON.stringify({ version: 1, datasetVersion: "old", schemaVersion: 4, modelVersion: "old", rows: [storedPin] });
    vi.stubGlobal("localStorage", { getItem: () => stored, setItem: vi.fn() });
    const pending = new Map<string, (value: SolvedBuildDto) => void>();
    const solve = vi.spyOn(api, "solveBuild").mockImplementation((_base, weaponName) =>
      new Promise(resolve => { pending.set(weaponName, resolve); }));
    try {
      useDesktopStore.getState().setCatalog(useDesktopStore.getState().catalog!);
      await vi.waitFor(() => expect(pending.has("Stored pin")).toBe(true));
      const loading = useDesktopStore.getState().loadBuildPreset(preset);
      await vi.waitFor(() => expect(pending.has(row.weaponName)).toBe(true));
      pending.get("Stored pin")!(storedPin);
      await vi.waitFor(() => expect(useDesktopStore.getState().compareBench).toEqual([storedPin]));
      pending.get(row.weaponName)!(row);
      expect(await loading).not.toBeNull();
      expect(useDesktopStore.getState()).toMatchObject({ selected: row, rows: [row], compareBench: [storedPin] });
      expect(useDesktopStore.getState().notices[0].message).toBe("Loaded Activation; saved results verified on current data.");
    } finally {
      solve.mockRestore();
      vi.unstubAllGlobals();
    }
  });

  it("retires only its own verification notice on external cancellation", async () => {
    const preset = activationPreset();
    preset.selectedBuild = row;
    const controller = new AbortController();
    let finish!: (value: SolvedBuildDto) => void;
    const solve = vi.spyOn(api, "solveBuild").mockImplementation(() => new Promise(resolve => { finish = resolve; }));
    try {
      const loading = useDesktopStore.getState().loadBuildPreset(preset, controller.signal);
      useDesktopStore.getState().pushNotice({ scope: "global", tone: "info", message: "Newer notification" });
      controller.abort();
      finish(row);
      expect(await loading).toBeNull();
      expect(useDesktopStore.getState().notices.map(notice => notice.message)).toEqual(["Newer notification"]);
    } finally { solve.mockRestore(); }
  });
});

function catalog(profileId: string): CatalogDto {
  return {
    weaponNames: ["Uchigatana"],
    classes: Object.values(STARTING_CLASS_METADATA),
    weaponTypeOptions: [{ key: "katana", label: "Katana" }],
    aowNames: ["Unsheathe"],
    affinityNames: ["Standard"],
    objectiveIds: ["max_ar", "max_physical_ar", "max_ar_plus_bleed"],
    somberFilters: ["all"],
    filterDimensions: [],
    dataManifest: {
      // Intentionally models a restricted Convergence profile (schema 4, no AoW damage or Scadutree
      // scaling) to exercise capability gating, rule normalization, and schema-mismatch tests.
      schemaVersion: 4,
      datasetVersion: `${profileId}-test`,
      modelVersion: "test-model",
      id: `${profileId}-test`,
      label: profileId,
      appVersion: "1.16.1",
      source: "test",
      profile: {
        id: profileId,
        displayName: profileId,
        gameVersion: "1.16.1",
        modVersion: profileId === "convergence" ? "test" : null,
      },
      capabilities: {
        classBudget: true,
        statusBuildup: true,
        aowDamage: profileId === "vanilla",
        aowRoutes: profileId === "vanilla",
      },
      rules: {
        standardMaxUpgrade: profileId === "convergence" ? 15 : 25,
        somberMaxUpgrade: profileId === "convergence" ? 15 : 10,
        separateUpgradeCaps: profileId !== "convergence",
        scadutreeScaling: profileId !== "convergence",
        scadutreeAttackMultipliers: Array.from({ length: 21 }, (_, level) => 1 + level / 20),
        zeroAttackElementUsesWeaponScaling: profileId === "convergence",
        extendedScalingGrades: profileId === "convergence",
        statusBuildupScales: profileId !== "convergence",
      },
    },
  };
}

describe("active profile rules", () => {
  const convergence = catalog("convergence").dataManifest;
  const vanilla = catalog("vanilla").dataManifest;
  const request = { ...defaultRequest, profileId: "convergence" };

  it("read the selected profile's manifest while its catalog loads", () => {
    expect(activeProfileRules({ catalog: null, profiles: [vanilla, convergence], request })).toBe(convergence.rules);
  });

  it("prefer the loaded catalog and are unknown before any profile loads", () => {
    const loaded = catalog("vanilla");
    expect(activeProfileRules({ catalog: loaded, profiles: [vanilla, convergence], request })).toBe(loaded.dataManifest.rules);
    expect(activeProfileRules({ catalog: null, profiles: [], request })).toBeUndefined();
  });
});

describe("saved profile queries", () => {
  function memoryStorage() {
    const values = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (key: string) => values.get(key) ?? null,
      setItem: (key: string, value: string) => values.set(key, value),
      removeItem: (key: string) => values.delete(key),
    });
    return values;
  }

  it("restores a profile's valid saved query at startup and discards an invalid or other-profile one", () => {
    const values = memoryStorage();
    try {
      values.set("tarnisheds-arsenal.query.v1.vanilla", JSON.stringify({
        version: 1, request: { ...defaultRequest, dex: 30, extension: "dropped" }, lockedStatMode: true,
      }));
      values.set("tarnisheds-arsenal.query.v1.convergence", JSON.stringify({
        version: 1, request: { ...defaultRequest, profileId: "vanilla" }, lockedStatMode: false,
      }));
      useDesktopStore.setState({ catalog: null, profiles: [], request: defaultRequest, profileQueries: {}, notices: [] });
      useDesktopStore.getState().beginProfileSwitch("vanilla");
      const restored = useDesktopStore.getState();
      expect(restored.request.dex).toBe(30);
      expect(restored.request).not.toHaveProperty("extension");
      expect(restored.lockedStatMode).toBe(true);

      useDesktopStore.getState().beginProfileSwitch("convergence");
      const other = useDesktopStore.getState();
      expect(other.request.profileId).toBe("convergence");
      expect(values.has("tarnisheds-arsenal.query.v1.convergence")).toBe(false);
      expect(other.notices.map((notice) => notice.message)).toContain("Your saved query for convergence could not be read and was discarded.");
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("discards a saved query whose class could not render before its catalog loads", () => {
    const values = memoryStorage();
    try {
      values.set("tarnisheds-arsenal.query.v1.vanilla", JSON.stringify({
        version: 1, request: { ...defaultRequest, className: "Unexpected broken state" }, lockedStatMode: false,
      }));
      useDesktopStore.setState({ catalog: null, profiles: [], request: defaultRequest, profileQueries: {}, notices: [] });
      useDesktopStore.getState().beginProfileSwitch("vanilla");
      expect(useDesktopStore.getState().request.className).toBe(defaultRequest.className);
      expect(values.has("tarnisheds-arsenal.query.v1.vanilla")).toBe(false);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("says which profile rules changed a saved query when its profile loads", () => {
    const values = memoryStorage();
    try {
      const convergence = catalog("convergence");
      values.set("tarnisheds-arsenal.query.v1.convergence", JSON.stringify({ version: 1, lockedStatMode: false, request: {
        ...defaultRequest, profileId: "convergence", standardMaxUpgrade: 25, somberMaxUpgrade: 25,
        somberFilter: "somber_only", dlcScaling: true, scadutreeLevel: 20 } }));
      useDesktopStore.setState({ catalog: null, catalogStatus: "loading", profiles: [convergence.dataManifest],
        request: defaultRequest, profileQueries: {}, notices: [] });
      useDesktopStore.getState().beginProfileSwitch("convergence");
      useDesktopStore.getState().setCatalog(convergence);

      const state = useDesktopStore.getState();
      expect(state.request).toMatchObject({ standardMaxUpgrade: 15, somberMaxUpgrade: 15, somberFilter: "all", dlcScaling: false, scadutreeLevel: 0 });
      expect(state.notices.map((notice) => notice.message)).toContain("Your saved query was adjusted to the current game data: "
        + "upgrade cap lowered to +15; the Somber filter was cleared, since this profile has one upgrade path; "
        + "Scadutree blessing was turned off, since this profile has none.");
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("says which profile rules changed the query being edited when its profile's load is retried", () => {
    const convergence = catalog("convergence");
    useDesktopStore.setState({ catalog: null, catalogStatus: "error", profiles: [convergence.dataManifest], profileQueries: {}, notices: [],
      request: { ...defaultRequest, profileId: "convergence", standardMaxUpgrade: 25, somberMaxUpgrade: 25 } });
    useDesktopStore.getState().beginProfileSwitch("convergence");
    useDesktopStore.getState().setCatalog(convergence);

    expect(useDesktopStore.getState().request).toMatchObject({ standardMaxUpgrade: 15, somberMaxUpgrade: 15 });
    expect(useDesktopStore.getState().notices.map((notice) => notice.message)).toContain(
      "Your saved query was adjusted to the current game data: upgrade cap lowered to +15.");
  });

  it("round-trips a Custom stats query through storage", () => {
    const values = memoryStorage();
    const profile = catalog("convergence");
    profile.dataManifest.capabilities.classBudget = false;
    profile.classes = [{ name: "Custom stats", baseLevel: 0, baseTotal: 0,
      baseStats: { vig: 0, mnd: 0, end: 0, strStat: 0, dex: 0, intStat: 0, fai: 0, arc: 0 } }];
    const stop = persistProfileQueries();
    try {
      useDesktopStore.setState({ catalog: null, catalogStatus: "loading", profiles: [profile.dataManifest],
        request: defaultRequest, profileQueries: {}, notices: [] });
      useDesktopStore.getState().beginProfileSwitch("convergence");
      useDesktopStore.getState().setCatalog(profile);
      useDesktopStore.getState().patchRequest({ twoHanding: true, dex: 40 });
    } finally {
      stop();
    }
    try {
      useDesktopStore.setState({ catalog: null, catalogStatus: "loading", request: defaultRequest, profileQueries: {}, notices: [] });
      useDesktopStore.getState().beginProfileSwitch("convergence");
      const restored = useDesktopStore.getState();
      expect(restored.notices.map((notice) => notice.tone)).not.toContain("warning");
      expect(restored.request).toMatchObject({ profileId: "convergence", className: "Custom stats", twoHanding: true, dex: 40 });
      expect(values.has("tarnisheds-arsenal.query.v1.convergence")).toBe(true);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("saves only the loaded profile's query", () => {
    const values = memoryStorage();
    const stop = persistProfileQueries();
    try {
      useDesktopStore.setState({ catalog: null, catalogStatus: "loading", request: defaultRequest, profileQueries: {} });
      useDesktopStore.getState().setCatalog(catalog("vanilla"));
      useDesktopStore.getState().patchRequest({ dex: 31 });
      expect(JSON.parse(values.get("tarnisheds-arsenal.query.v1.vanilla")!).request.dex).toBe(31);
      useDesktopStore.getState().beginProfileSwitch("convergence");
      expect(values.has("tarnisheds-arsenal.query.v1.convergence")).toBe(false);
      expect(JSON.parse(values.get("tarnisheds-arsenal.query.v1.vanilla")!).request.dex).toBe(31);
    } finally {
      stop();
      vi.unstubAllGlobals();
    }
  });
});
