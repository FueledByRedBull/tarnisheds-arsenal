import { describe, expect, it, vi } from "vitest";

import { mockInvoke } from "./browser-backend";
import { rankingsToCsv } from "./csv";
import { knownRequestFields, parsePresetText } from "./presets";
import {
  DEFAULT_STANCE_MOVE, formatStance, NO_REQUIREMENTS, patchRequirements, readRequirements, requirementsError, requirementsLabel,
  requirementsPatch, STANCE_MOVE_OPTIONS, stanceMoveFromKey, stanceMoveKey, stanceMoveLabel, stanceValue, unmetRequirement,
  withRequirements,
} from "./requirements";
import { buildOptimizeRequest, stableSignature } from "./session";
import { defaultRequest } from "./state";
import { validateStoredBuild } from "./stored-build";
import { solvedBuild } from "./test-fixtures";
import type { OptimizeRequestDto, SearchJobStatusDto, SearchRequirementsDto, SolvedBuildDto, StanceDto } from "./types";

const STANCE: StanceDto = {
  oneHanded: { light: 7, heavy: 14, chargedHeavy: 21, jumpingLight: 11, jumpingHeavy: null },
  twoHanded: { light: 8, heavy: 16, chargedHeavy: 24.5, jumpingLight: 12, jumpingHeavy: 24 },
};

const REQUIREMENTS: SearchRequirementsDto = {
  minBleedBuildup: 60, minAr: 800, stance: { stanceMove: "charged_heavy", twoHanded: true, min: 40.25 },
};

function presetText(request: unknown, selectedBuild: SolvedBuildDto | null = null): string {
  return JSON.stringify({
    version: 2, id: "preset-one", name: "Bleed route", profileId: "vanilla", request, selectedBuild, compareTarget: null,
    compareBench: [], dataVersion: "1:dataset:model", createdAt: "2026-01-01T00:00:00.000Z", updatedAt: "2026-01-01T00:00:00.000Z",
  });
}

describe("search requirements", () => {
  it("labels every stance move by handedness", () => {
    expect(stanceMoveLabel("charged_heavy", true)).toBe("2H charged heavy");
    expect(stanceMoveLabel("light", false)).toBe("1H light");
    expect(STANCE_MOVE_OPTIONS.map((option) => option.label)).toEqual([
      "1H light", "1H heavy", "1H charged heavy", "1H jumping light", "1H jumping heavy",
      "2H light", "2H heavy", "2H charged heavy", "2H jumping light", "2H jumping heavy",
    ]);
  });

  it("reads a row's stance per move, and none from a build saved before stance", () => {
    const row = solvedBuild({ stance: STANCE });
    expect(stanceValue(row, "charged_heavy", true)).toBe(24.5);
    expect(stanceValue(row, "jumping_heavy", false)).toBeNull();
    expect(stanceValue(solvedBuild(), "light", false)).toBeNull();
  });

  it("leaves empty requirements out of the request, so its identity is unchanged", () => {
    const empty = withRequirements(defaultRequest, NO_REQUIREMENTS);
    expect(empty).not.toHaveProperty("requirements");
    const built = buildOptimizeRequest(null, { ...defaultRequest, requirements: NO_REQUIREMENTS });
    expect(built).not.toHaveProperty("requirements");
    expect(stableSignature(built)).toBe(stableSignature(buildOptimizeRequest(null, defaultRequest)));

    const patched = patchRequirements(defaultRequest, { minBleedBuildup: 60 });
    expect(patched.requirements).toEqual({ ...NO_REQUIREMENTS, minBleedBuildup: 60 });
    expect(buildOptimizeRequest(null, patched).requirements).toEqual(patched.requirements);
    expect(patchRequirements(patched, { minBleedBuildup: null })).not.toHaveProperty("requirements");
  });

  it("patches the store so an edit that leaves no requirements removes them", () => {
    const withBleed = { ...defaultRequest, requirements: { ...NO_REQUIREMENTS, minBleedBuildup: 60 } };
    const cleared = requirementsPatch(withBleed, { minBleedBuildup: null });
    expect(cleared).toHaveProperty("requirements", undefined);
    expect({ ...withBleed, ...cleared }.requirements).toBeUndefined();
    expect(requirementsPatch(withBleed, null)).toEqual({ requirements: undefined });
    expect(requirementsPatch(withBleed, { minAr: 900 })).toEqual({ requirements: { ...NO_REQUIREMENTS, minBleedBuildup: 60, minAr: 900 } });
  });

  it("keys each stance move for a picker and reads the key back", () => {
    expect(stanceMoveKey(DEFAULT_STANCE_MOVE)).toBe("2h:charged_heavy");
    for (const option of STANCE_MOVE_OPTIONS) {
      expect(stanceMoveFromKey(stanceMoveKey(option))).toEqual({ stanceMove: option.stanceMove, twoHanded: option.twoHanded });
    }
    expect(stanceMoveFromKey("")).toBeNull();
    expect(stanceMoveFromKey("3h:light")).toBeNull();
  });

  it("names the objective a minimum AR needs", () => {
    expect(requirementsError({ objective: "max_ar", requirements: REQUIREMENTS })).toBeNull();
    expect(requirementsError({ objective: "max_ar_plus_bleed", requirements: REQUIREMENTS })).toBe("Minimum AR is available with Max AR");
    expect(requirementsError({ objective: "max_ar_plus_bleed", requirements: { ...REQUIREMENTS, minAr: null } })).toBeNull();
  });

  it("describes requirements for undo history", () => {
    expect(requirementsLabel(undefined)).toBe("none");
    expect(requirementsLabel(REQUIREMENTS)).toBe("Bleed ≥ 60, AR ≥ 800, 2H charged heavy stance ≥ 40.25");
  });

  it.each([
    [{ minBleedBuildup: 0 }, "minBleedBuildup"],
    [{ minBleedBuildup: 1001 }, "minBleedBuildup"],
    [{ minBleedBuildup: 1.5 }, "minBleedBuildup"],
    [{ minAr: 100_001 }, "minAr"],
    [{ stance: { stanceMove: "rolling", twoHanded: true, min: 10 } }, "stance.stanceMove"],
    [{ stance: { stanceMove: "light", twoHanded: "yes", min: 10 } }, "stance.twoHanded"],
    [{ stance: { stanceMove: "light", twoHanded: true, min: 0 } }, "stance.min"],
    [{ stance: { stanceMove: "light", twoHanded: true, min: 10.0001 } }, "stance.min"],
    [{ stance: { stanceMove: "light", twoHanded: true, min: 1000.5 } }, "stance.min"],
    [[], ""],
  ])("rejects stored requirements %j", (value, field) => {
    expect(() => readRequirements(value)).toThrow(`request.requirements${field ? `.${field}` : ""}`);
  });

  it("reads stored requirements as known fields, and absent or empty ones as none", () => {
    expect(readRequirements(undefined)).toBeUndefined();
    expect(readRequirements({})).toBeUndefined();
    expect(readRequirements({ ...REQUIREMENTS, extra: true })).toEqual(REQUIREMENTS);
    expect(readRequirements({ minAr: 500 })).toEqual({ ...NO_REQUIREMENTS, minAr: 500 });
  });
});

describe("saved requirements and stance", () => {
  it("loads a request saved before requirements without adding them", () => {
    const loaded = parsePresetText(presetText(defaultRequest));
    expect(loaded.request).not.toHaveProperty("requirements");
    expect(loaded.request).toEqual(defaultRequest);
  });

  it("round-trips a request's requirements and rejects invalid ones", () => {
    const request: OptimizeRequestDto = { ...defaultRequest, requirements: REQUIREMENTS };
    expect(parsePresetText(presetText(request)).request.requirements).toEqual(REQUIREMENTS);
    expect(knownRequestFields({ ...defaultRequest, requirements: { ...REQUIREMENTS, extra: 1 } as SearchRequirementsDto }).requirements)
      .toEqual(REQUIREMENTS);
    expect(() => parsePresetText(presetText({ ...defaultRequest, requirements: { minAr: -1 } }))).toThrow("request.requirements.minAr");
  });

  it("keeps a saved build's stance, and loads builds saved before it", () => {
    const policy = { standardMaxUpgrade: 25, somberMaxUpgrade: 25 };
    expect(validateStoredBuild(solvedBuild({ stance: STANCE }), policy)).toEqual({ value: solvedBuild({ stance: STANCE }) });
    expect(validateStoredBuild(solvedBuild(), policy)).toEqual({ value: solvedBuild() });
    const bad = { ...solvedBuild(), stance: { ...STANCE, twoHanded: { ...STANCE.twoHanded, light: "8" } } };
    expect(validateStoredBuild(bad, policy)).toMatchObject({ error: expect.stringContaining("build.stance.twoHanded.light") });
    expect(parsePresetText(presetText(defaultRequest, solvedBuild({ stance: STANCE }))).selectedBuild?.stance).toEqual(STANCE);
  });

  it("exports one stance column per move, blank where none is listed", () => {
    const csv = rankingsToCsv([solvedBuild({ stance: STANCE }), solvedBuild()], {
      profileId: "vanilla", appVersion: "1", schemaVersion: "1", datasetVersion: "d", modelVersion: "m",
      objective: "max_ar", assumptions: "", aowModelSupported: true,
    });
    const [headers, withStance, without] = csv.slice(1).trim().split("\r\n").map((line) => line.split(","));
    expect(headers.filter((header) => header.startsWith("stance_"))).toEqual([
      "stance_1h_light", "stance_1h_heavy", "stance_1h_charged_heavy", "stance_1h_jumping_light", "stance_1h_jumping_heavy",
      "stance_2h_light", "stance_2h_heavy", "stance_2h_charged_heavy", "stance_2h_jumping_light", "stance_2h_jumping_heavy",
    ]);
    expect(withStance[headers.indexOf("stance_2h_charged_heavy")]).toBe("24.5");
    expect(withStance[headers.indexOf("stance_1h_jumping_heavy")]).toBe("");
    expect(without[headers.indexOf("stance_1h_light")]).toBe("");
  });
});

describe("checking a build against requirements", () => {
  const row = { bleedBuildup: 60, ar: { total: 700 }, stance: STANCE } as Pick<SolvedBuildDto, "bleedBuildup" | "ar" | "stance">;

  it("passes a build that meets every requirement, at the boundary included", () => {
    expect(unmetRequirement(row, undefined)).toBeNull();
    expect(unmetRequirement(row, {
      minBleedBuildup: 60, minAr: 700, stance: { stanceMove: "charged_heavy", twoHanded: true, min: 24.5 },
    })).toBeNull();
  });

  it("names the first requirement a build misses", () => {
    expect(unmetRequirement(row, { ...NO_REQUIREMENTS, minBleedBuildup: 61 })).toBe("bleed buildup 60 is below 61");
    expect(unmetRequirement(row, { ...NO_REQUIREMENTS, minAr: 701 })).toBe("AR 700 is below 701");
    expect(unmetRequirement(row, { ...NO_REQUIREMENTS, stance: { stanceMove: "charged_heavy", twoHanded: true, min: 24.6 } }))
      .toBe("2H charged heavy stance damage 24.5 is below 24.6");
    expect(unmetRequirement(row, { ...NO_REQUIREMENTS, stance: { stanceMove: "jumping_heavy", twoHanded: false, min: 1 } }))
      .toBe("the weapon lists no 1H jumping heavy stance damage");
  });

  it("formats stance as listed, without float noise", () => {
    expect(formatStance(24)).toBe("24");
    expect(formatStance(10.175)).toBe("10.175");
    expect(formatStance(0.1 + 0.2)).toBe("0.3");
  });
});

describe("browser preview search", () => {
  async function search(requirements?: SearchRequirementsDto): Promise<SearchJobStatusDto["finished"]> {
    const request = withRequirements(defaultRequest, requirements);
    const { jobId } = await mockInvoke<{ jobId: string }>("start_search", { request });
    let status: SearchJobStatusDto | null = null;
    await vi.waitFor(async () => {
      status = await mockInvoke<SearchJobStatusDto | null>("get_search_status", { jobId });
      expect(status?.finished).toBeTruthy();
    });
    return status!.finished;
  }
  const names = (finished: SearchJobStatusDto["finished"]) => finished!.rows.map((row) => `${row.weaponName} ${row.affinity}`);

  it("applies each requirement and reports stance on its rows", async () => {
    const all = await search();
    expect(all!.rows.every((row) => row.stance)).toBe(true);
    const keep = (keepRow: (row: SolvedBuildDto) => boolean) => names({ ...all!, rows: all!.rows.filter(keepRow) });
    expect(names(await search({ ...NO_REQUIREMENTS, minBleedBuildup: 70 }))).toEqual(keep((row) => row.bleedBuildup >= 70));
    expect(names(await search({ ...NO_REQUIREMENTS, minAr: 650 }))).toEqual(keep((row) => row.ar.total >= 650));
    expect(keep((row) => row.bleedBuildup >= 70).length).toBeLessThan(all!.rows.length);
    const jumping = await search({ ...NO_REQUIREMENTS, stance: { stanceMove: "jumping_light", twoHanded: true, min: 12 } });
    expect(jumping!.rows.length).toBeGreaterThan(0);
    expect(jumping!.rows.every((row) => (stanceValue(row, "jumping_light", true) ?? 0) >= 12)).toBe(true);
    expect(jumping!.rows.length).toBeLessThan(all!.rows.length);
  });

  it("rejects a minimum AR with another objective, as the native search does", async () => {
    const request = { ...defaultRequest, objective: "max_ar_plus_bleed", requirements: { ...NO_REQUIREMENTS, minAr: 500 } };
    await expect(mockInvoke("start_search", { request })).rejects.toThrow("Minimum AR is available with Max AR");
  });
});
