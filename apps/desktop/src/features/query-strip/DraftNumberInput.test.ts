import { describe, expect, it } from "vitest";
import { parseDraft } from "./DraftNumberInput";

describe("reading a typed number", () => {
  it("accepts only whole numbers by default", () => {
    expect(parseDraft(" 42 ", 0)).toBe(42);
    expect(parseDraft("4.5", 0)).toBeNaN();
    expect(parseDraft("-1", 0)).toBeNaN();
    expect(parseDraft("", 0)).toBeNaN();
  });

  it("accepts up to the allowed decimal places", () => {
    expect(parseDraft("10.175", 3)).toBe(10.175);
    expect(parseDraft("24", 3)).toBe(24);
    expect(parseDraft("1.2345", 3)).toBeNaN();
    expect(parseDraft("1.", 3)).toBeNaN();
    expect(parseDraft("1e2", 3)).toBeNaN();
  });
});
