import { describe, expect, it } from "vitest";
import type { CombatStateDto, PathPreviewDto, PathStepDto, SolvedBuildDto } from "../../lib/types";
import { solvedBuild } from "../../lib/test-fixtures";
import { compareLaneFor, levelPlan, levelRange } from "./path-plan";

const stats = (strStat: number, dex: number, intStat = 9, fai = 8, arc = 8): CombatStateDto => ({ strStat, dex, intStat, fai, arc });
const step = (level: number, combat: CombatStateDto, metric: number | null, addedStat: string | null, requirementGap = 0): PathStepDto =>
  ({ level, stats: combat, metric, addedStat, requirementGap });
const path = (solvedStats: CombatStateDto, steps: PathStepDto[]): PathPreviewDto =>
  ({ title: "selected", solved: { stats: solvedStats } as SolvedBuildDto, steps });

describe("a level plan", () => {
  it("groups consecutive levels that raise one stat and sums their exact gain", () => {
    const plan = levelPlan(path(stats(10, 20), [
      step(50, stats(10, 20), 500, null),
      step(51, stats(10, 21), 510, "dex"),
      step(52, stats(10, 22), 518, "dex"),
      step(53, stats(11, 22), 522, "str"),
    ]))!;

    expect(plan.steps.map((entry) => [entry.kind, entry.stat, levelRange(entry), entry.gain])).toEqual([
      ["raise", "DEX", "Lv 51-52", 18],
      ["raise", "STR", "Lv 53", 4],
    ]);
    expect(plan.steps[0].levels.map((level) => level.gain)).toEqual([10, 8]);
    expect(plan).toMatchObject({ startLevel: 50, endLevel: 53, startMetric: 500, endMetric: 522, respecs: 0 });
    expect(plan.neverLevelled).toEqual(["INT", "FAI", "ARC"]);
  });

  it("keeps every respec as its own step with the points it moves", () => {
    const plan = levelPlan(path(stats(10, 20), [
      step(50, stats(10, 20), 500, null),
      step(51, stats(8, 23), 520, "respec"),
      step(52, stats(7, 25), 530, "respec"),
    ]))!;

    expect(plan.steps.map((entry) => [entry.kind, levelRange(entry), entry.gain])).toEqual([["respec", "Lv 51", 20], ["respec", "Lv 52", 10]]);
    expect(plan.steps[0].moves).toEqual([{ label: "STR", from: 10, to: 8 }, { label: "DEX", from: 20, to: 23 }]);
    expect(plan.respecs).toBe(2);
    expect(plan.neverLevelled).toEqual(["STR", "INT", "FAI", "ARC"]);
  });

  it("shows a respec the first level needs before any level-up", () => {
    const plan = levelPlan(path(stats(10, 20), [
      step(50, stats(15, 15), 540, "respec"),
      step(51, stats(16, 15), 545, "str"),
    ]))!;

    expect(plan.steps[0]).toMatchObject({ kind: "respec", initial: true, gain: null, moves: [{ label: "STR", from: 10, to: 15 }, { label: "DEX", from: 20, to: 15 }] });
    expect(plan.steps[1]).toMatchObject({ kind: "raise", stat: "STR", gain: 5 });
    expect(plan.startStats).toEqual(stats(10, 20));
  });

  it("reports gains it cannot compute as unavailable and keeps unchanged levels apart", () => {
    const plan = levelPlan(path(stats(10, 20), [
      step(50, stats(10, 20), 500, null),
      step(51, stats(10, 21), null, "dex", 3),
      step(52, stats(10, 22), 512, "dex"),
      step(53, stats(10, 22), 512, null),
    ]))!;

    expect(plan.steps.map((entry) => [entry.kind, levelRange(entry), entry.gain])).toEqual([["raise", "Lv 51-52", 12], ["unchanged", "Lv 53", 0]]);
    expect(plan.steps[0].levels.map((level) => [level.gain, level.requirementGap])).toEqual([[null, 3], [null, 0]]);
  });

  it("is empty without steps", () => {
    expect(levelPlan(path(stats(10, 20), []))).toBeNull();
  });
});

describe("the compare lane", () => {
  const [first, second, third] = ["Keen", "Blood", "Heavy"].map((affinity) => solvedBuild({ affinity }));
  const rows = [first, second, third];

  it("uses Compare's target first", () => {
    expect(compareLaneFor(first, third, [second], rows)).toEqual({ row: third, source: "Compare target" });
  });

  it("falls back to the first pinned build ranked in these results", () => {
    const earlierSearch = solvedBuild({ affinity: "Cold" });
    expect(compareLaneFor(first, null, [first, earlierSearch, third], rows)).toEqual({ row: third, source: "Pinned build" });
  });

  it("falls back to the best-ranked other build without a usable pin", () => {
    expect(compareLaneFor(first, null, [], rows)).toEqual({ row: second, source: "#2 in Rankings" });
    expect(compareLaneFor(second, null, [second], rows)).toEqual({ row: first, source: "#1 in Rankings" });
  });

  it("is empty without a selection or another ranked build", () => {
    expect(compareLaneFor(null, third, [], rows)).toBeNull();
    expect(compareLaneFor(first, null, [], [first])).toBeNull();
  });
});
