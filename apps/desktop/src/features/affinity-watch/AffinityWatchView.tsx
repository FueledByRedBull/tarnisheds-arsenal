import { Pause, Play } from "lucide-react";
import { memo, useMemo, useState } from "react";
import { api } from "../../lib/api";
import { analysisStatus } from "../../lib/analysis-status";
import { AnalysisFailure, AnalysisProgress, PreviousRunLabel } from "../shared/AnalysisProgress";
import { chartX, chartY, contiguousMetricSegments, niceTicks, paddedMetricDomain } from "../../lib/chart";
import { AFFINITY_RUN, useAnalysisRun, useBuiltRequest, useWeaponProfileResource } from "../../lib/hooks";
import { statLine } from "../../lib/combat-stats";
import { fixed1, signed1 } from "../../lib/format";
import { objectiveLabel, objectiveUnit } from "../../lib/objectives";
import { clampHorizon, stableSignature } from "../../lib/session";
import { useDesktopStore } from "../../lib/state";
import { AffinityWatchPayloadDto } from "../../lib/types";
import { DraftNumberInput } from "../query-strip/DraftNumberInput";
import { WorkspaceHeading } from "../shared/WorkspaceHeading";
import { WorkspaceGate } from "../shared/WorkspaceGate";
import { ChartDataTable } from "../../lib/ChartDataTable";
import { AFFINITY_STROKE_WIDTH, AFFINITY_SWATCH_WIDTH, affinityLineStyle } from "./affinity-style";
import { affinityVerdict } from "./affinity-verdict";

export function AffinityWatchView() {
  const catalog = useDesktopStore((state) => state.catalog);
  const selected = useDesktopStore((state) => state.selected);
  const resultsStale = useDesktopStore((state) => state.resultsStale);
  const request = useDesktopStore((state) => state.request);
  const lockedStatMode = useDesktopStore((state) => state.lockedStatMode);
  const horizon = useDesktopStore((state) => state.affinityHorizon);
  const setHorizon = useDesktopStore((state) => state.setAffinityHorizon);
  const payload = useDesktopStore((state) => state.affinityPayload);
  const isAffinityBusy = useDesktopStore((state) => state.isAffinityBusy);
  const affinityProgress = useDesktopStore((state) => state.affinityProgress);
  const pushNotice = useDesktopStore((state) => state.pushNotice);
  const base = useBuiltRequest(catalog, request, lockedStatMode);
  // The field shows the horizon a run will use: the stored one, limited to the levels left.
  const horizonCap = clampHorizon(request, Number.POSITIVE_INFINITY);
  const effectiveHorizon = clampHorizon(request, horizon);
  const signature = useMemo(
    () => stableSignature({ base, selected, horizon: effectiveHorizon }),
    [base, selected, effectiveHorizon],
  );
  const affinitySignature = useDesktopStore((state) => state.affinitySignature);
  const analysis = useAnalysisRun(AFFINITY_RUN, signature);
  const status = analysisStatus({
    busy: isAffinityBusy,
    resultSignature: affinitySignature,
    requestSignature: signature,
    hasResult: payload !== null,
    outcome: analysis.outcome,
  });
  const levels = payload?.lines.flatMap((line) => line.points.map((point) => point.level)) ?? [];
  // A Unique or Somber weapon keeps one affinity, so a watch would draw a single line. Until the
  // profile loads the watch stays available; the result would still be correct.
  const weaponProfile = useWeaponProfileResource(request.profileId, selected?.weaponName ?? null, selected?.affinity ?? null).profile;
  const fixedAffinity = selected && weaponProfile && weaponProfile.affinities.length <= 1 ? selected : null;
  // The verdict names the skill the result was watched with, which travels with its build.
  const verdict = payload ? affinityVerdict(payload, payload.lines[0]?.finalBuild?.aowName ?? selected?.aowName ?? null) : null;

  async function refresh() {
    if (useDesktopStore.getState().resultsStale) return;
    if (!selected) {
      pushNotice({ scope: "affinity_watch", tone: "warning", message: "Pick a selected result first." });
      return;
    }
    if (effectiveHorizon <= 0) {
      pushNotice({ scope: "affinity_watch", tone: "warning", message: "Combat stats are already capped. There is no forward horizon to inspect." });
      return;
    }
    await analysis.start(
      () => api.startAffinityWatch(base, selected, effectiveHorizon),
      (finished) => useDesktopStore.getState().setAffinityPayload(finished.payload, signature),
    );
  }

  if (resultsStale) {
    return <WorkspaceGate panelClass="affinity-panel" title="Affinity Watch" requirement="Requires current ranked results"
      heading="Update Rankings before continuing" message="The selected build belongs to the previous query. Go to Rankings, then press Run updated search." />;
  }

  return (
    <section className="workspace-panel affinity-panel">
      <div className="workspace-header analysis-workspace-header">
        <WorkspaceHeading title="Affinity Watch" aboutLabel="About Affinity Watch" about={<>
          Each affinity optimizes its own combat stats at the same level budget, ignoring exact stat locks but keeping
          minimums. The selected skill and upgrade stay fixed, and affinities the skill cannot use are left out. A crossover
          marks the level where another affinity becomes the best.
        </>}>
          {selected
            ? <small className="selected-summary">{selected.weaponName} / {selected.affinity} / {selected.aowName ?? "No skill"} / +{selected.upgrade} · {objectiveLabel(request.objective)} over the next {effectiveHorizon} levels</small>
            : <span id="affinity-requires-selection">Requires selected result</span>}
        </WorkspaceHeading>
        <div className="header-controls">
          <label>
            Levels ahead
            <DraftNumberInput value={effectiveHorizon} min={Math.min(1, horizonCap)} max={horizonCap} onCommit={setHorizon} disabled={horizonCap === 0} />
          </label>
          <button type="button" className="analysis-action analysis-action-tonal" onClick={() => void (isAffinityBusy ? analysis.stop() : refresh())}
            aria-describedby={isAffinityBusy ? undefined : !selected ? "affinity-requires-selection" : fixedAffinity ? "affinity-fixed-note" : undefined}
            disabled={!isAffinityBusy && (!selected || fixedAffinity !== null)}>
            {isAffinityBusy ? <Pause size={15} /> : <Play size={15} />}
            {isAffinityBusy ? "Stop" : "Watch affinities"}
          </button>
        </div>
      </div>
      {analysis.failure ? <AnalysisFailure title="Affinity watch failed." reason={analysis.failure} onRetry={() => void refresh()} /> : null}
      <AnalysisProgress
        checked={affinityProgress?.checked ?? 0}
        total={affinityProgress?.total ?? (payload?.lines.length || 1)}
        status={status}
        running="Watching affinities"
        completed={`Completed · ${payload?.lines.length ?? 0} affinit${payload?.lines.length === 1 ? "y" : "ies"}`}
      />
      {payload && levels.length ? <PreviousRunLabel status={status} range={`Lv ${Math.min(...levels)}-${Math.max(...levels)}`} /> : null}
      {fixedAffinity ? (
        <div className="affinity-fixed-note" role="note" id="affinity-fixed-note">
          <strong>{fixedAffinity.weaponName} keeps its {fixedAffinity.affinity} affinity</strong>
          <span>
            This weapon cannot take another affinity, so there is only one line to watch. Affinity Watch compares the
            affinities a weapon can be infused with; select a weapon that accepts Ashes of War to use it.
          </span>
        </div>
      ) : (
        <>
          {verdict ? <p className="affinity-verdict" data-crossovers={payload?.breakpoints.length ?? 0}>{verdict}</p> : null}
          <AffinityChart payload={payload} objective={objectiveLabel(request.objective)} unit={objectiveUnit(request.objective)}
            emptyMessage={horizonCap === 0 ? "Combat stats are already capped for this character." : selected ? "Watch affinities to see each one's curve and where the best changes." : "Select a build in Rankings first."} />
        </>
      )}
      {/* Before a run the chart says what to do; a header over no rows would only add noise. */}
      {payload?.lines.length && !fixedAffinity ? <>
        <div className="affinity-ranking-head">
          <h3>End-level rankings</h3>
          {levels.length ? <small>Sorted at Lv {Math.max(...levels)}</small> : null}
        </div>
        <div className="affinity-ranking" role="table" aria-label="Affinity watch rankings">
          <div className="affinity-row table-header" role="row">
            {["Rank at end", "Affinity", `Start (${objectiveUnit(request.objective)})`, `End (${objectiveUnit(request.objective)})`, "Final stats"].map((label) => <span role="columnheader" key={label}>{label}</span>)}
          </div>
          {payload.lines.map((line, index) => (
            <div className="affinity-row" key={line.affinity} role="row">
              <b role="cell">{index + 1}</b>
              <strong role="cell">{line.affinity}</strong>
              <span role="cell">{endpointMetric(line.startMetric)}</span>
              <span role="cell">{endpointMetric(line.endMetric)}</span>
              <small role="cell">{line.finalBuild ? statLine(line.finalBuild.stats) : "Unavailable"}</small>
            </div>
          ))}
        </div>
      </> : null}
      {/* With no crossover the verdict above says so; an empty table would only add a header. */}
      {payload?.breakpoints.length && !fixedAffinity ? <div className="crossover-table" role="table" aria-label="Affinity watch breakpoints">
        <div role="row" className="table-header">
          {["Level", "Best affinity changes", "Old / new and lead"].map((label) => <span role="columnheader" key={label}>{label}</span>)}
        </div>
        {payload.breakpoints.map((point) => (
          <div key={`${point.level}-${point.incomingAffinity}`} role="row">
            <span role="cell">Level {point.level}</span>
            <strong role="cell">{point.outgoingAffinity} to {point.incomingAffinity}</strong>
            <span role="cell">{fixed1(point.outgoingMetric)} / {fixed1(point.incomingMetric)} {objectiveUnit(request.objective)} · {signed1(point.lead)} {objectiveUnit(request.objective)} ({fixed1(point.leadPercent)}%) · {leadQuality(point.quality)}</span>
          </div>
        ))}
      </div> : null}
    </section>
  );
}

// The native side grades a crossover's lead as tie, narrow (under 1%) or clear.
function leadQuality(quality: string): string {
  return quality === "tie" ? "a tie" : quality === "narrow" ? "narrow lead" : quality === "clear" ? "clear lead" : quality;
}

function endpointMetric(value: number | null): string {
  return value === null ? "Unavailable" : fixed1(value);
}

// Memoised: progress polls re-render the view, but the chart changes only with its payload.
const AffinityChart = memo(function AffinityChart({ payload, objective, unit, emptyMessage }: {
  payload: AffinityWatchPayloadDto | null;
  objective: string;
  unit: string;
  emptyMessage: string;
}) {
  const values = payload?.lines.flatMap((line) => line.points.map((point) => point.metric).filter((metric): metric is number => metric !== null)) ?? [];
  const domain = paddedMetricDomain(values);
  const axisMetrics = niceTicks(domain);
  const levels = payload?.lines.flatMap((line) => line.points.map((point) => point.level)) ?? [];
  const firstLevel = levels.length ? Math.min(...levels) : null;
  const lastLevel = levels.length ? Math.max(...levels) : null;
  const plotFirstLevel = firstLevel ?? 0;
  const plotLastLevel = lastLevel ?? plotFirstLevel;
  const hasLines = Boolean(payload?.lines.length && firstLevel !== null && lastLevel !== null);
  // The inspected level, as in Paths: the pointer over the chart or the slider below it moves it.
  const [pointIndex, setPointIndex] = useState(0);
  const [focusedAffinity, setFocusedAffinity] = useState<string | null>(null);
  const activeFocusedAffinity = focusedAffinity && payload?.lines.some((line) => line.affinity === focusedAffinity)
    ? focusedAffinity
    : null;
  const getSeriesState = (affinity: string): "focused" | "dimmed" | undefined =>
    activeFocusedAffinity === null ? undefined : activeFocusedAffinity === affinity ? "focused" : "dimmed";
  const uniqueLevels = [...new Set(levels)].sort((a, b) => a - b);
  const selectedIndex = Math.min(pointIndex, Math.max(0, uniqueLevels.length - 1));
  const selectedLevel = uniqueLevels[selectedIndex] ?? plotFirstLevel;
  const activeX = chartX(selectedLevel, plotFirstLevel, plotLastLevel);
  const inspected = payload?.lines.map((line, index) => ({
    seriesIndex: index,
    affinity: line.affinity,
    style: affinityLineStyle(index),
    metric: line.points.find((point) => point.level === selectedLevel)?.metric ?? null,
  })) ?? [];
  const inspectedSorted = [...inspected].sort((a, b) => {
    if (a.metric === null && b.metric === null) return a.seriesIndex - b.seriesIndex;
    if (a.metric === null) return 1;
    if (b.metric === null) return -1;
    if (b.metric !== a.metric) return b.metric - a.metric;
    return a.seriesIndex - b.seriesIndex;
  });
  const xTicks = (() => {
    if (firstLevel === null || lastLevel === null) return [];
    const span = lastLevel - firstLevel;
    if (span <= 0) return [firstLevel];
    if (span < 4) return uniqueLevels;
    return [...new Set([
      firstLevel,
      Math.round(firstLevel + span * 0.25),
      Math.round(firstLevel + span * 0.5),
      Math.round(firstLevel + span * 0.75),
      lastLevel,
    ])].sort((a, b) => a - b);
  })();
  const best = Math.max(...inspected.map(({ metric }) => metric ?? Number.NEGATIVE_INFINITY));
  const valueText = `Level ${selectedLevel}; ${inspected.map(({ affinity, metric }) => `${affinity} ${metric === null ? "unavailable" : `${fixed1(metric)} ${unit}`}`).join("; ")}`;
  return (
    <figure className="affinity-chart" aria-label={`${objective} by character level for ${payload?.lines.length ?? 0} affinities`}>
      <figcaption>
        <span><strong>{objective.endsWith(unit) ? objective : `${objective} (${unit})`}</strong></span>
        <span>{hasLines ? `Level ${firstLevel} to ${lastLevel}` : "Awaiting analysis"}</span>
      </figcaption>
      {hasLines ? (
        <>
          <div className="affinity-legend chart-legend" role="group" aria-label="Affinity chart legend">
            {payload?.lines.map((line, index) => {
              const style = affinityLineStyle(index);
              const seriesState = getSeriesState(line.affinity);
              const isFocused = activeFocusedAffinity === line.affinity;
              return (
                <span key={line.affinity} className="affinity-legend-item" data-series-state={seriesState}>
                  <button
                    type="button"
                    className="affinity-legend-toggle"
                    aria-pressed={isFocused}
                    onClick={() => setFocusedAffinity(isFocused ? null : line.affinity)}
                  >
                    <svg
                      className="affinity-swatch"
                      width={AFFINITY_SWATCH_WIDTH}
                      height="12"
                      style={{ width: AFFINITY_SWATCH_WIDTH, height: 12 }}
                      viewBox={`0 0 ${AFFINITY_SWATCH_WIDTH} 12`}
                      aria-hidden="true"
                    >
                      <line x1={AFFINITY_STROKE_WIDTH / 2} x2={AFFINITY_SWATCH_WIDTH - AFFINITY_STROKE_WIDTH / 2} y1="6" y2="6" stroke={style.color}
                        strokeWidth={AFFINITY_STROKE_WIDTH} strokeLinecap="round" strokeDasharray={style.dash} />
                      <AffinitySeriesMarker
                        className="affinity-swatch-marker"
                        index={index}
                        x={AFFINITY_SWATCH_WIDTH / 2}
                        y={6}
                        color={style.color}
                        scale={0.85}
                      />
                    </svg>
                    <strong>{line.affinity}</strong>
                    <small>{endpointMetric(line.startMetric)} → {endpointMetric(line.endMetric)} {unit}</small>
                  </button>
                </span>
              );
            })}
            {payload?.breakpoints.length ? <span className="affinity-crossover-key"><i /> Best-affinity crossover</span> : null}
          </div>
          <div className="affinity-plot" data-chart-reveal="true" aria-hidden="true">
            <div className="affinity-y-axis">
              {axisMetrics.map((metric) => <span key={metric} style={{ top: `${chartY(metric, domain) / 2.2}%` }}>{metric}</span>)}
            </div>
            <svg viewBox="0 0 1000 220" preserveAspectRatio="none" onPointerMove={(event) => {
              const bounds = event.currentTarget.getBoundingClientRect();
              const level = plotFirstLevel + ((event.clientX - bounds.left) / bounds.width * 1000 - 12) / 976 * (plotLastLevel - plotFirstLevel);
              setPointIndex(uniqueLevels.reduce((nearest, candidate, index) =>
                Math.abs(candidate - level) < Math.abs(uniqueLevels[nearest] - level) ? index : nearest, 0));
            }}>
              {axisMetrics.map((metric) => {
                const y = chartY(metric, domain);
                return <line className="affinity-grid-line" x1="0" x2="1000" y1={y} y2={y} key={metric} />;
              })}
              <line className="affinity-cursor affinity-playhead" x1={activeX} x2={activeX} y1={14} y2={206} aria-hidden="true" />
              {payload?.breakpoints.map((point) => {
                const x = chartX(point.level, plotFirstLevel, plotLastLevel);
                return (
                  <g className="affinity-crossover-marker" key={`${point.level}-${point.incomingAffinity}`}>
                    <line x1={x} x2={x} y1="14" y2="206" />
                    <rect x={x - 4} y="16" width="8" height="8" transform={`rotate(45 ${x} 20)`} />
                  </g>
                );
              })}
              {payload?.lines.map((line, index) => {
                const style = affinityLineStyle(index);
                const seriesState = getSeriesState(line.affinity);
                let lastValidPoint: (typeof line.points)[number] | null = null;
                for (let i = line.points.length - 1; i >= 0; i -= 1) {
                  if (line.points[i].metric !== null) {
                    lastValidPoint = line.points[i];
                    break;
                  }
                }
                return (
                  <g className={`affinity-series-group series-${index}`} data-series-state={seriesState} key={line.affinity}>
                    {contiguousMetricSegments(line.points).map((segment, segmentIndex) => (
                      <polyline
                        className="affinity-series"
                        data-series-state={seriesState}
                        points={linePoints(segment, plotFirstLevel, plotLastLevel, domain)}
                        stroke={style.color}
                        strokeDasharray={style.dash}
                        key={`${line.affinity}-segment-${segmentIndex}`}
                      />
                    ))}
                    {/* Hover markers are sampled to about 50 per line; the data table keeps every value. */}
                    {line.points.filter((point, pointIndex) => point.metric !== null
                      && (pointIndex % Math.ceil(line.points.length / 50) === 0 || pointIndex === line.points.length - 1)).map((point) => (
                      <circle
                        className="affinity-series-point"
                        cx={chartX(point.level, plotFirstLevel, plotLastLevel)}
                        cy={chartY(point.metric, domain)}
                        fill={style.color}
                        key={`${line.affinity}-${point.level}`}
                        r="3.5"
                      >
                        <title>{line.affinity} level {point.level}: {fixed1(point.metric)}</title>
                      </circle>
                    ))}
                    {lastValidPoint && lastValidPoint.metric !== null ? (
                      <AffinitySeriesMarker
                        className="affinity-endpoint-marker"
                        index={index}
                        x={chartX(lastValidPoint.level, plotFirstLevel, plotLastLevel)}
                        y={chartY(lastValidPoint.metric, domain)}
                        color={style.color}
                        state={seriesState}
                        scale={1}
                      />
                    ) : null}
                    {inspected[index]?.metric != null ? (
                      <AffinitySeriesMarker
                        className="affinity-selected-point"
                        index={index}
                        x={activeX}
                        y={chartY(inspected[index].metric, domain)}
                        color={style.color}
                        state={seriesState}
                        scale={1.25}
                      />
                    ) : null}
                  </g>
                );
              })}
            </svg>
            <div className="affinity-x-axis">
              <div className="affinity-x-ticks">
                {xTicks.map((level) => (
                  <span key={level} style={xTicks.length > 1 ? { left: `${chartX(level, plotFirstLevel, plotLastLevel) / 10}%` } : undefined}>
                    Lv {level}
                  </span>
                ))}
              </div>
              <span className="affinity-x-label">Character level</span>
            </div>
          </div>
          <label className="path-inspect-control affinity-inspect-control">
            Character level
            <input type="range" aria-label="Inspect affinity level" aria-valuetext={valueText} min={0} max={uniqueLevels.length - 1}
              value={selectedIndex} onChange={(event) => setPointIndex(Number(event.target.value))} />
          </label>
          <div className="path-point-summary affinity-point-summary affinity-point-summary--grid">
            <strong>Level {selectedLevel}</strong>
            {inspectedSorted.map(({ seriesIndex, affinity, style, metric }) => {
              const seriesState = getSeriesState(affinity);
              const isFocused = activeFocusedAffinity === affinity;
              return (
                <span key={affinity} className="affinity-point-item" data-series-state={seriesState} style={{ color: style.color }}>
                  <button
                    type="button"
                    className="affinity-point-toggle"
                    aria-pressed={isFocused}
                    style={{ color: style.color }}
                    onClick={() => setFocusedAffinity(isFocused ? null : affinity)}
                  >
                    <svg
                      className="affinity-point-swatch"
                      width="32"
                      height="12"
                      style={{ width: 32, height: 12 }}
                      viewBox="0 0 32 12"
                      aria-hidden="true"
                    >
                      <line
                        x1={AFFINITY_STROKE_WIDTH / 2}
                        x2={32 - AFFINITY_STROKE_WIDTH / 2}
                        y1="6"
                        y2="6"
                        stroke={style.color}
                        strokeWidth={AFFINITY_STROKE_WIDTH}
                        strokeLinecap="round"
                        strokeDasharray={style.dash}
                      />
                      <AffinitySeriesMarker
                        className="affinity-swatch-marker"
                        index={seriesIndex}
                        x={16}
                        y={6}
                        color={style.color}
                        scale={0.82}
                      />
                    </svg>
                    {affinity} <b>{metric === null ? "Unavailable" : `${fixed1(metric)} ${unit}`}</b>
                    {metric !== null && metric === best ? <small>Best at this level</small> : null}
                  </button>
                </span>
              );
            })}
          </div>
        </>
      ) : (
        <div className="affinity-chart-empty">
          <strong>Compare every legal affinity over future levels</strong>
          <span>{emptyMessage}</span>
        </div>
      )}
      <ChartDataTable caption={`${objective} (${unit}) affinity values by character level`} headers={["Affinity", "Level", `${objective} (${unit})`]}
        rows={payload?.lines.flatMap((line) => line.points.map((point) => [line.affinity, String(point.level), `${fixed1(point.metric)} ${unit}`])) ?? []} />
    </figure>
  );
});

function AffinitySeriesMarker({
  index,
  x,
  y,
  color,
  state,
  className,
  scale = 1,
}: {
  index: number;
  x: number;
  y: number;
  color: string;
  state?: "focused" | "dimmed";
  className: string;
  scale?: number;
}) {
  const common = {
    className,
    "data-series-state": state,
    fill: color,
    stroke: "#121519",
    strokeWidth: 1.5,
  };
  switch (index % 6) {
    case 0:
      return <circle {...common} cx={x} cy={y} r={3.6 * scale} />;
    case 1:
      return (
        <rect
          {...common}
          x={x - 3.2 * scale}
          y={y - 3.2 * scale}
          width={6.4 * scale}
          height={6.4 * scale}
        />
      );
    case 2:
      return (
        <polygon
          {...common}
          points={`${x},${y - 4.5 * scale} ${x + 4.5 * scale},${y} ${x},${y + 4.5 * scale} ${x - 4.5 * scale},${y}`}
        />
      );
    case 3:
      return (
        <polygon
          {...common}
          points={`${x},${y - 4.4 * scale} ${x + 4.2 * scale},${y + 3.4 * scale} ${x - 4.2 * scale},${y + 3.4 * scale}`}
        />
      );
    case 4:
      return (
        <circle
          className={`${className} is-hollow`}
          data-series-state={state}
          cx={x}
          cy={y}
          r={3.6 * scale}
          fill="#121519"
          stroke={color}
          strokeWidth={2}
        />
      );
    default:
      return (
        <polygon
          {...common}
          points={`${x - 4.2 * scale},${y - 3.4 * scale} ${x + 4.2 * scale},${y - 3.4 * scale} ${x},${y + 4.4 * scale}`}
        />
      );
  }
}

function linePoints(
  points: AffinityWatchPayloadDto["lines"][number]["points"],
  firstLevel: number,
  lastLevel: number,
  domain: ReturnType<typeof paddedMetricDomain>,
): string {
  return points
    .filter((point) => point.metric !== null)
    .map((point) => `${chartX(point.level, firstLevel, lastLevel)},${chartY(point.metric, domain)}`)
    .join(" ");
}
