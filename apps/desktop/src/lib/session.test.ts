import { describe, expect, it } from "vitest";

import { EIGHT_STAT_KEYS } from "./combat-stats";
import { budgetSnapshot, buildOptimizeRequest, classLabel, classSwitchStats, compareUpgradeHorizon, classMeta, derivedLevel, levelPatch, levelRange, optimalStartingClass, replaceFilterEntries, respecChanges, rowFingerprint, scalingLetter, stableSignature, STARTING_CLASS_METADATA, startingClassLevel, upgradeCapForRow, upgradeCapPatch } from "./session";
import { solvedBuild } from "./test-fixtures";
import { defaultRequest } from "./state";
import type { CatalogDto } from "./types";

describe("request normalization properties", () => {
  it("rejects unknown starting classes instead of using Vagabond", () => {
    const catalog = { classes: STARTING_CLASS_METADATA } as unknown as CatalogDto;
    expect(() => classMeta(catalog, "Unknown Class")).toThrow("Unknown starting class");
    // Before a mod's catalog loads its class has no floor; no Vanilla class stands in for it.
    expect(classMeta(null, "Retainer")).toMatchObject({ name: "Retainer", baseLevel: 0, baseTotal: 0 });
  });

  it("derives level from all eight entered stats", () => {
    expect(derivedLevel(null, defaultRequest)).toBe(9);
    expect(derivedLevel(null, { ...defaultRequest, vig: 60 })).toBe(57);
    expect(derivedLevel(null, { ...defaultRequest, dex: 99 })).toBe(93);
  });

  it("finds the lowest-level starting class for the requested stat floors", () => {
    const targets = { vig: 40, mnd: 15, end: 20, strStat: 16, dex: 12, intStat: 70, fai: 0, arc: 0 };
    const optimal = optimalStartingClass(null, targets, "Samurai");
    expect(optimal.name).toBe("Astrologer");
    expect(startingClassLevel(optimal, targets)).toBe(110);
  });

  it("exposes the two 1.17 Tarnished Pack class stat lines", () => {
    expect(classMeta(null, "Idus Knight")).toMatchObject({ baseLevel: 7, baseStats: { dex: 15, arc: 6 } });
    expect(classMeta(null, "Heavy Knight")).toMatchObject({ baseLevel: 10, baseStats: { vig: 14, end: 17 } });
  });

  it("checks every class against the independent total-stats minus 79 level rule", () => {
    for (const targets of [defaultRequest, { ...defaultRequest, intStat: 70, mnd: 38 },
      { ...defaultRequest, strStat: 1, dex: 99, arc: 45 }]) {
      const levels = STARTING_CLASS_METADATA.map((entry) => {
        const level = EIGHT_STAT_KEYS.reduce((sum, key) => sum + Math.max(entry.baseStats[key], targets[key]), 0) - 79;
        expect(startingClassLevel(entry, targets)).toBe(level);
        return level;
      });
      expect(startingClassLevel(optimalStartingClass(null, targets, "Samurai"), targets)).toBe(Math.min(...levels));
    }
  });

  it("builds a full-range Convergence custom-stat request", () => {
    const catalog = {
      classes: [{
        name: "Custom stats",
        baseLevel: 0,
        baseTotal: 0,
        baseStats: { vig: 0, mnd: 0, end: 0, strStat: 0, dex: 0, intStat: 0, fai: 0, arc: 0 },
      }],
      dataManifest: { capabilities: { classBudget: false } },
    } as unknown as CatalogDto;
    const request = {
      ...defaultRequest,
      profileId: "convergence",
      className: "Custom stats",
      vig: 99,
      mnd: 99,
      end: 99,
      strStat: 99,
      dex: 99,
      intStat: 99,
      fai: 99,
      arc: 99,
    };

    expect(buildOptimizeRequest(catalog, request)).toMatchObject({
      characterLevel: 792,
      lockStr: 99,
      lockDex: 99,
      lockInt: 99,
      lockFai: 99,
      lockArc: 99,
    });
  });

  it("uses Convergence S+ and S++ grades without changing Vanilla grades", () => {
    expect(scalingLetter(1.99, true)).toBe("S");
    expect(scalingLetter(2.0, true)).toBe("S+");
    expect(scalingLetter(2.249, true)).toBe("S+");
    expect(scalingLetter(2.25, true)).toBe("S++");
    expect(scalingLetter(2.277, true)).toBe("S++");
    expect(scalingLetter(2.277)).toBe("S");
  });

  it("replaces one filter dimension while preserving the others", () => {
    const entries = [
      { dimension: "coverage" as const, id: "coverage:weapon-ar", mode: "include" as const },
      { dimension: "weapon_type" as const, id: "weapon-type:old", mode: "include" as const },
      { dimension: "affinity" as const, id: "affinity:old", mode: "exclude" as const },
    ];

    expect(replaceFilterEntries(entries, "weapon_type", ["weapon-type:new"], ["weapon-type:blocked"])).toEqual([
      entries[0],
      { dimension: "affinity", id: "affinity:old", mode: "exclude" },
      { dimension: "weapon_type", id: "weapon-type:new", mode: "include" },
      { dimension: "weapon_type", id: "weapon-type:blocked", mode: "exclude" },
    ]);
  });
});

describe("result identity", () => {
  it("fingerprints every identity field and ignores letter case", () => {
    const base = solvedBuild();
    const changed = [
      { weaponId: 2 }, { weaponName: "Nagakiba" }, { affinity: "Blood" }, { aowName: "Seppuku" }, { upgrade: 24 },
      ...(["strStat", "dex", "intStat", "fai", "arc"] as const).map((key) => ({ stats: { ...base.stats, [key]: base.stats[key] + 1 } })),
    ];
    for (const change of changed) expect(rowFingerprint(solvedBuild(change))).not.toBe(rowFingerprint(base));
    expect(rowFingerprint(solvedBuild({ weaponName: "UCHIGATANA", affinity: "keen", aowName: "UNSHEATHE" }))).toBe(rowFingerprint(base));
    expect(rowFingerprint(solvedBuild({ score: 1, ar: { ...base.ar, total: 1 } }))).toBe(rowFingerprint(base));
  });

  it("signs equal requests equally whatever their key order", () => {
    const reordered = Object.fromEntries(Object.entries(defaultRequest).reverse());
    expect(stableSignature(reordered)).toBe(stableSignature(defaultRequest));
    expect(stableSignature({ ...defaultRequest, dex: defaultRequest.dex + 1 })).not.toBe(stableSignature(defaultRequest));
    expect(stableSignature({ ...defaultRequest, profileId: "convergence" })).not.toBe(stableSignature(defaultRequest));
  });
});

describe("upgrade cap patch", () => {
  it("sets the cap of one reinforcement group when the profile keeps separate caps", () => {
    expect(upgradeCapPatch(true, false, 7)).toEqual({ standardMaxUpgrade: 7 });
    expect(upgradeCapPatch(true, true, 7)).toEqual({ somberMaxUpgrade: 7 });
  });

  it("states the one cap in both fields when the profile has a single path", () => {
    expect(upgradeCapPatch(false, false, 7)).toEqual({ standardMaxUpgrade: 7, somberMaxUpgrade: 7 });
    expect(upgradeCapPatch(false, true, 7)).toEqual({ standardMaxUpgrade: 7, somberMaxUpgrade: 7 });
  });

  it("reads the cap the core applies, ignoring the somber field on a single path", () => {
    const stored = { ...defaultRequest, standardMaxUpgrade: 3, somberMaxUpgrade: 15 };
    expect(upgradeCapForRow({ isSomber: true }, stored, true)).toBe(15);
    expect(upgradeCapForRow({ isSomber: false }, stored, true)).toBe(3);
    expect(upgradeCapForRow({ isSomber: true }, stored, false)).toBe(3);
    expect(compareUpgradeHorizon(stored, true)).toBe(15);
    expect(compareUpgradeHorizon(stored, false)).toBe(3);
  });
});

describe("stat changes", () => {
  const entered = { ...defaultRequest, strStat: 12, dex: 15, intStat: 9, fai: 8, arc: 8 };

  it("lists each combat stat the build moves, in level-up order", () => {
    expect(respecChanges(solvedBuild({ stats: { strStat: 12, dex: 22, intStat: 9, fai: 8, arc: 60 } }), entered))
      .toEqual(["DEX 15 → 22", "ARC 8 → 60"]);
  });

  it("is empty when the build uses the stats as entered", () => {
    expect(respecChanges(solvedBuild({ stats: { strStat: 12, dex: 15, intStat: 9, fai: 8, arc: 8 } }), entered)).toEqual([]);
  });
});

describe("class labels", () => {
  const catalog = (profileId: string) => ({ dataManifest: { profile: { id: profileId } } }) as unknown as CatalogDto;

  it("marks the Vanilla classes that come with the paid Tarnished Pack", () => {
    expect(classLabel(catalog("vanilla"), "Idus Knight")).toBe("Idus Knight (Tarnished Pack)");
    expect(classLabel(catalog("vanilla"), "Heavy Knight")).toBe("Heavy Knight (Tarnished Pack)");
    expect(classLabel(catalog("vanilla"), "Samurai")).toBe("Samurai");
  });

  it("leaves another profile's class names as the profile defines them", () => {
    expect(classLabel(catalog("convergence"), "Heavy Knight")).toBe("Heavy Knight");
    expect(classLabel(null, "Idus Knight")).toBe("Idus Knight");
  });
});

describe("entered level", () => {
  // Samurai, level 9, at its base stats.
  const samurai = { ...defaultRequest };

  it("ranges from the class's base combat stats to all five at 99", () => {
    expect(levelRange(null, samurai)).toEqual({ min: 9, max: 9 + (12 + 11 + 13 + 99 * 5) - 88 });
  });

  it("adds levels to the lowest combat stats, one point at a time", () => {
    expect(levelPatch(null, samurai, 14)).toEqual({ strStat: 12, dex: 15, intStat: 10, fai: 10, arc: 10 });
  });

  it("removes levels from the highest stat above its class base", () => {
    const request = { ...samurai, dex: 40, arc: 10 };
    expect(derivedLevel(null, request)).toBe(36);
    expect(levelPatch(null, request, 30)).toEqual({ strStat: 12, dex: 34, intStat: 9, fai: 8, arc: 10 });
  });

  it("limits the target to the class's range", () => {
    const request = { ...samurai, dex: 40 };
    expect(levelPatch(null, request, 1)).toEqual({ strStat: 12, dex: 15, intStat: 9, fai: 8, arc: 8 });
    expect(levelPatch(null, request, 1_000)).toEqual({ strStat: 99, dex: 99, intStat: 99, fai: 99, arc: 99 });
  });

  it("counts exact stats as spent when locks are in use", () => {
    const request = { ...samurai, dex: 40, lockDex: 40 };
    expect(budgetSnapshot(null, request).redistributable).toBe(25);
    expect(budgetSnapshot(null, request, true).redistributable).toBe(0);
  });

  it("keeps entered stats on a class switch and raises those below the new base", () => {
    const hero = classMeta(null, "Hero");
    const switched = classSwitchStats(hero, { ...samurai, strStat: 9, dex: 40 });
    expect(switched).toMatchObject({ strStat: hero.baseStats.strStat, dex: 40, vig: Math.max(12, hero.baseStats.vig) });
  });
});
