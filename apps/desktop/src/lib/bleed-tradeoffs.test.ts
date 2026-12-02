import { describe, expect, it } from "vitest";
import { bleedTradeoffUnavailableReason } from "./bleed-tradeoffs";

const blood = {
  weaponName: "Uchigatana",
  affinity: "Blood",
  bleedBuildup: 84,
  effectiveScaling: { str: 0.2, dex: 0.5, int: 0, fai: 0, arc: 0.6 },
};

describe("AR and bleed trade-off availability", () => {
  it("applies to a bleed loadout that scales with Arcane", () => {
    expect(bleedTradeoffUnavailableReason({ selected: blood, fixedStats: false, statusBuildup: true })).toBeNull();
  });

  it("needs class budgets and status modeling", () => {
    expect(bleedTradeoffUnavailableReason({ selected: blood, fixedStats: true, statusBuildup: true })).toMatch(/class budgets/);
    expect(bleedTradeoffUnavailableReason({ selected: blood, fixedStats: false, statusBuildup: false })).toMatch(/status modeling/);
  });

  it("explains a loadout without bleed", () => {
    expect(bleedTradeoffUnavailableReason({ selected: { ...blood, bleedBuildup: 0 }, fixedStats: false, statusBuildup: true }))
      .toBe("Uchigatana (Blood) inflicts no bleed, so there is no AR and bleed trade-off to explore.");
  });

  it("explains bleed that cannot grow with Arcane", () => {
    const keen = { ...blood, affinity: "Keen", effectiveScaling: { ...blood.effectiveScaling, arc: 0 } };
    expect(bleedTradeoffUnavailableReason({ selected: keen, fixedStats: false, statusBuildup: true }))
      .toMatch(/^Uchigatana \(Keen\) has no Arcane scaling/);
  });

  it("does not guess when the row carries no scaling", () => {
    expect(bleedTradeoffUnavailableReason({ selected: { ...blood, effectiveScaling: undefined }, fixedStats: false, statusBuildup: true })).toBeNull();
  });
});
