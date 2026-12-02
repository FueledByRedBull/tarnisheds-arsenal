import { describe, expect, it } from "vitest";
import { bleedTradeoffUnavailableReason } from "./bleed-tradeoffs";

const blood = {
  weaponName: "Uchigatana",
  affinity: "Blood",
  bleedBuildup: 84,
  effectiveScaling: { str: 0.2, dex: 0.5, int: 0, fai: 0, arc: 0.6 },
};
const vanilla = { fixedStats: false, statusBuildup: true, statusBuildupScales: true };

describe("AR and bleed trade-off availability", () => {
  it("applies to a bleed loadout that scales with Arcane", () => {
    expect(bleedTradeoffUnavailableReason({ ...vanilla, selected: blood })).toBeNull();
  });

  it("needs class budgets and status modeling", () => {
    expect(bleedTradeoffUnavailableReason({ ...vanilla, selected: blood, fixedStats: true })).toMatch(/class budgets/);
    expect(bleedTradeoffUnavailableReason({ ...vanilla, selected: blood, statusBuildup: false })).toMatch(/status modeling/);
  });

  it("explains a profile whose status buildup does not scale with stats", () => {
    expect(bleedTradeoffUnavailableReason({ ...vanilla, selected: blood, statusBuildupScales: false }))
      .toBe("Bleed buildup doesn't change with stats in this profile, so there is no AR and bleed trade-off to explore.");
  });

  it("explains a loadout without bleed", () => {
    expect(bleedTradeoffUnavailableReason({ ...vanilla, selected: { ...blood, bleedBuildup: 0 } }))
      .toBe("Uchigatana (Blood) inflicts no bleed, so there is no AR and bleed trade-off to explore.");
  });

  it("explains bleed that cannot grow with Arcane", () => {
    const keen = { ...blood, affinity: "Keen", effectiveScaling: { ...blood.effectiveScaling, arc: 0 } };
    expect(bleedTradeoffUnavailableReason({ ...vanilla, selected: keen }))
      .toMatch(/^Uchigatana \(Keen\) has no Arcane scaling/);
  });

  it("does not guess when the row carries no scaling", () => {
    expect(bleedTradeoffUnavailableReason({ ...vanilla, selected: { ...blood, effectiveScaling: undefined } })).toBeNull();
  });
});
