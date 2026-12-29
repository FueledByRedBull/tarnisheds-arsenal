import { describe, expect, it } from "vitest";
import { fixed1, metricDecimal1, metricNumber, signed1 } from "./format";

describe("metricDecimal1", () => {
  it("groups thousands and always shows one decimal place", () => {
    expect(metricDecimal1(6968)).toBe("6,968.0");
    expect(metricDecimal1(7079.9)).toBe("7,079.9");
    expect(metricDecimal1(7842.1)).toBe("7,842.1");
    expect(metricDecimal1(700)).toBe("700.0");
    expect(metricDecimal1(699.96)).toBe("700.0");
    expect(metricDecimal1(7842.14)).toBe("7,842.1");
    expect(metricDecimal1(-1234.56)).toBe("-1,234.6");
  });

  it("shows a value that rounds to zero as unsigned 0.0", () => {
    expect(metricDecimal1(0)).toBe("0.0");
    expect(metricDecimal1(-0.01)).toBe("0.0");
    expect(metricDecimal1(-0.04)).toBe("0.0");
    expect(metricDecimal1(0.04)).toBe("0.0");
  });

  it("marks missing values", () => {
    expect(metricDecimal1(null)).toBe("-");
    expect(metricDecimal1(undefined)).toBe("-");
    expect(metricDecimal1(Number.NaN)).toBe("-");
  });
});

describe("metricNumber", () => {
  it("groups thousands and keeps one decimal only when needed", () => {
    expect(metricNumber(7842.1)).toBe("7,842.1");
    expect(metricNumber(6968)).toBe("6,968");
    expect(metricNumber(684.6)).toBe("684.6");
    expect(metricNumber(700)).toBe("700");
    expect(metricNumber(665)).toBe("665");
    expect(metricNumber(699.96)).toBe("700");
    expect(metricNumber(-1234.56)).toBe("-1,234.6");
  });

  it("shows a value that rounds to zero as unsigned zero", () => {
    expect(metricNumber(0)).toBe("0");
    expect(metricNumber(-0.04)).toBe("0");
    expect(metricNumber(0.04)).toBe("0");
  });

  it("marks missing values", () => {
    expect(metricNumber(null)).toBe("-");
    expect(metricNumber(undefined)).toBe("-");
    expect(metricNumber(Number.NaN)).toBe("-");
  });
});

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
