import { describe, expect, it } from "vitest";
import { filterSelectionSummary, nextFilterSelection } from "./SearchableSelect";

const options = [
  { value: "katana", label: "Katana" },
  { value: "great-katana", label: "Great Katana" },
  { value: "colossal", label: "Colossal Sword" },
];

describe("include and exclude filter choices", () => {
  it("includes or excludes a neutral row and keeps catalog order", () => {
    expect(nextFilterSelection(options, ["colossal"], [], "katana", "include")).toEqual([["katana", "colossal"], []]);
    expect(nextFilterSelection(options, [], ["colossal"], "katana", "exclude")).toEqual([[], ["katana", "colossal"]]);
  });

  it("clears a row when its active choice is pressed again", () => {
    expect(nextFilterSelection(options, ["katana"], [], "katana", "include")).toEqual([[], []]);
    expect(nextFilterSelection(options, [], ["katana"], "katana", "exclude")).toEqual([[], []]);
  });

  it("switches a row straight from include to exclude and back", () => {
    expect(nextFilterSelection(options, ["katana"], [], "katana", "exclude")).toEqual([[], ["katana"]]);
    expect(nextFilterSelection(options, [], ["katana"], "katana", "include")).toEqual([["katana"], []]);
  });

  it("summarises every selected name without truncating, or says what an empty filter does", () => {
    const spec = { emptyLabel: "Any weapon type", options };
    expect(filterSelectionSummary({ ...spec, values: [], excludedValues: [] }))
      .toEqual({ included: null, excluded: null, empty: "Any weapon type" });
    expect(filterSelectionSummary({ ...spec, values: ["katana", "great-katana"], excludedValues: ["colossal"] }))
      .toEqual({ included: "Katana, Great Katana", excluded: "Excluding Colossal Sword", empty: null });
  });
});
