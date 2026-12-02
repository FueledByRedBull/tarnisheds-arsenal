import type {
  AffinityWatchPayloadDto,
  AffinityWatchJobStatusDto,
  CatalogDto,
  DataManifestDto,
  OptimizeRequestDto,
  PathJobStatusDto,
  PathPreviewDto,
  PathStepDto,
  SearchJobStatusDto,
  StartSearchResponseDto,
  ScalingDto,
  SolvedBuildDto,
  StanceDto,
  StanceMovesDto,
  UpgradePointDto,
  WeaponProfileDto,
} from "./types";
import { CUSTOM_STATS_CLASS, STARTING_CLASS_METADATA, upgradeCapForRow } from "./session";
import { errorMessage } from "./format";
import { objectiveMissingData, objectiveValue, supportedObjectives } from "./objectives";
import { requirementsError, stanceValue } from "./requirements";

type MockWeapon = {
  weaponId: number;
  name: string;
  affinity: string;
  weaponTypeName: string;
  requirements: WeaponProfileDto["requirements"];
  scaling: ScalingDto;
  isSomber: boolean;
};

const MOCK_WEAPONS: MockWeapon[] = [
  mockWeapon(100, "Uchigatana", "Blood", "Katana", 11, 13, scaling(0.61, 0.93, 0, 0, 0.44)),
  mockWeapon(101, "Uchigatana", "Occult", "Katana", 11, 13, scaling(0.21, 0.33, 0, 0, 1.39)),
  mockWeapon(102, "Uchigatana", "Keen", "Katana", 11, 13, scaling(0.25, 1.2)),
  mockWeapon(200, "Zweihander", "Standard", "Colossal Sword", 19, 11, scaling(0.7, 0.35)),
  mockWeapon(300, "Ancient Meteoric Ore Greatsword", "Unique", "Great Katana", 35, 10, scaling(1, 0.2, 0, 0, 0.6), true),
];

const MOCK_AOW_NAMES = ["Bloodhound's Step", "Seppuku"];

// Preview stance by weapon type; the greatsword lists no jumping attacks, so a jumping
// requirement drops it.
const MOCK_STANCE: Record<string, StanceDto> = {
  Katana: { oneHanded: stanceMoves(7, 14, 21, 11, 21), twoHanded: stanceMoves(8, 16, 24, 12.5, 24) },
  "Great Katana": { oneHanded: stanceMoves(12, 24, 36, null, null), twoHanded: stanceMoves(15, 30, 45, null, null) },
};

const PREVIEW_SOLVED_BUILDS: SolvedBuildDto[] = [
  previewBuild(100, "Uchigatana", "Blood", 700, 84, 854, 2205, 700, { strStat: 13, dex: 22, intStat: 9, fai: 8, arc: 60 }),
  previewBuild(101, "Uchigatana", "Occult", 670, 72, 817, 2111, 670, { strStat: 13, dex: 22, intStat: 9, fai: 8, arc: 60 }),
  previewBuild(102, "Uchigatana", "Keen", 640, 45, 781, 2016, 640, { strStat: 13, dex: 60, intStat: 9, fai: 8, arc: 8 }),
  previewBuild(300, "Ancient Meteoric Ore Greatsword", "Unique", 590, 0, 708, 1815, 590, { strStat: 35, dex: 10, intStat: 9, fai: 8, arc: 20 }, {
    isSomber: true,
    upgrade: 10,
    aowId: null,
    aowName: "White Light Charge",
  }),
];

function mockWeapon(
  weaponId: number,
  name: string,
  affinity: string,
  weaponTypeName: string,
  reqStr: number,
  reqDex: number,
  weaponScaling: ScalingDto,
  isSomber = false,
): MockWeapon {
  return {
    weaponId,
    name,
    affinity,
    weaponTypeName,
    requirements: { strStat: reqStr, dex: reqDex, intStat: 0, fai: 0, arc: 0 },
    scaling: weaponScaling,
    isSomber,
  };
}

function scaling(str: number, dex: number, int = 0, fai = 0, arc = 0): ScalingDto {
  return { str, dex, int, fai, arc };
}

function stanceMoves(light: number | null, heavy: number | null, chargedHeavy: number | null, jumpingLight: number | null, jumpingHeavy: number | null): StanceMovesDto {
  return { light, heavy, chargedHeavy, jumpingLight, jumpingHeavy };
}

function previewBuild(
  weaponId: number,
  weaponName: string,
  affinity: string,
  physicalAr: number,
  bleedBuildup: number,
  aowFirstHitDamage: number,
  aowFullSequenceDamage: number,
  score: number,
  stats: SolvedBuildDto["stats"],
  options: Partial<Pick<SolvedBuildDto, "isSomber" | "upgrade" | "aowId" | "aowName">> = {},
): SolvedBuildDto {
  const weapon = MOCK_WEAPONS.find((row) => row.name === weaponName && row.affinity === affinity);
  if (!weapon) throw new Error(`Preview build has no weapon fixture: ${weaponName} / ${affinity}`);
  const isSomber = options.isSomber ?? weapon.isSomber;
  return {
    weaponId,
    weaponName,
    weaponTypeName: weapon.weaponTypeName,
    affinity,
    isSomber,
    upgrade: options.upgrade ?? (isSomber ? 10 : 25),
    stats,
    requirements: weapon.requirements,
    effectiveScaling: weapon.scaling,
    ar: { physical: physicalAr, magic: 0, fire: 0, lightning: 0, holy: 0, total: physicalAr },
    aowId: options.aowId ?? 1,
    aowName: options.aowName === undefined ? "Seppuku" : options.aowName,
    bleedBuildup,
    bleedBuildupAdd: 0,
    frostBuildup: 0,
    poisonBuildup: 0,
    scarletRotBuildup: 0,
    sleepBuildup: 0,
    madnessBuildup: 0,
    deathBuildup: 0,
    aowFirstHitDamage,
    aowFullSequenceDamage,
    aowRoute: null,
    score,
    stance: MOCK_STANCE[weapon.weaponTypeName],
  };
}

let mockJobSequence = 0;

type MockJobStatus = {
  progress: { jobId: string } | null;
  finished: { jobId: string; cancelled: boolean; error: string | null } | null;
};
type Progress<S extends MockJobStatus> = NonNullable<S["progress"]>;
type Finished<S extends MockJobStatus> = NonNullable<S["finished"]>;

// Native workers notice a cancellation at their next checkpoint, not when it is requested.
const MOCK_CANCEL_DELAY_MS = 30;

// Mirrors the native JobRegistry: one job at a time, a second start before the first is
// terminal is rejected, and a cancellation only becomes terminal once the worker stops.
function mockJobRegistry<S extends MockJobStatus>(
  kind: string,
  prefix: string,
  emptyResult: Omit<Finished<S>, "jobId" | "cancelled" | "error">,
) {
  let job: S | null = null;
  let cancelRequested = false;
  const current = (args: Record<string, unknown> | undefined) => {
    const jobId = (args?.jobId as string | undefined) ?? "";
    return job?.progress?.jobId === jobId ? job : null;
  };
  const finish = (jobId: string, result: Partial<Finished<S>>, progress?: Partial<Progress<S>>) => {
    if (!job?.progress || job.progress.jobId !== jobId || job.finished) return;
    job = {
      progress: { ...job.progress, ...(cancelRequested ? {} : progress) },
      finished: { ...emptyResult, jobId, cancelled: cancelRequested, error: null, ...(cancelRequested ? {} : result) },
    } as S;
  };
  return {
    start(
      progress: Omit<Progress<S>, "jobId">,
      work: () => Promise<{ result: Partial<Finished<S>>; progress?: Partial<Progress<S>> }>,
    ): StartSearchResponseDto {
      if (job && !job.finished) {
        throw new Error(`${kind} job is already running. Stop or wait for it before starting another.`);
      }
      mockJobSequence += 1;
      const jobId = `browser-${prefix}-${mockJobSequence}`;
      cancelRequested = false;
      job = { progress: { ...progress, jobId }, finished: null } as S;
      // Native work runs on a worker thread: the job stays running at least until a later task.
      setTimeout(() => void work().then(
        (done) => finish(jobId, done.result, done.progress),
        (error) => finish(jobId, { error: errorMessage(error) } as Partial<Finished<S>>),
      ), 0);
      return { jobId };
    },
    status: current,
    cancel(args: Record<string, unknown> | undefined): boolean {
      const running = current(args);
      if (!running?.progress || running.finished) return false;
      cancelRequested = true;
      const { jobId } = running.progress;
      setTimeout(() => finish(jobId, {}), MOCK_CANCEL_DELAY_MS);
      return true;
    },
  };
}

const searchJobs = mockJobRegistry<SearchJobStatusDto>("search", "search", { rows: [], setups: 0 });
const pathJobs = mockJobRegistry<PathJobStatusDto>("path", "path", { paths: [] });
const affinityJobs = mockJobRegistry<AffinityWatchJobStatusDto>("affinity watch", "affinity", { payload: null });

async function mockStartSearch(args: Record<string, unknown> | undefined): Promise<StartSearchResponseDto> {
  const request = (args?.request as OptimizeRequestDto | undefined) ?? null;
  // The core refuses an objective the profile's data cannot rank before it searches.
  if (request) {
    const manifest = mockDataManifest(request.profileId);
    const missing = objectiveMissingData(request.objective, manifest.capabilities);
    if (missing) throw new Error(`${manifest.profile.displayName} does not provide ${missing}`);
    const requirementError = requirementsError(request);
    if (requirementError) throw new Error(requirementError);
    if (request.requirements?.minBleedBuildup != null && !manifest.capabilities.statusBuildup) {
      throw new Error(`${manifest.profile.displayName} does not provide status-buildup data`);
    }
  }
  const total = await mockSearchCombinationCount(request);
  return searchJobs.start({ checked: 0, total, eligible: 0, bestScore: 0, elapsedMs: 0 }, async () => {
    const rows = await mockRows(request);
    return {
      result: { rows, setups: total },
      progress: { checked: total, eligible: rows.length, bestScore: rows[0]?.score ?? 0 },
    };
  });
}

function mockStartPathPreview(args: Record<string, unknown> | undefined): StartSearchResponseDto {
  const requests = ((args?.request as {
    requests?: Array<{ base: OptimizeRequestDto; solved: SolvedBuildDto; levelsAhead: number; title: string }>;
  } | undefined)?.requests) ?? [];
  const total = Math.max(requests.reduce((sum, request) => sum + request.levelsAhead + 1, 0), 1);
  const first = requests[0];
  return pathJobs.start(
    { checked: 0, total, title: first?.title ?? "Selected", level: first?.base.characterLevel ?? 0 },
    async () => ({
      result: { paths: await Promise.all(requests.map((request) => mockPathPreview({ request }))) },
      progress: { checked: total },
    }),
  );
}

function mockStartAffinityWatch(args: Record<string, unknown> | undefined): StartSearchResponseDto {
  const request = args?.request as {
    base?: OptimizeRequestDto;
    solved?: SolvedBuildDto;
    levelsAhead?: number;
  } | undefined;
  const total = Math.max((request?.levelsAhead ?? 0) + 1, 1);
  return affinityJobs.start(
    { checked: 0, total, affinity: request?.solved?.affinity ?? "Standard", level: request?.base?.characterLevel ?? 0 },
    async () => ({ result: { payload: await mockAffinityWatch(args) }, progress: { checked: total } }),
  );
}

export async function mockInvoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  switch (command) {
    case "get_profiles":
      return [mockDataManifest("vanilla"), mockDataManifest("convergence")] as T;
    case "get_catalog":
      return await mockCatalog((args?.profileId as string | undefined) ?? "vanilla") as T;
    case "get_weapon_profile":
      return await mockWeaponProfile(args) as T;
    case "start_search":
      return await mockStartSearch(args) as T;
    case "cancel_search":
      return searchJobs.cancel(args) as T;
    case "get_search_status":
      return searchJobs.status(args) as T;
    case "solve_build":
      return await mockSolveBuild(args) as T;
    case "ar_bleed_frontier": {
      // Explicit browser-preview fixtures; native results are calculated by the core.
      const { solved } = args?.request as { solved: SolvedBuildDto };
      return [0, 1, 3, 5].map((loss, index) => ({
        result: { ...solved,
          ar: { ...solved.ar, total: solved.ar.total * (1 - loss / 100) },
          bleedBuildup: solved.bleedBuildup + index * 5,
          stats: { ...solved.stats, dex: solved.stats.dex - index, arc: solved.stats.arc + index },
        },
        arLoss: solved.ar.total * loss / 100, arLossPercent: loss,
        minimumArLossBps: loss * 100, bleedGain: index * 5,
      })) as T;
    }
    case "build_upgrade_series":
      return await mockUpgradeSeries(args) as T;
    case "compatible_aow_names_for_affinity":
      return await mockCompatibleAowNamesForAffinity() as T;
    case "start_path_preview":
      return mockStartPathPreview(args) as T;
    case "cancel_path_preview":
      return pathJobs.cancel(args) as T;
    case "get_path_preview_status":
      return pathJobs.status(args) as T;
    case "start_affinity_watch":
      return mockStartAffinityWatch(args) as T;
    case "cancel_affinity_watch":
      return affinityJobs.cancel(args) as T;
    case "get_affinity_watch_status":
      return affinityJobs.status(args) as T;
    default:
      throw new Error(`Unknown command ${command}`);
  }
}

// A subset of the Convergence 3.0.3.0 class catalog (classes.csv), then the exact-stat entry.
const MOCK_CONVERGENCE_CLASSES = [
  { name: "Retainer", baseLevel: 9, baseTotal: 88,
    baseStats: { vig: 15, mnd: 10, end: 11, strStat: 14, dex: 13, intStat: 9, fai: 9, arc: 7 } },
  { name: "Glint Sorcerer", baseLevel: 6, baseTotal: 85,
    baseStats: { vig: 9, mnd: 15, end: 9, strStat: 8, dex: 10, intStat: 20, fai: 7, arc: 7 } },
  { name: "Prisoner", baseLevel: 1, baseTotal: 80,
    baseStats: { vig: 10, mnd: 10, end: 10, strStat: 10, dex: 10, intStat: 10, fai: 10, arc: 10 } },
  { name: CUSTOM_STATS_CLASS, baseLevel: 0, baseTotal: 0,
    baseStats: { vig: 0, mnd: 0, end: 0, strStat: 0, dex: 0, intStat: 0, fai: 0, arc: 0 } },
];

async function mockCatalog(profileId = "vanilla"): Promise<CatalogDto> {
  const dataManifest = mockDataManifest(profileId);
  const weaponTypeOptions = uniqueSorted(MOCK_WEAPONS.map((weapon) => weapon.weaponTypeName))
    .map((label) => ({ key: label, label }));
  return {
    weaponNames: uniqueSorted(MOCK_WEAPONS.map((weapon) => weapon.name)),
    classes: profileId === "convergence" ? MOCK_CONVERGENCE_CLASSES : STARTING_CLASS_METADATA,
    weaponTypeOptions,
    aowNames: MOCK_AOW_NAMES,
    affinityNames: uniqueSorted(MOCK_WEAPONS.map((weapon) => weapon.affinity)),
    objectiveIds: supportedObjectives(dataManifest.capabilities),
    somberFilters: ["all", "standard_only", "somber_only"],
    filterDimensions: [
      { id: "weapon_family", label: "Weapon Family", options: uniqueSorted(MOCK_WEAPONS.map((row) => row.name)).map((label, index) => ({ id: `weapon:${index}`, label, count: 1 })) },
      { id: "weapon_type", label: "Weapon Type", options: weaponTypeOptions.map((entry, index) => ({ id: `weapon-type:${index}`, label: entry.label, count: new Set(MOCK_WEAPONS.filter((row) => row.weaponTypeName === entry.label).map((row) => row.name)).size })) },
      { id: "affinity", label: "Affinity", options: uniqueSorted(MOCK_WEAPONS.map((row) => row.affinity)).map((label, index) => ({ id: `affinity:${index}`, label, count: MOCK_WEAPONS.filter((row) => row.affinity === label).length })) },
      { id: "aow", label: "Ash of War", options: MOCK_AOW_NAMES.map((label, index) => ({ id: `aow:${index}`, label, count: MOCK_WEAPONS.length })) },
      { id: "reinforcement", label: "Reinforcement", options: [{ id: "reinforcement:standard", label: "Standard", count: MOCK_WEAPONS.filter((row) => !row.isSomber).length }, { id: "reinforcement:somber", label: "Somber", count: MOCK_WEAPONS.filter((row) => row.isSomber).length }] },
    ],
    dataManifest,
  };
}

function mockDataManifest(profileId = "vanilla"): DataManifestDto {
  const convergence = profileId === "convergence";
  return {
    schemaVersion: 6,
    datasetVersion: convergence ? "convergence-3.0.3.0-r4" : "vanilla-1.17.2-r2",
    modelVersion: "aow-routes-effects-v9/exact-v3",
    id: convergence ? "convergence-3.0.3.0-r4" : "vanilla-1.17.2-r2",
    label: convergence ? "The Convergence dataset - 3.0.3.0" : "Vanilla dataset - 1.17.2",
    appVersion: convergence ? "1.17.1" : "1.17.2",
    source: "regulation.bin",
    profile: {
      id: profileId,
      displayName: convergence ? "The Convergence" : "Vanilla",
      gameVersion: convergence ? "1.17.1" : "1.17.2",
      modVersion: convergence ? "3.0.3.0" : null,
    },
    capabilities: {
      classBudget: true,
      statusBuildup: true,
      aowDamage: true,
      aowRoutes: true,
    },
    rules: {
      standardMaxUpgrade: convergence ? 15 : 25,
      somberMaxUpgrade: convergence ? 15 : 10,
      separateUpgradeCaps: !convergence,
      scadutreeScaling: true,
      // Mock copy of the native table, which the app reads from this DTO field.
      scadutreeAttackMultipliers: [1, 1.1, 1.2, 1.25, 1.3, 1.35, 1.425, 1.5, 1.55, 1.6, 1.65,
        1.75, 1.85, 1.875, 1.9, 1.925, 1.95, 1.975, 2, 2.025, 2.05],
      zeroAttackElementUsesWeaponScaling: false,
      extendedScalingGrades: convergence,
      statusBuildupScales: !convergence,
    },
  };
}

async function mockWeaponProfile(args: Record<string, unknown> | undefined): Promise<WeaponProfileDto> {
  const request = args?.request as { profileId?: string; weaponName: string; affinity: string | null };
  const matches = MOCK_WEAPONS.filter((row) =>
    row.name === request.weaponName && (!request.affinity || row.affinity === request.affinity),
  );
  const first = matches[0];
  const requirements = matches.reduce(
    (current, row) => ({
      strStat: Math.max(current.strStat, row.requirements.strStat),
      dex: Math.max(current.dex, row.requirements.dex),
      intStat: Math.max(current.intStat, row.requirements.intStat),
      fai: Math.max(current.fai, row.requirements.fai),
      arc: Math.max(current.arc, row.requirements.arc),
    }),
    { strStat: 0, dex: 0, intStat: 0, fai: 0, arc: 0 },
  );
  const rules = mockDataManifest(request.profileId).rules;
  const maxUpgrade = first?.isSomber ? rules.somberMaxUpgrade : rules.standardMaxUpgrade;
  return {
    requirements,
    canChangeAow: first?.name !== "Ancient Meteoric Ore Greatsword",
    nativeSkillName: first?.name === "Ancient Meteoric Ore Greatsword" ? "White Light Charge" : null,
    maxUpgrade,
    isSomber: first?.isSomber ?? false,
    disablesTwoHandBonus: false,
    forcesTwoHanding: false,
    weight: first?.name === "Pulley Bow" ? 5 : 7,
    moveCount: 5,
    oneHandedPoise: { light: "5", heavy: "10", chargedHeavy: "30", jumpingLight: "7.5", jumpingHeavy: "20" },
    twoHandedPoise: { light: "6.5", heavy: "11", chargedHeavy: "33", jumpingLight: "9.75", jumpingHeavy: "22" },
    affinities: uniqueSorted(MOCK_WEAPONS.filter((row) => row.name === request.weaponName).map((row) => row.affinity)),
    compatibleAows: await mockCompatibleAowNames({ request }),
  };
}

async function mockCompatibleAowNamesForAffinity(): Promise<string[]> {
  return MOCK_AOW_NAMES;
}

async function mockCompatibleAowNames(args: Record<string, unknown> | undefined): Promise<string[]> {
  const request = args?.request as { weaponName?: string | null; affinity?: string | null } | undefined;
  if (!request?.weaponName) return MOCK_AOW_NAMES;
  const weapon = MOCK_WEAPONS.find((row) =>
    row.name === request.weaponName && (!request.affinity || row.affinity === request.affinity)
  );
  return weapon?.name === "Ancient Meteoric Ore Greatsword" ? ["White Light Charge"] : MOCK_AOW_NAMES;
}

// Convergence rows use that profile's single upgrade cap; their skill damage stays zero in this preview.
function previewRows(request: OptimizeRequestDto | null): SolvedBuildDto[] {
  if (request?.profileId !== "convergence") return PREVIEW_SOLVED_BUILDS;
  const { standardMaxUpgrade } = mockDataManifest("convergence").rules;
  return PREVIEW_SOLVED_BUILDS.map((row) => ({ ...row, upgrade: standardMaxUpgrade, aowFirstHitDamage: 0, aowFullSequenceDamage: 0 }));
}

async function mockSearchCombinationCount(request: OptimizeRequestDto | null): Promise<number> {
  const upgradeCount = previewRows(request).filter((row) => matchesPreviewRow(row, request)).reduce((total, row) => {
    if (!request) return total + 26;
    if (request.exactUpgrade) return total + 1;
    const cap = upgradeCapForRow(row, request, mockDataManifest(request.profileId).rules.separateUpgradeCaps);
    return total + Math.max(Number(cap) + 1, 1);
  }, 0);
  return Math.max(upgradeCount, 1);
}

async function mockRows(request: OptimizeRequestDto | null): Promise<SolvedBuildDto[]> {
  const topK = Math.min(Math.max(Number(request?.topK ?? 25), 1), 500);
  const objective = request?.objective ?? "max_ar";
  const { minBleedBuildup = null, minAr = null } = request?.requirements ?? {};
  // Each preview loadout has one allocation, so a floor keeps or drops the whole loadout.
  return previewRows(request)
    .filter((row) => matchesPreviewRow(row, request))
    .filter((row) => (minBleedBuildup === null || row.bleedBuildup >= minBleedBuildup) && (minAr === null || row.ar.total >= minAr))
    .sort((left, right) => objectiveValue(right, objective) - objectiveValue(left, objective))
    .slice(0, topK);
}

async function mockSolveBuild(args: Record<string, unknown> | undefined): Promise<SolvedBuildDto | null> {
  const request = args?.request as {
    base?: OptimizeRequestDto;
    weaponName?: string;
    affinity?: string | null;
    aowName?: string | null;
  } | undefined;
  if (!request?.weaponName) {
    return null;
  }
  // Like the native pin, solving one chosen loadout drops the search requirements.
  const rows = await mockRows({
    ...request.base,
    weaponName: request.weaponName,
    affinity: request.affinity ?? request.base?.affinity ?? null,
    aowName: request.aowName ?? request.base?.aowName ?? null,
    topK: 1,
    requirements: undefined,
  } as OptimizeRequestDto);
  return rows[0] ?? null;
}

function matchesPreviewRow(row: SolvedBuildDto, request: OptimizeRequestDto | null): boolean {
  if (!request) return true;
  if (request.weaponName && row.weaponName !== request.weaponName) return false;
  if (request.affinity && row.affinity !== request.affinity) return false;
  if (request.aowName && row.aowName !== request.aowName) return false;
  if (request.weaponTypeKey && row.weaponTypeName !== request.weaponTypeKey) return false;
  if (request.somberFilter === "somber_only" && !row.isSomber) return false;
  if (request.somberFilter === "standard_only" && row.isSomber) return false;
  // The stance requirement filters weapons before the search, like the native one.
  const stance = request.requirements?.stance;
  if (stance && (stanceValue(row, stance.stanceMove, stance.twoHanded) ?? 0) < stance.min) return false;
  const typeId = `weapon-type:${uniqueSorted(MOCK_WEAPONS.map((weapon) => weapon.weaponTypeName)).indexOf(row.weaponTypeName ?? "")}`;
  const affinityId = `affinity:${uniqueSorted(MOCK_WEAPONS.map((weapon) => weapon.affinity)).indexOf(row.affinity)}`;
  for (const [dimension, id] of [["weapon_type", typeId], ["affinity", affinityId]] as const) {
    const excluded = request.filters.entries
      .filter((entry) => entry.dimension === dimension && entry.mode === "exclude")
      .map((entry) => entry.id);
    if (excluded.includes(id)) return false;
    const included = request.filters.entries
      .filter((entry) => entry.dimension === dimension && entry.mode === "include")
      .map((entry) => entry.id);
    if (included.length && !included.includes(id)) return false;
  }
  const cap = upgradeCapForRow(row, request, mockDataManifest(request.profileId).rules.separateUpgradeCaps);
  if (request.exactUpgrade && row.upgrade !== cap) return false;
  if (!request.exactUpgrade && row.upgrade > cap) return false;
  return true;
}

async function mockUpgradeSeries(args: Record<string, unknown> | undefined): Promise<UpgradePointDto[]> {
  const request = args?.request as {
    base?: OptimizeRequestDto;
    solved?: SolvedBuildDto;
    maxUpgrade?: number;
  } | undefined;
  const row = request?.solved;
  const maxUpgrade = Number(request?.maxUpgrade ?? 12);
  if (!row) {
    return [];
  }
  const objective = request?.base?.objective ?? "max_ar";
  return Array.from({ length: maxUpgrade + 1 }, (_, upgrade) => ({
    upgrade,
    metric: fixed1(objectiveValue(row, objective) * Math.max(0.35, upgrade / Math.max(maxUpgrade, 1))),
  }));
}

// Browser-preview paths follow the game's usual stat curve (slow to 18, steady to 60, then
// softening at 80) so runs, soft caps and respecs look like native ones. The values are
// illustrative; native paths come from the core.
const PATH_STAT_KEYS = ["strStat", "dex", "intStat", "fai", "arc"] as const;
const PATH_STAT_IDS = ["str", "dex", "int", "fai", "arc"] as const;
const PATH_CURVE = [[1, 0, 1.2], [18, 25, -1.2], [60, 75, 1], [80, 90, 1], [99, 100, 1]] as const;

function mockStatCurve(value: number): number {
  for (let index = 1; index < PATH_CURVE.length; index += 1) {
    const [from, fromGrowth, exponent] = PATH_CURVE[index - 1];
    const [to, toGrowth] = PATH_CURVE[index];
    if (value > to) continue;
    const ratio = Math.max(0, (value - from) / (to - from));
    const shaped = exponent > 0 ? ratio ** exponent : 1 - (1 - ratio) ** -exponent;
    return fromGrowth + (toGrowth - fromGrowth) * shaped;
  }
  return 100;
}

function mockPathModel(solved: SolvedBuildDto, objective: OptimizeRequestDto["objective"]) {
  const weights = PATH_STAT_IDS.map((id) => solved.effectiveScaling?.[id] ?? 0);
  const raw = (stats: number[]) => 1 + stats.reduce((sum, value, index) => sum + weights[index] * mockStatCurve(value) / 100, 0);
  const scale = objectiveValue(solved, objective) / raw(PATH_STAT_KEYS.map((key) => solved.stats[key]));
  return { weights, score: (stats: number[]) => raw(stats) * scale };
}

function describeMockChange(previous: number[], next: number[]): string | null {
  const changed = next.map((value, index) => value - previous[index]).flatMap((delta, index) => (delta ? [[index, delta]] : []));
  if (!changed.length) return null;
  return changed.length === 1 && changed[0][1] === 1 ? PATH_STAT_IDS[changed[0][0]] : "respec";
}

// The best split of `budget` points over the five stats, each within its floor and 99.
function bestMockAllocation(weights: number[], floors: number[], budget: number): number[] {
  const best = Array.from({ length: PATH_STAT_KEYS.length + 1 }, () => new Map<number, { value: number; stats: number[] }>());
  best[0].set(0, { value: 0, stats: [] });
  for (let index = 0; index < PATH_STAT_KEYS.length; index += 1) {
    for (const [spent, entry] of best[index]) {
      for (let value = floors[index]; value <= 99 && spent + value <= budget; value += 1) {
        const next = entry.value + weights[index] * mockStatCurve(value);
        const current = best[index + 1].get(spent + value);
        if (!current || next > current.value + 1e-9) best[index + 1].set(spent + value, { value: next, stats: [...entry.stats, value] });
      }
    }
  }
  return best[PATH_STAT_KEYS.length].get(budget)?.stats ?? floors;
}

async function mockPathPreview(args: Record<string, unknown> | undefined): Promise<PathPreviewDto> {
  const request = args?.request as {
    base?: OptimizeRequestDto;
    solved?: SolvedBuildDto;
    levelsAhead?: number;
    title?: string;
    mode?: string;
  } | undefined;
  const base = request?.base;
  const solved = request?.solved;
  if (!base || !solved) {
    throw new Error("Path preview requires a base request and solved build.");
  }
  const levelsAhead = Math.max(0, Math.trunc(Number(request?.levelsAhead ?? 0)));
  const { weights, score } = mockPathModel(solved, base.objective);
  const start = PATH_STAT_KEYS.map((key) => solved.stats[key]);
  const floors = PATH_STAT_KEYS.map((key) => Math.max(base[key], solved.requirements?.[key] ?? 0));
  const startBudget = start.reduce((sum, value) => sum + value, 0);
  const steps: PathStepDto[] = [];
  let previous = start;
  for (let offset = 0; offset <= levelsAhead; offset += 1) {
    let stats = previous;
    if (request?.mode === "optimum_envelope") {
      stats = bestMockAllocation(weights, floors, startBudget + offset);
    } else if (offset > 0) {
      // No respec: each level's point goes where it adds the most, in stat order on a tie.
      const gains = previous.map((value, index) => (value < 99 ? weights[index] * (mockStatCurve(value + 1) - mockStatCurve(value)) : -1));
      const pick = gains.indexOf(Math.max(...gains));
      stats = previous.map((value, index) => (index === pick ? value + 1 : value));
    }
    steps.push(mockPathStep(base.characterLevel + offset, stats, fixed1(score(stats)), describeMockChange(previous, stats)));
    previous = stats;
  }
  return { title: request?.title ?? "Path", solved, steps };
}

function mockPathStep(level: number, stats: number[], metric: number, addedStat: string | null): PathStepDto {
  return {
    level,
    stats: { strStat: stats[0], dex: stats[1], intStat: stats[2], fai: stats[3], arc: stats[4] },
    metric,
    addedStat,
    requirementGap: 0,
  };
}

async function mockAffinityWatch(args: Record<string, unknown> | undefined): Promise<AffinityWatchPayloadDto> {
  const request = args?.request as {
    base?: OptimizeRequestDto;
    solved?: SolvedBuildDto;
    levelsAhead?: number;
  } | undefined;
  const base = request?.base;
  const solved = request?.solved;
  if (!base || !solved) {
    return { lines: [], breakpoints: [] };
  }
  // Each affinity levels its own preview build a point at a time, so every line starts at that
  // build's ranked value; a breakpoint is where the best affinity changes.
  const levelsAhead = Math.max(0, Math.trunc(Number(request.levelsAhead ?? 0)));
  const lines = await Promise.all(PREVIEW_SOLVED_BUILDS.filter((row) => row.weaponName === solved.weaponName).map(async (row) => {
    const path = await mockPathPreview({ request: { base, solved: row, levelsAhead, mode: "no_respec" } });
    const points = path.steps.map((step) => ({ level: step.level, metric: step.metric }));
    const last = path.steps.at(-1);
    return {
      affinity: row.affinity,
      points,
      startMetric: points[0]?.metric ?? null,
      endMetric: points.at(-1)?.metric ?? null,
      finalBuild: last ? { ...row, stats: last.stats, score: last.metric ?? row.score } : row,
    };
  }));
  lines.sort((left, right) => (right.endMetric ?? -Infinity) - (left.endMetric ?? -Infinity));
  const breakpoints: AffinityWatchPayloadDto["breakpoints"] = [];
  let leader: (typeof lines)[number] | null = null;
  for (let index = 0; index < (lines[0]?.points.length ?? 0); index += 1) {
    const best: (typeof lines)[number] = lines.reduce((top, line) =>
      (line.points[index].metric ?? -Infinity) > (top.points[index].metric ?? -Infinity) ? line : top);
    if (leader && best !== leader) {
      const outgoing = leader.points[index].metric;
      const incoming = best.points[index].metric;
      const lead = outgoing !== null && incoming !== null ? fixed1(incoming - outgoing) : null;
      const leadPercent = lead !== null && outgoing ? fixed1(lead / Math.abs(outgoing) * 100) : null;
      breakpoints.push({
        level: best.points[index].level,
        outgoingAffinity: leader.affinity,
        incomingAffinity: best.affinity,
        outgoingMetric: outgoing,
        incomingMetric: incoming,
        lead,
        leadPercent,
        quality: lead === null ? "unknown" : lead === 0 ? "tie" : (leadPercent ?? 0) < 1 ? "narrow" : "clear",
      });
    }
    leader = best;
  }
  return { lines, breakpoints };
}

function fixed1(value: number): number {
  return Number(value.toFixed(1));
}

function uniqueSorted(values: string[]): string[] {
  return Array.from(new Set(values.filter(Boolean))).sort((left, right) => left.localeCompare(right));
}
