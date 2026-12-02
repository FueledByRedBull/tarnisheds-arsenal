import { describe, expect, it } from "vitest";
import { reinforcementLabel, weaponTypeConflict } from "./QueryEditors";

const types = ["Katana", "Great Katana", "Colossal Sword"];

describe("weapon type filters and a chosen weapon", () => {
  it("has nothing to say without a type filter", () => {
    expect(weaponTypeConflict("Katana", types, [], [])).toBeNull();
    expect(weaponTypeConflict(undefined, types, [], [])).toBeNull();
  });

  it("keeps a weapon whose known type passes the filter", () => {
    expect(weaponTypeConflict("Katana", types, ["Katana", "Great Katana"], [])).toBeNull();
    expect(weaponTypeConflict("Katana", types, [], ["Colossal Sword"])).toBeNull();
  });

  it("reports a conflict when the filter leaves the weapon's type out", () => {
    expect(weaponTypeConflict("Katana", types, ["Great Katana"], [])).toBe("conflict");
    expect(weaponTypeConflict("Katana", types, [], ["Katana"])).toBe("conflict");
  });

  it("says the type is unknown rather than guessing from an unknown or non-catalog name", () => {
    expect(weaponTypeConflict(undefined, types, ["Katana"], [])).toBe("unknown");
    // Raw model names such as "Scythe" are not the catalog's display labels.
    expect(weaponTypeConflict("Scythe", types, [], ["Katana"])).toBe("unknown");
  });
});

describe("reinforcement choices", () => {
  it("name the three choices the same way in every editor", () => {
    expect(["all", "standard_only", "somber_only"].map(reinforcementLabel))
      .toEqual(["All", "Standard (Smithing)", "Somber"]);
  });
});
