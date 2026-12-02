import { describe, expect, it } from "vitest";
import type { AffinityBreakpointDto, AffinityWatchLineDto } from "../../lib/types";
import { affinityVerdict } from "./affinity-verdict";

const line = (affinity: string, metrics: number[]): AffinityWatchLineDto => ({
  affinity,
  points: metrics.map((metric, index) => ({ level: 60 + index * 20, metric })),
  startMetric: metrics[0],
  endMetric: metrics.at(-1)!,
  finalBuild: null,
});
const crossover = (level: number, outgoingAffinity: string, incomingAffinity: string): AffinityBreakpointDto => ({
  level, outgoingAffinity, incomingAffinity, outgoingMetric: 1, incomingMetric: 2, lead: 1, leadPercent: 1, quality: "clear",
});

describe("the affinity verdict", () => {
  it("says plainly when one affinity wins at every level", () => {
    expect(affinityVerdict({ lines: [line("Keen", [500, 600, 700]), line("Heavy", [480, 560, 650])], breakpoints: [] }, "Seppuku"))
      .toBe("Keen stays best from Lv 60 to 100.");
  });

  it("explains a single qualifying affinity by the fixed skill", () => {
    expect(affinityVerdict({ lines: [line("Blood", [500, 600])], breakpoints: [] }, "Seppuku"))
      .toBe("Only Blood qualifies: Seppuku stays fixed, and affinities it cannot use are left out. Nothing to compare from Lv 60 to 80.");
    expect(affinityVerdict({ lines: [line("Unique", [500, 600])], breakpoints: [] }, null))
      .toBe("Only Unique qualifies for this weapon, so there is nothing to compare from Lv 60 to 80.");
  });

  it("names each change of the best affinity in level order", () => {
    expect(affinityVerdict({
      lines: [line("Heavy", [400, 600, 800]), line("Keen", [500, 550, 600])],
      breakpoints: [crossover(80, "Keen", "Heavy")],
    }, null)).toBe("Keen is best from Lv 60, then Heavy from Lv 80, to Lv 100.");
  });

  it("has nothing to say without lines", () => {
    expect(affinityVerdict({ lines: [], breakpoints: [] }, null)).toBeNull();
  });
});
