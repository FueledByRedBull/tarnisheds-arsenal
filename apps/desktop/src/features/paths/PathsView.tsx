import { ChevronRight, Pause, Play } from "lucide-react";
import { memo, type RefObject, useEffect, useEffectEvent, useId, useMemo, useRef, useState } from "react";
import { api } from "../../lib/api";
import { analysisStatus } from "../../lib/analysis-status";
import { AnalysisFailure, AnalysisProgress, PreviousRunLabel } from "../shared/AnalysisProgress";
import { chartX, chartY, contiguousMetricSegments, niceTicks, paddedMetricDomain } from "../../lib/chart";
import { PATH_RUN, useAnalysisRun, useBuiltRequest } from "../../lib/hooks";
import { statLine } from "../../lib/combat-stats";
import { fixed1, signed1 as signed } from "../../lib/format";
import { glidePill } from "../../lib/motion";
import { objectiveLabel, objectiveUnit } from "../../lib/objectives";
import { clampHorizon, respecChanges, stableSignature } from "../../lib/session";
import { useDesktopStore } from "../../lib/state";
import { OptimizeRequestDto, PathModeId, PathPreviewDto, PathStepDto, SolvedBuildDto } from "../../lib/types";
import { DraftNumberInput } from "../query-strip/DraftNumberInput";
import { WorkspaceHeading } from "../shared/WorkspaceHeading";
import { WorkspaceGate } from "../shared/WorkspaceGate";
import { ChartDataTable } from "../../lib/ChartDataTable";
import { compareLaneFor, levelPlan, levelRange, type PlanLevel, type PlanStep } from "./path-plan";

// Lanes are matched by id, which the native request carries in `title` and echoes back on its
// path; the label is display text only.
const PATH_LANES = { selected: "Selected", compare: "Compare" } as const;
type LaneId = keyof typeof PATH_LANES;
const laneLabel = (path: PathPreviewDto) => PATH_LANES[path.title as LaneId];
const PATH_MODE_NAMES: Record<PathModeId, string> = { no_respec: "No respec", optimum_envelope: "Best per level" };

function useSegmentPill(
  groupRef: RefObject<HTMLDivElement | null>,
  pillRef: RefObject<HTMLSpanElement | null>,
  activeKey: string,
) {
  const placed = useRef({ placed: false });
  useEffect(() => {
    const group = groupRef.current;
    const pill = pillRef.current;
    if (!group || !pill) return;
    const place = (animateMove: boolean) => {
      glidePill(group, pill, 'button[aria-pressed="true"]', placed.current, animateMove);
    };
    const frame = requestAnimationFrame(() => place(true));
    const observer = new ResizeObserver(() => place(false));
    observer.observe(group);
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
    };
  }, [activeKey, groupRef, pillRef]);
}

export function PathsView() {
  const catalog = useDesktopStore((state) => state.catalog);
  const selected = useDesktopStore((state) => state.selected);
  const resultsStale = useDesktopStore((state) => state.resultsStale);
  const compareTarget = useDesktopStore((state) => state.compareTarget);
  const compareBench = useDesktopStore((state) => state.compareBench);
  const rows = useDesktopStore((state) => state.rows);
  const compareLane = useMemo(
    () => compareLaneFor(selected, compareTarget, compareBench, rows),
    [selected, compareTarget, compareBench, rows],
  );
  const target = compareLane?.row ?? null;
  const request = useDesktopStore((state) => state.request);
  const lockedStatMode = useDesktopStore((state) => state.lockedStatMode);
  const horizon = useDesktopStore((state) => state.pathHorizon);
  const setHorizon = useDesktopStore((state) => state.setPathHorizon);
  const pathMode = useDesktopStore((state) => state.pathMode);
  const setPathMode = useDesktopStore((state) => state.setPathMode);
  // The mode the shown plan was made in, which a mode switch leaves on screen until the next run.
  const pathsMode = useDesktopStore((state) => state.pathsMode);
  const paths = useDesktopStore((state) => state.paths);
  const isPathBusy = useDesktopStore((state) => state.isPathBusy);
  const pathProgress = useDesktopStore((state) => state.pathProgress);
  const pushNotice = useDesktopStore((state) => state.pushNotice);
  const pathTraceRequested = useDesktopStore((state) => state.pathTraceRequested);
  const modeGroupRef = useRef<HTMLDivElement>(null);
  const modePillRef = useRef<HTMLSpanElement>(null);
  useSegmentPill(modeGroupRef, modePillRef, `${pathMode}:${resultsStale}`);
  const base = useBuiltRequest(catalog, request, lockedStatMode);
  // The field shows the horizon a run will use: the stored one, limited to the levels left.
  const horizonCap = clampHorizon(request, Number.POSITIVE_INFINITY);
  const effectiveHorizon = clampHorizon(request, horizon);
  const signature = useMemo(
    () => stableSignature({ base, selected, target, horizon: effectiveHorizon, pathMode }),
    [base, selected, target, effectiveHorizon, pathMode],
  );
  const pathSignature = useDesktopStore((state) => state.pathSignature);
  const analysis = useAnalysisRun(PATH_RUN, signature);
  const status = analysisStatus({
    busy: isPathBusy,
    resultSignature: pathSignature,
    requestSignature: signature,
    hasResult: paths.length > 0,
    outcome: analysis.outcome,
  });
  const levels = paths.flatMap((path) => path.steps.map((step) => step.level));

  async function refresh() {
    if (useDesktopStore.getState().resultsStale) return;
    if (!selected) {
      pushNotice({ scope: "paths", tone: "warning", message: "Pick a selected result first." });
      return;
    }
    if (effectiveHorizon <= 0) {
      pushNotice({ scope: "paths", tone: "warning", message: "Combat stats are already capped. There are no levels left to plan." });
      return;
    }
    const requests = [
      { base, solved: selected, levelsAhead: effectiveHorizon, title: "selected", mode: pathMode },
      ...(target ? [{ base, solved: target, levelsAhead: effectiveHorizon, title: "compare", mode: pathMode }] : []),
    ];
    await analysis.start(
      () => api.startPathPreview(requests),
      (finished) => useDesktopStore.getState().setPaths(finished.paths, signature),
    );
  }

  // The palette's "Plan levels" command asks for a plan; claim it once and run it.
  const traceRequested = useEffectEvent(() => {
    if (useDesktopStore.getState().consumePathTraceRequest()) void refresh();
  });
  useEffect(() => {
    if (pathTraceRequested) traceRequested();
  }, [pathTraceRequested]);

  if (resultsStale) {
    return <WorkspaceGate panelClass="paths-panel" title="Paths" requirement="Requires current ranked results"
      heading="Update Rankings before continuing" message="The selected build belongs to the previous query. Go to Rankings, then press Run updated search." />;
  }

  return (
    <section className="workspace-panel paths-panel">
      <div className="workspace-header analysis-workspace-header">
        <WorkspaceHeading title={pathMode === "no_respec" ? "No-respec paths" : "Best build per level"} aboutLabel="About Paths" about={<>
          {pathMode === "no_respec"
            ? "No respec puts each level's point where it helps most, and never moves a point, so the plan never needs a respec."
            : "Best per level shows each level's own best build. A respec is its own step and lists the points it moves."}
          {" "}The selected build and the comparison target keep their weapon, affinity, skill and upgrade.
        </>}>
          {selected
            ? <small className="selected-summary">{selected.weaponName} / {selected.affinity} / +{selected.upgrade} · {objectiveLabel(request.objective)}{target ? ` · vs ${target.weaponName} / ${target.affinity} / +${target.upgrade}` : ""} · next {effectiveHorizon} levels</small>
            : <span id="paths-requires-selection">Requires selected result</span>}
        </WorkspaceHeading>
        <div className="header-controls">
          <div className="segmented" ref={modeGroupRef} role="group" aria-label="Path mode">
            <span className="segment-pill" ref={modePillRef} aria-hidden="true" />
            <button type="button" className={pathMode === "no_respec" ? "active" : ""} aria-pressed={pathMode === "no_respec"} title="One stat point per level, never moved" onClick={() => setPathMode("no_respec")}>No respec</button>
            <button type="button" className={pathMode === "optimum_envelope" ? "active" : ""} aria-pressed={pathMode === "optimum_envelope"} title="The best build at each level, respecs allowed" onClick={() => setPathMode("optimum_envelope")}>Best per level</button>
          </div>
          <label>
            Levels ahead
            <DraftNumberInput value={effectiveHorizon} min={Math.min(1, horizonCap)} max={horizonCap} onCommit={setHorizon} disabled={horizonCap === 0} />
          </label>
          <button type="button" className="analysis-action" onClick={() => void (isPathBusy ? analysis.stop() : refresh())} aria-describedby={!selected && !isPathBusy ? "paths-requires-selection" : undefined} disabled={!selected && !isPathBusy}>
            {isPathBusy ? <Pause size={15} /> : <Play size={15} />}
            {isPathBusy ? "Stop" : "Plan levels"}
          </button>
        </div>
      </div>
      {analysis.failure ? <AnalysisFailure title="Planning failed." reason={analysis.failure} onRetry={() => void refresh()} /> : null}
      <AnalysisProgress
        checked={pathProgress?.checked ?? 0}
        total={pathProgress?.total ?? (paths.length || 1)}
        status={status}
        running="Planning levels"
        completed={`Completed · ${paths.length} build${paths.length === 1 ? "" : "s"}`}
      />
      <div className="path-lanes">
        <LaneSummary title={PATH_LANES.selected} path={paths.find((path) => path.title === "selected")} row={selected} />
        <LaneSummary title={PATH_LANES.compare} path={paths.find((path) => path.title === "compare")} row={target} source={compareLane?.source} />
      </div>
      {paths.length ? <>
        <PreviousRunLabel status={status} range={`${pathsMode === pathMode ? "" : `${PATH_MODE_NAMES[pathsMode]} · `}Lv ${Math.min(...levels)}-${Math.max(...levels)}`} />
        <div className="paths-body">
          <LevelPlanList key={pathSignature ?? "empty"} paths={paths} objective={request.objective} mode={pathsMode} request={request} />
          <PathChart key={`chart:${pathSignature ?? "empty"}`} paths={paths} objective={objectiveLabel(request.objective)} unit={objectiveUnit(request.objective)} />
        </div>
      </> : (
        <div className="path-plan-empty">
          <strong>{horizonCap === 0 ? "No levels left to plan" : `Plan your next ${effectiveHorizon} levels`}</strong>
          <span>{horizonCap === 0
            ? "Combat stats are already capped for this character."
            : selected
              ? `Plan levels lists which stat to raise at each level${target ? " for the selected build and the comparison" : ""}, and what each level adds.`
              : "Select a build in Rankings first."}</span>
        </div>
      )}
    </section>
  );
}

function LaneSummary({ title, path, row, source }: {
  title: string;
  path: PathPreviewDto | undefined;
  row: SolvedBuildDto | null;
  /** Where a compare lane's build comes from. */
  source?: string;
}) {
  const solved = path?.solved ?? row;
  return (
    <div className={`path-lane${solved ? "" : " is-empty"}`}>
      <strong>{title}</strong>
      {solved ? (
        <>
          <span>{solved.weaponName} / {solved.affinity} / {solved.aowName ?? "No skill"} / +{solved.upgrade}</span>
          <small>{source && !path ? `${source} · ` : ""}{path ? `${path.steps.length} steps, final ${fixed1(path.steps.at(-1)?.metric)}` : "Ready to plan"}</small>
        </>
      ) : (
        <span>No other build to compare. Choose one in Compare.</span>
      )}
    </div>
  );
}

// The plan for one lane: where it starts and ends, then one line per run of levels that raise
// the same stat, each respec on its own line, every line expandable to its exact levels.
function LevelPlanList({ paths, objective, mode, request }: {
  paths: PathPreviewDto[];
  objective: Parameters<typeof objectiveLabel>[0];
  mode: PathModeId;
  request: OptimizeRequestDto;
}) {
  const [laneId, setLaneId] = useState<string>("selected");
  const [expanded, setExpanded] = useState<ReadonlySet<number>>(new Set());
  const laneGroupRef = useRef<HTMLDivElement>(null);
  const lanePillRef = useRef<HTMLSpanElement>(null);
  const path = paths.find((candidate) => candidate.title === laneId) ?? paths[0];
  useSegmentPill(laneGroupRef, lanePillRef, `${path.title}:${paths.length}`);
  const plan = useMemo(() => levelPlan(path), [path]);
  const startRespec = useMemo(() => respecChanges(path.solved, request), [path, request]);
  const headingId = useId();
  const unit = objectiveUnit(objective);
  if (!plan) return null;
  const rate = (step: PlanStep) => (step.gain === null ? null : step.gain / step.levels.length);
  const topRate = Math.max(0, ...plan.steps.map((step) => rate(step) ?? 0));
  const topLevelGain = Math.max(0, ...plan.steps.flatMap((step) => step.levels.map((level) => level.gain ?? 0)));
  const total = plan.startMetric !== null && plan.endMetric !== null ? plan.endMetric - plan.startMetric : null;
  const allOpen = plan.steps.length > 0 && plan.steps.every((step) => expanded.has(step.firstLevel));
  const toggle = (level: number) => setExpanded((current) => {
    const next = new Set(current);
    if (!next.delete(level)) next.add(level);
    return next;
  });

  return (
    <section className="level-plan" data-lane={path.title} aria-labelledby={headingId}>
      <div className="level-plan-head">
        <h2 id={headingId}>Level-up plan</h2>
        {paths.length > 1 ? (
          <div className="segmented plan-lane-switch" ref={laneGroupRef} role="group" aria-label="Plan for">
            <span className="segment-pill" ref={lanePillRef} aria-hidden="true" />
            {paths.map((candidate) => (
              <button type="button" key={candidate.title} className={candidate === path ? "active" : ""} aria-pressed={candidate === path}
                onClick={() => setLaneId(candidate.title)}>{laneLabel(candidate)}</button>
            ))}
          </div>
        ) : null}
      </div>
      <dl className="plan-summary">
        <div><dt>Levels</dt><dd>Lv {plan.startLevel} → {plan.endLevel}</dd></div>
        <div>
          <dt>{objectiveLabel(objective)}</dt>
          <dd>
            {fixed1(plan.startMetric)} → {fixed1(plan.endMetric)} {unit}{total !== null ? <b> {signed(total)}</b> : null}
            {plan.steps[0]?.initial ? <small className="plan-summary-note"> from Lv {plan.startLevel} after the first respec</small> : null}
          </dd>
        </div>
        <div>
          <dt>Starting stats</dt>
          <dd>
            {statLine(plan.startStats)}
            {startRespec.length
              ? <small className="plan-summary-note"> Starts from this build&apos;s stats (a respec from your entered stats: {startRespec.join(", ")})</small>
              : null}
          </dd>
        </div>
        <div><dt>Final stats</dt><dd>{statLine(plan.finalStats)}</dd></div>
        <div><dt>Never levelled</dt><dd>{plan.neverLevelled.length ? plan.neverLevelled.join(", ") : "None: every stat gets points"}</dd></div>
        {mode === "optimum_envelope" ? <div><dt>Respecs</dt><dd>{plan.respecs || "None"}</dd></div> : null}
      </dl>
      {plan.steps.length ? (
        <>
          <div className="plan-list-tools">
            <span>{plan.steps.length} step{plan.steps.length === 1 ? "" : "s"} · gain per level shows where returns fall</span>
            <button type="button" onClick={() => setExpanded(allOpen ? new Set() : new Set(plan.steps.map((step) => step.firstLevel)))}>
              {allOpen ? "Collapse all" : "Expand all"}
            </button>
          </div>
          <ol className="plan-steps" aria-label="Level-up steps">
            {plan.steps.map((step) => {
              const open = expanded.has(step.firstLevel);
              const detailId = `${headingId}-${step.firstLevel}`;
              const stepRate = rate(step);
              return (
                <li className={`plan-step kind-${step.kind}`} key={`${step.kind}-${step.firstLevel}`}>
                  <button type="button" className="plan-run-toggle" aria-expanded={open} aria-controls={detailId} onClick={() => toggle(step.firstLevel)}>
                    <ChevronRight size={15} aria-hidden="true" />
                    <span className="plan-levels">{levelRange(step)}</span>
                    <span className="plan-action">{stepAction(step)}</span>
                    <span className="plan-gain">{step.initial ? "Before the first level" : step.gain === null ? "Gain unavailable" : `${signed(step.gain)} ${unit}${step.levels.length > 1 ? " total" : ""}`}</span>
                    <span className="plan-rate">
                      {stepRate === null ? null : <><GainBar value={stepRate} top={topRate} /><small>{signed(stepRate)} per level</small></>}
                    </span>
                  </button>
                  {open ? <PlanLevels id={detailId} step={step} unit={unit} topGain={topLevelGain} /> : null}
                </li>
              );
            })}
          </ol>
        </>
      ) : <p className="plan-note">The plan has only its starting level.</p>}
    </section>
  );
}

function stepAction(step: PlanStep): string {
  if (step.kind === "raise") return `${step.stat} +${step.levels.length}`;
  if (step.kind === "unchanged") return "No stat changes";
  const moves = step.moves.map((move) => `${move.label} ${move.from}→${move.to}`).join(", ");
  return `${step.initial ? "Respec first" : "Respec"}: ${moves}`;
}

function GainBar({ value, top }: { value: number | null; top: number }) {
  const width = value === null || value <= 0 || top <= 0 ? 0 : Math.max(4, value / top * 100);
  return <span className="gain-bar" aria-hidden="true"><i style={{ width: `${width}%` }} /></span>;
}

function PlanLevels({ id, step, unit, topGain }: { id: string; step: PlanStep; unit: string; topGain: number }) {
  return (
    <table className="plan-levels-table" id={id}>
      <caption className="sr-only">{levelRange(step)}, level by level</caption>
      <thead><tr><th scope="col">Level</th><th scope="col">Stats</th><th scope="col">{unit}</th><th scope="col">Gain</th></tr></thead>
      <tbody>
        {step.levels.map((level) => (
          <tr key={level.level}>
            <th scope="row">{level.level}</th>
            <td>{statLine(level.stats)}{level.requirementGap > 0 ? <small> · Requirement gap {level.requirementGap}</small> : null}</td>
            <td>{level.metric === null ? "Unavailable" : fixed1(level.metric)}</td>
            <td><LevelGain level={level} topGain={topGain} initial={step.initial} /></td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function LevelGain({ level, topGain, initial }: { level: PlanLevel; topGain: number; initial: boolean }) {
  if (initial) return <span className="plan-gain-cell">Starting level</span>;
  if (level.gain === null) return <span className="plan-gain-cell">Gain unavailable</span>;
  return <span className="plan-gain-cell"><GainBar value={level.gain} top={topGain} />{signed(level.gain)}</span>;
}

// Respecs are the allocation changes a chart can mark exactly: each is one step in the plan.
const isRespec = (step: PathStepDto) => step.addedStat === "respec" && step.metric !== null;

// Memoised: progress polls re-render the view, but the chart changes only with its paths.
const PathChart = memo(function PathChart({ paths, objective, unit }: { paths: PathPreviewDto[]; objective: string; unit: string }) {
  const [pointIndex, setPointIndex] = useState(0);
  const values = paths.flatMap((path) => path.steps.map((step) => step.metric).filter((metric): metric is number => metric !== null));
  const domain = paddedMetricDomain(values);
  const levels = [...new Set(paths.flatMap((path) => path.steps.map((step) => step.level)))].sort((a, b) => a - b);
  const firstLevel = levels[0] ?? 0;
  const lastLevel = levels.at(-1) ?? firstLevel;
  const selectedIndex = Math.min(pointIndex, Math.max(0, levels.length - 1));
  const selectedLevel = levels[selectedIndex];
  const x = (level: number) => chartX(level, firstLevel, lastLevel);
  const y = (metric: number | null) => chartY(metric, domain);
  const axisMetrics = niceTicks(domain);
  const axisLevels = [...new Set(Array.from({ length: 5 }, (_, index) => Math.round(firstLevel + (lastLevel - firstLevel) * index / 4)))];
  const hasRespecs = paths.some((path) => path.steps.some(isRespec));
  const inspected = paths.map((path) => {
    const index = path.steps.findIndex((step) => step.level === selectedLevel);
    const step = path.steps[index];
    const previous = path.steps[index - 1]?.metric ?? null;
    const gain = index > 0 && step?.metric != null && previous !== null ? step.metric - previous : null;
    return { id: path.title, title: laneLabel(path), step, gain, first: index === 0 };
  });
  const valueText = `Level ${selectedLevel}; ${inspected.map(({ title, step }) => `${title} ${step?.metric == null ? "unavailable" : `${fixed1(step.metric)} ${unit}`}`).join("; ")}`;
  return (
    <figure className="path-chart" aria-label={`${objective} by character level for ${paths.length} path lanes`}>
      <figcaption>
        <span><strong>{objective.endsWith(unit) ? objective : `${objective} (${unit})`}</strong></span>
        <span>Level {firstLevel} to {lastLevel}</span>
      </figcaption>
      <div className="chart-legend" role="group" aria-label="Path chart legend">
        {paths.map((path, index) => <span className={`series-${index}`} key={path.title}>{laneLabel(path)}</span>)}
        {hasRespecs ? <span className="path-marker-key">◆ Respec</span> : null}
      </div>
      <div className="path-plot">
        <div className="path-y-axis" aria-hidden="true">
          {axisMetrics.map((metric) => <span key={metric} style={{ top: `${y(metric) / 2.2}%` }}>{metric}</span>)}
        </div>
        <svg viewBox="0 0 1000 220" preserveAspectRatio="none" aria-hidden="true" onPointerMove={event => {
          const bounds = event.currentTarget.getBoundingClientRect();
          const level = firstLevel + ((event.clientX - bounds.left) / bounds.width * 1000 - 12) / 976 * (lastLevel - firstLevel);
          setPointIndex(levels.reduce((best, candidate, index) => Math.abs(candidate - level) < Math.abs(levels[best] - level) ? index : best, 0));
        }}>
          {axisMetrics.map((metric) => <line className="path-grid-line" x1="12" x2="988" y1={y(metric)} y2={y(metric)} key={metric} />)}
          <line className="path-cursor" x1={x(selectedLevel)} x2={x(selectedLevel)} y1="14" y2="206" />
          {paths.map((path, pathIndex) => {
            const point = inspected[pathIndex].step;
            return <g className={`path-series-group series-${pathIndex}`} key={path.title}>
              {contiguousMetricSegments(path.steps).map((segment, index) => <g key={index}>
                <polyline className="path-series" points={segment.map(step => `${x(step.level)},${y(step.metric)}`).join(" ")} />
                {segment.length === 1 ? <circle className="path-isolated-point" cx={x(segment[0].level)} cy={y(segment[0].metric)} r="4" /> : null}
              </g>)}
              {path.steps.filter(isRespec).map(step => (
                <rect className="path-change-marker" key={step.level} x={x(step.level) - 4} y={y(step.metric) - 4} width="8" height="8"
                  transform={`rotate(45 ${x(step.level)} ${y(step.metric)})`} />
              ))}
              {point?.metric != null ? <circle className="path-selected-point" cx={x(point.level)} cy={y(point.metric)} r="5" /> : null}
            </g>;
          })}
        </svg>
        <div className="path-x-axis" aria-hidden="true">
          {axisLevels.map(level => <span key={level} style={{ left: `${x(level) / 10}%` }}>{level}</span>)}
        </div>
      </div>
      <label className="path-inspect-control">
        Character level
        <input type="range" aria-label="Inspect path level" aria-valuetext={valueText} min={0} max={levels.length - 1} value={selectedIndex} onChange={event => setPointIndex(Number(event.target.value))} />
      </label>
      <div className="path-point-summary">
        <strong>Level {selectedLevel}</strong>
        {inspected.map(({ id, title, step, gain, first }, index) => <span className={`series-${index}`} key={id}>
          {title} <b>{step?.metric == null ? "Unavailable" : `${fixed1(step.metric)} ${unit}`}</b>
          <small>{first ? "Starting level" : `${gain === null ? "Gain unavailable" : `Gain ${signed(gain)}`} · ${step?.addedStat === "respec" ? "Respec" : step?.addedStat ? `Added ${step.addedStat.toUpperCase()}` : "No stat added"}`}</small>
        </span>)}
      </div>
      <ChartDataTable caption={`${objective} (${unit}) path values by character level`} headers={["Lane", "Level", `${objective} (${unit})`, "Gain"]}
        rows={paths.flatMap((path) => path.steps.map((step, index) => {
          const previous = path.steps[index - 1]?.metric ?? null;
          const gain = index > 0 && step.metric !== null && previous !== null ? signed(step.metric - previous) : "-";
          return [laneLabel(path), String(step.level), `${fixed1(step.metric)} ${unit}`, gain];
        }))} />
    </figure>
  );
});
