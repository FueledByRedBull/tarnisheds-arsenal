import { COMBAT_STAT_KEYS, COMBAT_STATS, combatStatsOf, EIGHT_STAT_KEYS, noStatLocks, statLocksAt } from "./combat-stats";
import { withRequirements } from "./requirements";
import {
  CatalogDto,
  ClassMetadataDto,
  EightStatsDto,
  OptimizeRequestDto,
  ProfileRulesDto,
  SolvedBuildDto,
  StableFilterEntryDto,
} from "./types";

/** Each combat stat the build sets differently from the entered stats, as "DEX 15 → 22". */
export function respecChanges(row: SolvedBuildDto, request: OptimizeRequestDto): string[] {
  return COMBAT_STATS.flatMap(({ key, label }) => row.stats[key] === request[key] ? [] : [`${label} ${request[key]} → ${row.stats[key]}`]);
}

export function replaceFilterEntries(
  entries: StableFilterEntryDto[],
  dimension: "weapon_type" | "affinity",
  ids: string[],
  excludedIds: string[],
): StableFilterEntryDto[] {
  return [
    ...entries.filter((entry) => entry.dimension !== dimension),
    ...ids.map((id) => ({ dimension, id, mode: "include" as const })),
    ...excludedIds.map((id) => ({ dimension, id, mode: "exclude" as const })),
  ];
}

/** Picking a weapon drops the weapon-type and affinity filters that could exclude it. */
export function clearTypeAndAffinityFilters(entries: StableFilterEntryDto[]): StableFilterEntryDto[] {
  return replaceFilterEntries(replaceFilterEntries(entries, "weapon_type", [], []), "affinity", [], []);
}

export const STARTING_CLASS_METADATA: ClassMetadataDto[] = [
  {
    name: "Vagabond",
    baseLevel: 9,
    baseTotal: 88,
    baseStats: { vig: 15, mnd: 10, end: 11, strStat: 14, dex: 13, intStat: 9, fai: 9, arc: 7 },
  },
  {
    name: "Warrior",
    baseLevel: 8,
    baseTotal: 87,
    baseStats: { vig: 11, mnd: 12, end: 11, strStat: 10, dex: 16, intStat: 10, fai: 8, arc: 9 },
  },
  {
    name: "Hero",
    baseLevel: 7,
    baseTotal: 86,
    baseStats: { vig: 14, mnd: 9, end: 12, strStat: 16, dex: 9, intStat: 7, fai: 8, arc: 11 },
  },
  {
    name: "Bandit",
    baseLevel: 5,
    baseTotal: 84,
    baseStats: { vig: 10, mnd: 11, end: 10, strStat: 9, dex: 13, intStat: 9, fai: 8, arc: 14 },
  },
  {
    name: "Astrologer",
    baseLevel: 6,
    baseTotal: 85,
    baseStats: { vig: 9, mnd: 15, end: 9, strStat: 8, dex: 12, intStat: 16, fai: 7, arc: 9 },
  },
  {
    name: "Prophet",
    baseLevel: 7,
    baseTotal: 86,
    baseStats: { vig: 10, mnd: 14, end: 8, strStat: 11, dex: 10, intStat: 7, fai: 16, arc: 10 },
  },
  {
    name: "Samurai",
    baseLevel: 9,
    baseTotal: 88,
    baseStats: { vig: 12, mnd: 11, end: 13, strStat: 12, dex: 15, intStat: 9, fai: 8, arc: 8 },
  },
  {
    name: "Prisoner",
    baseLevel: 9,
    baseTotal: 88,
    baseStats: { vig: 11, mnd: 12, end: 11, strStat: 11, dex: 14, intStat: 14, fai: 6, arc: 9 },
  },
  {
    name: "Confessor",
    baseLevel: 10,
    baseTotal: 89,
    baseStats: { vig: 10, mnd: 13, end: 10, strStat: 12, dex: 12, intStat: 9, fai: 14, arc: 9 },
  },
  {
    name: "Wretch",
    baseLevel: 1,
    baseTotal: 80,
    baseStats: { vig: 10, mnd: 10, end: 10, strStat: 10, dex: 10, intStat: 10, fai: 10, arc: 10 },
  },
  {
    name: "Idus Knight",
    baseLevel: 7,
    baseTotal: 86,
    baseStats: { vig: 10, mnd: 12, end: 11, strStat: 13, dex: 15, intStat: 8, fai: 11, arc: 6 },
  },
  {
    name: "Heavy Knight",
    baseLevel: 10,
    baseTotal: 89,
    baseStats: { vig: 14, mnd: 8, end: 17, strStat: 15, dex: 11, intStat: 7, fai: 8, arc: 9 },
  },
];

export const CUSTOM_STATS_CLASS = "Custom stats";

/** The class a new query starts from, where the profile has it. */
export const DEFAULT_CLASS_NAME = "Samurai";

/** Custom stats, and any profile without class budgets, evaluates the entered stats exactly. */
export function usesFixedStats(catalog: CatalogDto | null, className: string): boolean {
  return catalog?.dataManifest.capabilities.classBudget === false || className === CUSTOM_STATS_CLASS;
}

/** Vanilla classes that ship only with the paid Tarnished Pack. */
const TARNISHED_PACK_CLASSES = new Set(["Idus Knight", "Heavy Knight"]);

export function classLabel(catalog: CatalogDto | null, className: string): string {
  return catalog?.dataManifest.profile.id === "vanilla" && TARNISHED_PACK_CLASSES.has(className)
    ? `${className} (Tarnished Pack)`
    : className;
}

export function classOptions(catalog: CatalogDto | null): ClassMetadataDto[] {
  return catalog?.classes.length ? catalog.classes : STARTING_CLASS_METADATA;
}

/** Whether a class is known before any catalog loads: Vanilla's built-in classes and Custom stats. */
export function knownWithoutCatalog(className: string): boolean {
  return className === CUSTOM_STATS_CLASS || STARTING_CLASS_METADATA.some((entry) => entry.name === className);
}

export function classMeta(catalog: CatalogDto | null, className: string): ClassMetadataDto {
  // A mod's own class renders before its catalog loads; setCatalog then reconciles it.
  if (!catalog && !STARTING_CLASS_METADATA.some((entry) => entry.name === className)) {
    return { name: className, baseLevel: 0, baseTotal: 0,
      baseStats: { vig: 0, mnd: 0, end: 0, strStat: 0, dex: 0, intStat: 0, fai: 0, arc: 0 } };
  }
  const found = classOptions(catalog).find((entry) => entry.name === className);
  if (found) {
    return found;
  }
  throw new Error(`Unknown starting class: ${className}`);
}

export function currentStatTotal(request: OptimizeRequestDto): number {
  return EIGHT_STAT_KEYS.reduce((total, key) => total + Number(request[key]), 0);
}

export function derivedLevel(catalog: CatalogDto | null, request: OptimizeRequestDto): number {
  const meta = classMeta(catalog, request.className);
  return meta.baseLevel + (currentStatTotal(request) - meta.baseTotal);
}

export function startingClassLevel(meta: ClassMetadataDto, targets: EightStatsDto): number {
  return meta.baseLevel + EIGHT_STAT_KEYS.reduce(
    (levels, key) => levels + Math.max(targets[key] - meta.baseStats[key], 0),
    0,
  );
}

export function optimalStartingClass(
  catalog: CatalogDto | null,
  targets: EightStatsDto,
  currentClassName: string,
): ClassMetadataDto {
  // Custom stats has no class floor to optimize against.
  return classOptions(catalog).filter((entry) => entry.name !== CUSTOM_STATS_CLASS).reduce((best, candidate) => {
    const candidateLevel = startingClassLevel(candidate, targets);
    const bestLevel = startingClassLevel(best, targets);
    if (candidateLevel < bestLevel) return candidate;
    if (candidateLevel === bestLevel && candidate.name === currentClassName) return candidate;
    return best;
  });
}

/**
 * The level budget. With exact stats in use, a locked stat's points cannot move, so it counts
 * at its locked value instead of its floor.
 */
export function budgetSnapshot(catalog: CatalogDto | null, request: OptimizeRequestDto, useLockedStats = false) {
  const meta = classMeta(catalog, request.className);
  const level = derivedLevel(catalog, request);
  const total = meta.baseTotal + (level - meta.baseLevel);
  const floorSum = request.vig + request.mnd + request.end + COMBAT_STATS.reduce((sum, stat) => {
    const locked = useLockedStats ? request[stat.lock] : null;
    return sum + (locked ?? Math.max(meta.baseStats[stat.key], request[stat.minimum]));
  }, 0);
  return {
    level,
    baseLevel: meta.baseLevel,
    total,
    levelUps: Math.max(0, level - meta.baseLevel),
    redistributable: Math.max(0, total - floorSum),
  };
}

/** The lowest and highest level a class can enter with these VIG, MND and END. */
export function levelRange(catalog: CatalogDto | null, request: OptimizeRequestDto): { min: number; max: number } {
  const meta = classMeta(catalog, request.className);
  const fixed = request.vig + request.mnd + request.end;
  const combatBase = COMBAT_STATS.reduce((sum, stat) => sum + meta.baseStats[stat.key], 0);
  const level = (total: number) => meta.baseLevel + total - meta.baseTotal;
  return { min: level(fixed + combatBase), max: level(fixed + 99 * COMBAT_STATS.length) };
}

/**
 * The STR to ARC values that reach a target level. Level is the stat total, and Search spends
 * every STR to ARC point anew, so only the total matters to it. Added points go one at a time
 * to the lowest combat stat; removed points come one at a time from the highest stat above its
 * class base. VIG, MND and END stay as entered. The target is limited to `levelRange`.
 */
export function levelPatch(catalog: CatalogDto | null, request: OptimizeRequestDto, target: number): Partial<OptimizeRequestDto> {
  const meta = classMeta(catalog, request.className);
  const range = levelRange(catalog, request);
  let delta = clamp(Math.trunc(target), range.min, range.max) - derivedLevel(catalog, request);
  const stats = combatStatsOf(request);
  while (delta !== 0) {
    const candidates = COMBAT_STAT_KEYS.filter((key) => delta > 0 ? stats[key] < 99 : stats[key] > meta.baseStats[key]);
    const pick = candidates.reduce((best, key) => (delta > 0 ? stats[key] < stats[best] : stats[key] > stats[best]) ? key : best);
    stats[pick] += Math.sign(delta);
    delta -= Math.sign(delta);
  }
  return stats;
}

/**
 * The eight stats after switching to another class: entered values are kept, and any below
 * the new class's base value rise to it.
 */
export function classSwitchStats(meta: ClassMetadataDto, request: EightStatsDto): EightStatsDto {
  return Object.fromEntries(EIGHT_STAT_KEYS.map((key) => [key, Math.max(meta.baseStats[key], request[key])])) as unknown as EightStatsDto;
}

export function buildOptimizeRequest(
  catalog: CatalogDto | null,
  uiRequest: OptimizeRequestDto,
  useLockedStats = true,
): OptimizeRequestDto {
  const meta = classMeta(catalog, uiRequest.className);
  // Empty requirements are left out, so the request keeps the identity it had without them.
  if (usesFixedStats(catalog, uiRequest.className)) {
    return withRequirements({
      ...uiRequest,
      characterLevel: currentStatTotal(uiRequest),
      ...statLocksAt(uiRequest),
    }, uiRequest.requirements);
  }
  return withRequirements({
    ...uiRequest,
    characterLevel: derivedLevel(catalog, uiRequest),
    ...combatStatsOf(meta.baseStats),
    ...(useLockedStats ? {} : noStatLocks()),
  }, uiRequest.requirements);
}

export function applyProfileRules(
  request: OptimizeRequestDto,
  rules: ProfileRulesDto | null | undefined,
  resetUpgradeCaps = false,
): OptimizeRequestDto {
  if (!rules) return request;
  return {
    ...request,
    standardMaxUpgrade: resetUpgradeCaps
      ? rules.standardMaxUpgrade
      : clampUpgrade(request.standardMaxUpgrade, rules.standardMaxUpgrade),
    somberMaxUpgrade: resetUpgradeCaps
      ? rules.somberMaxUpgrade
      : clampUpgrade(request.somberMaxUpgrade, rules.somberMaxUpgrade),
    somberFilter: rules.separateUpgradeCaps ? request.somberFilter : "all",
    dlcScaling: rules.scadutreeScaling ? request.dlcScaling : false,
    scadutreeLevel: rules.scadutreeScaling ? request.scadutreeLevel : 0,
  };
}

/**
 * The request fields that set the upgrade cap of one reinforcement group. A profile with
 * a single path (`separateUpgradeCaps` false) has one cap for every weapon, which the core
 * reads from the standard field, so both fields carry it.
 */
export function upgradeCapPatch(
  separateUpgradeCaps: boolean,
  isSomber: boolean,
  cap: number,
): Partial<Pick<OptimizeRequestDto, "standardMaxUpgrade" | "somberMaxUpgrade">> {
  if (!separateUpgradeCaps) return { standardMaxUpgrade: cap, somberMaxUpgrade: cap };
  return isSomber ? { somberMaxUpgrade: cap } : { standardMaxUpgrade: cap };
}

/** The cap the core applies to one row: the standard field alone on a single path. */
export function upgradeCapForRow(
  row: Pick<SolvedBuildDto, "isSomber">,
  request: OptimizeRequestDto,
  separateUpgradeCaps: boolean,
): number {
  return separateUpgradeCaps && row.isSomber ? request.somberMaxUpgrade : request.standardMaxUpgrade;
}

export function compareUpgradeHorizon(request: OptimizeRequestDto, separateUpgradeCaps: boolean): number {
  return separateUpgradeCaps
    ? Math.max(request.standardMaxUpgrade, request.somberMaxUpgrade)
    : request.standardMaxUpgrade;
}

function clampUpgrade(value: number, max: number): number {
  return clamp(Math.trunc(value), 0, max);
}

export function clamp(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, value));
}

export function rowFingerprint(row: SolvedBuildDto | null): string | null {
  if (!row) {
    return null;
  }
  return [
    row.weaponId,
    row.weaponName.toLocaleLowerCase(),
    row.affinity.toLocaleLowerCase(),
    (row.aowName ?? "").toLocaleLowerCase(),
    row.upgrade,
    ...COMBAT_STAT_KEYS.map((key) => row.stats[key]),
  ].join("|");
}

function remainingCombatLevels(request: OptimizeRequestDto): number {
  return COMBAT_STAT_KEYS.reduce((total, key) => total + Math.max(0, 99 - Number(request[key])), 0);
}

export function clampHorizon(request: OptimizeRequestDto, horizon: number): number {
  return clamp(horizon, 0, Math.min(200, remainingCombatLevels(request)));
}

export function stableSignature(value: unknown): string {
  return JSON.stringify(value, (_key, raw: unknown) => {
    if (raw && typeof raw === "object" && !Array.isArray(raw)) {
      return Object.fromEntries(Object.entries(raw).sort(([left], [right]) => left.localeCompare(right)));
    }
    return raw;
  });
}

export function scalingLetter(value: number, extended = false): string {
  if (value <= 0) return "-";
  if (extended && value >= 2.25) return "S++";
  if (extended && value >= 2.0) return "S+";
  if (value >= 1.75) return "S";
  if (value >= 1.4) return "A";
  if (value >= 0.9) return "B";
  if (value >= 0.6) return "C";
  if (value >= 0.25) return "D";
  return "E";
}
