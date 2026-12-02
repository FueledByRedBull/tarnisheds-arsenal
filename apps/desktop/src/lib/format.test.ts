import { describe, expect, it } from "vitest";
import { fixed1, signed1 } from "./format";

describe("fixed1", () => {
  it("drops the decimal from whole values", () => {
    expect(fixed1(700)).toBe("700");
    expect(fixed1(-30)).toBe("-30");
    expect(fixed1(699.96)).toBe("700");
  });

  it("keeps one decimal for a real fraction", () => {
    expect(fixed1(84.5)).toBe("84.5");
    expect(fixed1(-0.26)).toBe("-0.3");
    expect(fixed1(100.06)).toBe("100.1");
  });

  it("shows a value that rounds to zero as unsigned zero", () => {
    expect(fixed1(0)).toBe("0");
    expect(fixed1(-0.04)).toBe("0");
    expect(fixed1(0.04)).toBe("0");
  });

  it("marks missing values", () => {
    expect(fixed1(null)).toBe("-");
    expect(fixed1(undefined)).toBe("-");
    expect(fixed1(Number.NaN)).toBe("-");
  });
});

describe("signed1", () => {
  it("writes one sign, with a true minus for losses", () => {
    expect(signed1(12.5)).toBe("+12.5");
    expect(signed1(-110)).toBe("−110");
    expect(signed1(-0.26)).toBe("−0.3");
    expect(signed1(-110)).not.toContain("+");
  });

  it("shows a change that rounds to zero as +0", () => {
    expect(signed1(0)).toBe("+0");
    expect(signed1(-0.04)).toBe("+0");
  });

  it("marks a missing change without a sign", () => {
    expect(signed1(null)).toBe("-");
    expect(signed1(undefined)).toBe("-");
  });
});
