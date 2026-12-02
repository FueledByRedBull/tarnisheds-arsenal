import { COMBAT_STATS } from "../../lib/combat-stats";
import { rowFingerprint } from "../../lib/session";
import type { CombatStateDto, PathPreviewDto, SolvedBuildDto } from "../../lib/types";

export interface PlanLevel {
  level: number;
  metric: number | null;
  /** Change from the previous level; null when either value is unavailable. */
  gain: number | null;
  stats: CombatStateDto;
  requirementGap: number;
}

export interface StatMove {
  label: string;
  from: number;
  to: number;
}

/**
 * One line of a level-up plan: consecutive levels that each add a point to the same stat, a
 * respec (always its own step), or consecutive levels that change nothing. `gain` is exact:
 * the value after the step's last level minus the value before its first, or null when either
 * is unavailable.
 */
export interface PlanStep {
  kind: "raise" | "respec" | "unchanged";
  /** The raised stat's label (DEX), only for a raise. */
  stat: string | null;
  firstLevel: number;
  lastLevel: number;
  levels: PlanLevel[];
  gain: number | null;
  /** Points a respec moves, as each changed stat's value before and after. */
  moves: StatMove[];
  /** A respec the best build needs at the starting level, before any level-up. */
  initial: boolean;
}

export interface LevelPlan {
  startLevel: number;
  endLevel: number;
  startMetric: number | null;
  endMetric: number | null;
  startStats: CombatStateDto;
  finalStats: CombatStateDto;
  /** Labels of the stats no step ever raised. */
  neverLevelled: string[];
  steps: PlanStep[];
  respecs: number;
}

export function statMoves(before: CombatStateDto, after: CombatStateDto): StatMove[] {
  return COMBAT_STATS.filter(({ key }) => before[key] !== after[key])
    .map(({ key, label }) => ({ label, from: before[key], to: after[key] }));
}

export function levelPlan(path: PathPreviewDto): LevelPlan | null {
  const first = path.steps[0];
  const last = path.steps.at(-1);
  if (!first || !last) return null;
  const startStats = path.solved.stats;
  const steps: PlanStep[] = [];
  const raised = new Set<string>();
  const noteRaises = (before: CombatStateDto, after: CombatStateDto) => {
    for (const move of statMoves(before, after)) if (move.to > move.from) raised.add(move.label);
  };

  // The best build at the starting level can differ from the selected one (Best per level
  // ignores stat locks); that difference is a respec before the first level-up.
  const initialMoves = statMoves(startStats, first.stats);
  if (initialMoves.length) {
    noteRaises(startStats, first.stats);
    steps.push({
      kind: "respec", stat: null, firstLevel: first.level, lastLevel: first.level, gain: null, moves: initialMoves, initial: true,
      levels: [{ level: first.level, metric: first.metric, gain: null, stats: first.stats, requirementGap: first.requirementGap }],
    });
  }

  for (let index = 1; index < path.steps.length; index += 1) {
    const previous = path.steps[index - 1];
    const step = path.steps[index];
    noteRaises(previous.stats, step.stats);
    const kind = step.addedStat === "respec" ? "respec" : step.addedStat ? "raise" : "unchanged";
    const stat = kind === "raise" ? step.addedStat!.toUpperCase() : null;
    const level: PlanLevel = {
      level: step.level,
      metric: step.metric,
      gain: step.metric !== null && previous.metric !== null ? step.metric - previous.metric : null,
      stats: step.stats,
      requirementGap: step.requirementGap,
    };
    const open = steps.at(-1);
    if (open && kind !== "respec" && open.kind === kind && open.stat === stat) {
      open.levels.push(level);
      open.lastLevel = step.level;
      continue;
    }
    steps.push({
      kind, stat, firstLevel: step.level, lastLevel: step.level, levels: [level], gain: null, initial: false,
      moves: kind === "respec" ? statMoves(previous.stats, step.stats) : [],
    });
  }

  // A step's gain spans from the value before its first level to its last level's value.
  for (const step of steps) {
    if (step.initial) continue;
    const startIndex = path.steps.findIndex((candidate) => candidate.level === step.firstLevel);
    const before = path.steps[startIndex - 1]?.metric ?? null;
    const after = step.levels.at(-1)!.metric;
    step.gain = before !== null && after !== null ? after - before : null;
  }

  return {
    startLevel: first.level,
    endLevel: last.level,
    startMetric: first.metric,
    endMetric: last.metric,
    startStats,
    finalStats: last.stats,
    neverLevelled: COMBAT_STATS.filter(({ label }) => !raised.has(label)).map(({ label }) => label),
    steps,
    respecs: steps.filter((step) => step.kind === "respec").length,
  };
}

export interface CompareLane {
  row: SolvedBuildDto;
  /** Where the build comes from, as the lane says it. */
  source: string;
}

/**
 * The build Paths plans beside the selected one: Compare's target, else the first pin ranked in
 * these results, else the best-ranked other build. A pin from an earlier search is skipped,
 * since only Compare can re-solve it for the current query.
 */
export function compareLaneFor(
  selected: SolvedBuildDto | null,
  compareTarget: SolvedBuildDto | null,
  compareBench: SolvedBuildDto[],
  rows: SolvedBuildDto[],
): CompareLane | null {
  if (!selected) return null;
  if (compareTarget) return { row: compareTarget, source: "Compare target" };
  const selectedKey = rowFingerprint(selected);
  const ranks = new Map(rows.map((row, rank) => [rowFingerprint(row), rank]));
  const pinned = compareBench.find((row) => rowFingerprint(row) !== selectedKey && ranks.has(rowFingerprint(row)));
  if (pinned) return { row: rows[ranks.get(rowFingerprint(pinned))!], source: "Pinned build" };
  const rank = rows.findIndex((row) => rowFingerprint(row) !== selectedKey);
  return rank < 0 ? null : { row: rows[rank], source: `#${rank + 1} in Rankings` };
}

/** The steps' levels as "Lv 61" or "Lv 61-72". */
export function levelRange(step: Pick<PlanStep, "firstLevel" | "lastLevel">): string {
  return step.firstLevel === step.lastLevel ? `Lv ${step.firstLevel}` : `Lv ${step.firstLevel}-${step.lastLevel}`;
}
