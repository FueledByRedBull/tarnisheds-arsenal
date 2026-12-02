import { describe, expect, it } from "vitest";
import { workspaceLockReason } from "./workspace-lock";

const ready = { classBudget: true, customStats: false, hasSelection: true, resultsStale: false };

describe("why the analysis tabs are locked", () => {
  it("unlocks with class budgets, a starting class and a current selection", () => {
    expect(workspaceLockReason(ready)).toBeNull();
  });

  it("names the first missing condition", () => {
    expect(workspaceLockReason({ ...ready, classBudget: false, customStats: true, hasSelection: false }))
      .toMatch(/verified class budgets/);
    expect(workspaceLockReason({ ...ready, customStats: true, hasSelection: false })).toMatch(/need a starting class/);
    expect(workspaceLockReason({ ...ready, resultsStale: true })).toMatch(/update the results/);
    expect(workspaceLockReason({ ...ready, hasSelection: false })).toMatch(/search and select a build/);
    expect(workspaceLockReason({ ...ready, hasSelection: false, resultsStale: true })).toMatch(/search and select a build/);
  });
});
