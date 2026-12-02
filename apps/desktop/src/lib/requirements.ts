import { assertBoolean, assertInteger, invalidPreset, isRecord } from "./stored-build";
import {
  ObjectiveId, OptimizeRequestDto, SearchRequirementsDto, SolvedBuildDto, STANCE_MOVE_IDS, StanceMoveId, StanceMovesDto,
  StanceRequirementDto,
} from "./types";

// Mirrors MAX_MIN_BLEED_BUILDUP, MAX_MIN_AR and MAX_MIN_STANCE_THOUSANDTHS in the core.
export const MAX_MIN_BLEED_BUILDUP = 1_000;
export const MAX_MIN_AR = 100_000;
export const MAX_MIN_STANCE = 1_000;
/** The only objective a minimum AR is exact for; the core rejects it with any other. */
export const MIN_AR_OBJECTIVE: ObjectiveId = "max_ar";

export const NO_REQUIREMENTS: SearchRequirementsDto = { minBleedBuildup: null, minAr: null, stance: null };

const STANCE_MOVE_NAMES: Record<StanceMoveId, string> = {
  light: "light",
  heavy: "heavy",
  charged_heavy: "charged heavy",
  jumping_light: "jumping light",
  jumping_heavy: "jumping heavy",
};

const STANCE_MOVE_FIELDS: Record<StanceMoveId, keyof StanceMovesDto> = {
  light: "light",
  heavy: "heavy",
  charged_heavy: "chargedHeavy",
  jumping_light: "jumpingLight",
  jumping_heavy: "jumpingHeavy",
};

/** "1H light" through "2H charged heavy". */
export function stanceMoveLabel(stanceMove: StanceMoveId, twoHanded: boolean): string {
  return `${twoHanded ? "2H" : "1H"} ${STANCE_MOVE_NAMES[stanceMove]}`;
}

/** Every move a stance requirement or column can name, one-handed first. */
export const STANCE_MOVE_OPTIONS: ReadonlyArray<{ stanceMove: StanceMoveId; twoHanded: boolean; label: string }> =
  [false, true].flatMap((twoHanded) => STANCE_MOVE_IDS.map((stanceMove) => ({
    stanceMove, twoHanded, label: stanceMoveLabel(stanceMove, twoHanded),
  })));

export type StanceMoveChoice = Pick<StanceRequirementDto, "stanceMove" | "twoHanded">;

/** The move a stance requirement or column starts on. */
export const DEFAULT_STANCE_MOVE: StanceMoveChoice = { stanceMove: "charged_heavy", twoHanded: true };

/** A stable `<option>` value for a move, such as "2h:charged_heavy". */
export function stanceMoveKey(move: StanceMoveChoice): string {
  return `${move.twoHanded ? "2h" : "1h"}:${move.stanceMove}`;
}

export function stanceMoveFromKey(key: string): StanceMoveChoice | null {
  const option = STANCE_MOVE_OPTIONS.find((entry) => stanceMoveKey(entry) === key);
  return option ? { stanceMove: option.stanceMove, twoHanded: option.twoHanded } : null;
}

/** A row's listed stance damage for one move, or null when the weapon lists none or predates stance. */
export function stanceValue(row: Pick<SolvedBuildDto, "stance">, stanceMove: StanceMoveId, twoHanded: boolean): number | null {
  const moves = row.stance?.[twoHanded ? "twoHanded" : "oneHanded"];
  return moves?.[STANCE_MOVE_FIELDS[stanceMove]] ?? null;
}

/** A listed stance value exactly as listed (10.175, 24), since a minimum can be set to it. */
export function formatStance(value: number): string {
  return String(Number(value.toFixed(3)));
}

export function requirementsAreEmpty(requirements: SearchRequirementsDto | undefined): boolean {
  return !requirements || (requirements.minBleedBuildup === null && requirements.minAr === null && requirements.stance === null);
}

/**
 * The request with these requirements, or without the field when they apply none, so a
 * request without requirements keeps the identity it had before they existed.
 */
export function withRequirements(request: OptimizeRequestDto, requirements: SearchRequirementsDto | undefined): OptimizeRequestDto {
  const { requirements: _previous, ...rest } = request;
  return requirementsAreEmpty(requirements) ? rest : { ...rest, requirements: { ...requirements! } };
}

/** The field a UI edit changes, merged into the request's current requirements. */
export function patchRequirements(request: OptimizeRequestDto, patch: Partial<SearchRequirementsDto>): OptimizeRequestDto {
  return withRequirements(request, { ...NO_REQUIREMENTS, ...request.requirements, ...patch });
}

/**
 * A store patch that sets the requirements after a UI edit. It always names the field, so
 * merging it into a query that had requirements removes them when the edit leaves none.
 */
export function requirementsPatch(request: OptimizeRequestDto, patch: Partial<SearchRequirementsDto> | null): Pick<OptimizeRequestDto, "requirements"> {
  return { requirements: patch === null ? undefined : patchRequirements(request, patch).requirements };
}

/** Why the core would reject these requirements for this request, or null. */
export function requirementsError(request: Pick<OptimizeRequestDto, "objective" | "requirements">): string | null {
  return request.requirements?.minAr != null && request.objective !== MIN_AR_OBJECTIVE ? "Minimum AR is available with Max AR" : null;
}

/**
 * The first requirement a build misses, as "AR 680 is below 700", or null when it meets them
 * all. Display values round to nearest, so this can only pass a row the core would reject at
 * the boundary, never fail one it accepts.
 */
export function unmetRequirement(
  row: Pick<SolvedBuildDto, "bleedBuildup" | "ar" | "stance">,
  requirements: SearchRequirementsDto | undefined,
): string | null {
  if (requirementsAreEmpty(requirements)) return null;
  const { minBleedBuildup, minAr, stance } = requirements!;
  if (minBleedBuildup !== null && row.bleedBuildup < minBleedBuildup) return `bleed buildup ${row.bleedBuildup} is below ${minBleedBuildup}`;
  if (minAr !== null && row.ar.total < minAr) return `AR ${row.ar.total} is below ${minAr}`;
  if (stance !== null) {
    const value = stanceValue(row, stance.stanceMove, stance.twoHanded);
    const move = stanceMoveLabel(stance.stanceMove, stance.twoHanded);
    if (value === null) return `the weapon lists no ${move} stance damage`;
    if (value < stance.min) return `${move} stance damage ${value} is below ${stance.min}`;
  }
  return null;
}

/** "Bleed ≥ 60, AR ≥ 800, 2H charged heavy stance ≥ 40", or "none". */
export function requirementsLabel(requirements: SearchRequirementsDto | undefined): string {
  if (requirementsAreEmpty(requirements)) return "none";
  const { minBleedBuildup, minAr, stance } = requirements!;
  return [
    minBleedBuildup === null ? null : `Bleed ≥ ${minBleedBuildup}`,
    minAr === null ? null : `AR ≥ ${minAr}`,
    stance === null ? null : `${stanceMoveLabel(stance.stanceMove, stance.twoHanded)} stance ≥ ${stance.min}`,
  ].filter((part) => part !== null).join(", ");
}

/**
 * Checks stored or imported requirements and copies their known fields. Absent or empty
 * requirements read as undefined, so requests saved before requirements load unchanged.
 */
export function readRequirements(value: unknown, label = "request.requirements"): SearchRequirementsDto | undefined {
  if (value === undefined || value === null) return undefined;
  if (!isRecord(value)) throw invalidPreset(`${label} must be an object`);
  const requirements: SearchRequirementsDto = {
    minBleedBuildup: readFloor(value.minBleedBuildup, `${label}.minBleedBuildup`, MAX_MIN_BLEED_BUILDUP),
    minAr: readFloor(value.minAr, `${label}.minAr`, MAX_MIN_AR),
    stance: readStance(value.stance ?? null, `${label}.stance`),
  };
  return requirementsAreEmpty(requirements) ? undefined : requirements;
}

function readFloor(value: unknown, label: string, max: number): number | null {
  if (value === undefined || value === null) return null;
  assertInteger(value, label, 1, max);
  return value;
}

function readStance(value: unknown, label: string): StanceRequirementDto | null {
  if (value === null) return null;
  if (!isRecord(value)) throw invalidPreset(`${label} must be an object or null`);
  if (typeof value.stanceMove !== "string" || !(STANCE_MOVE_IDS as readonly string[]).includes(value.stanceMove)) {
    throw invalidPreset(`${label}.stanceMove is invalid`);
  }
  assertBoolean(value.twoHanded, `${label}.twoHanded`);
  const min = value.min;
  // The core counts stance in thousandths; this is the native check, tolerance included.
  if (typeof min !== "number" || !(min > 0) || min > MAX_MIN_STANCE || Math.abs(min * 1000 - Math.round(min * 1000)) > 1e-6) {
    throw invalidPreset(`${label}.min must be above 0 and at most ${MAX_MIN_STANCE}, with at most three decimal places`);
  }
  return { stanceMove: value.stanceMove as StanceMoveId, twoHanded: value.twoHanded, min };
}
