import { useEffect, useEffectEvent, useLayoutEffect, useMemo, useRef, useState } from "react";
import { api } from "../../lib/api";
import { allCombatStatsLocked, EIGHT_STATS, isCombatStat, sameCombatStats, statLine } from "../../lib/combat-stats";
import { errorMessage, fixed1 } from "../../lib/format";
import { reducedMotion } from "../../lib/motion";
import { buildOptimizeRequest, stableSignature } from "../../lib/session";
import { useDesktopStore } from "../../lib/state";
import { ArBleedFrontierPointDto, OptimizeRequestDto, SolvedBuildDto } from "../../lib/types";
import { applyExactBuildAndSearch } from "../../lib/workflows";
import { WorkspaceHeading } from "../shared/WorkspaceHeading";

type LoadoutTradeoffsProps = {
  base: OptimizeRequestDto;
  current: OptimizeRequestDto;
  selected: SolvedBuildDto;
};

type TradeoffChoice = {
  index: number;
  point: ArBleedFrontierPointDto;
  labels: string[];
};

// Which frontier point each shortlist entry names. Points run from the most AR to the most bleed.
type Criterion =
  | { label: string; pick: "most_ar" | "most_bleed" }
  | { label: string; pick: "within"; maxLossBps: number };

const CRITERIA: readonly Criterion[] = [
  { label: "Most AR", pick: "most_ar" },
  { label: "Within 1%", pick: "within", maxLossBps: 100 },
  { label: "Within 3%", pick: "within", maxLossBps: 300 },
  { label: "Within 5%", pick: "within", maxLossBps: 500 },
  { label: "Most bleed", pick: "most_bleed" },
];

// Build Detail's "Explore AR and bleed trade-offs" opens Compare at this section and starts the
// calculation. The request waits here until the section is mounted and shown, since Compare may
// be hidden (Activity) or not yet rendered when it is made.
let exploreRequested = false;
const exploreListeners = new Set<() => void>();

export function exploreTradeoffs() {
  exploreRequested = true;
  useDesktopStore.getState().setWorkspace("compare");
  exploreListeners.forEach((listener) => listener());
}

export function LoadoutTradeoffs({ base, current, selected }: LoadoutTradeoffsProps) {
  const allCombatLocksActive = allCombatStatsLocked(base);
  const contextSignature = useMemo(() => stableSignature({ base, selected }), [base, selected]);
  const contextRef = useRef(contextSignature);
  useLayoutEffect(() => { contextRef.current = contextSignature; });
  const runGeneration = useRef(0);
  const controllerRef = useRef<AbortController | null>(null);
  const [points, setPoints] = useState<ArBleedFrontierPointDto[] | null>(null);
  const [status, setStatus] = useState<"idle" | "loading" | "ready" | "error">("idle");
  const [error, setError] = useState<string | null>(null);
  // A small default loss shows a real trade as soon as the points arrive; 0 would only repeat Most AR.
  const [maxArSacrifice, setMaxArSacrifice] = useState("5");
  const [selectedIndex, setSelectedIndex] = useState<number | null>(null);
  const sectionRef = useRef<HTMLElement>(null);
  const [exploreSignal, setExploreSignal] = useState(0);
  useEffect(() => {
    const listener = () => setExploreSignal((signal) => signal + 1);
    exploreListeners.add(listener);
    return () => { exploreListeners.delete(listener); };
  }, []);

  // Hiding Compare re-runs this effect on return with the same context; only a real context
  // change resets the frontier. A running frontier is cancelled by compute()'s subscription.
  const resetFor = useRef(contextSignature);
  useEffect(() => {
    if (resetFor.current === contextSignature) return;
    resetFor.current = contextSignature;
    controllerRef.current?.abort();
    controllerRef.current = null;
    runGeneration.current += 1;
    setPoints(null);
    setStatus("idle");
    setError(null);
    setSelectedIndex(null);
  }, [contextSignature]);

  const choices = points ? buildChoices(points) : [];
  const labelsByIndex = new Map(choices.map((choice) => [choice.index, choice.labels]));
  const allChoices = points?.map((point, index) => ({
    index,
    point,
    labels: labelsByIndex.get(index) ?? [],
  })) ?? [];
  const selectedPoint = points && selectedIndex !== null ? points[selectedIndex] ?? null : null;
  const selectedChoice = selectedIndex === null ? undefined : allChoices[selectedIndex];
  const sacrifice = parseSacrifice(maxArSacrifice);
  const sacrificeBps = sacrifice === null ? null : Math.round(sacrifice * 100);
  const thresholdIndex = points && sacrificeBps !== null
    ? largestBleedIndex(points, sacrificeBps)
    : null;

  async function compute() {
    controllerRef.current?.abort();
    const controller = new AbortController();
    controllerRef.current = controller;
    const generation = ++runGeneration.current;
    // The frontier keeps running while Compare is hidden; only a new context cancels it.
    const catalog = useDesktopStore.getState().catalog;
    // Most store changes (progress, notices, hover) leave the frontier's inputs untouched.
    const unsubscribe = useDesktopStore.subscribe((state, previous) => {
      if (state.request === previous.request && state.lockedStatMode === previous.lockedStatMode
        && state.selected === previous.selected && state.catalog === previous.catalog) return;
      if (state.catalog !== catalog || stableSignature({
        base: buildOptimizeRequest(state.catalog, state.request, state.lockedStatMode), selected: state.selected,
      }) !== contextSignature) controller.abort();
    });
    setStatus("loading");
    setPoints(null);
    setError(null);
    setSelectedIndex(null);
    try {
      const nextPoints = await api.arBleedFrontier(base, selected, controller.signal);
      if (
        controller.signal.aborted
        || generation !== runGeneration.current
        || contextRef.current !== contextSignature
      ) return;
      setPoints(nextPoints);
      setStatus("ready");
    } catch (nextError) {
      if (
        controller.signal.aborted
        || generation !== runGeneration.current
        || contextRef.current !== contextSignature
      ) return;
      setError(errorMessage(nextError));
      setStatus("error");
    } finally {
      unsubscribe();
      if (controllerRef.current === controller) controllerRef.current = null;
      // A context change while Compare is hidden aborts the run without the reset above; the
      // original context may be back by the time Compare is shown.
      if (controller.signal.aborted && generation === runGeneration.current) setStatus("idle");
    }
  }

  function stop() {
    controllerRef.current?.abort();
    controllerRef.current = null;
    runGeneration.current += 1;
    setStatus("idle");
    setError(null);
  }

  // Runs on a new request and whenever Compare is shown again, so a request made while the
  // section was hidden is taken up once it can be seen.
  const startExplored = useEffectEvent(() => {
    if (status === "idle") void compute();
  });
  useEffect(() => {
    const section = sectionRef.current;
    if (!exploreRequested || !section?.checkVisibility()) return;
    section.scrollIntoView({ block: "start", behavior: reducedMotion() ? "auto" : "smooth" });
    section.focus({ preventScroll: true });
    // The calculation starts on the next frame, once the section is in place. The request is
    // taken only then, so an effect cleaned up before it (Strict Mode, a quick tab switch)
    // leaves it for the next run.
    const frame = requestAnimationFrame(() => {
      exploreRequested = false;
      startExplored();
    });
    return () => cancelAnimationFrame(frame);
  }, [exploreSignal]);

  // The threshold picks a point when the frontier or the sacrifice changes, not when Compare is
  // shown again, so a point the player chose stays chosen.
  const thresholdFor = useRef<[typeof points, typeof sacrificeBps] | null>(null);
  useEffect(() => {
    if (thresholdFor.current?.[0] === points && thresholdFor.current[1] === sacrificeBps) return;
    thresholdFor.current = [points, sacrificeBps];
    setSelectedIndex(thresholdIndex);
  }, [points, sacrificeBps, thresholdIndex]);

  return (
    <section className="loadout-tradeoffs" aria-labelledby="loadout-tradeoffs-heading" ref={sectionRef} tabIndex={-1}>
      <div className="tradeoff-header">
        <WorkspaceHeading title="AR and bleed trade-offs" level={2} id="loadout-tradeoffs-heading" aboutLabel="About AR and bleed trade-offs"
          about="The frontier keeps this query's class budget, floors, locks, handling, and world settings.">
          <small className="selected-summary">
            Fixed loadout: {selected.weaponName} / {selected.affinity} / {selected.aowName ?? "No skill"} / +{selected.upgrade}
          </small>
          {allCombatLocksActive || (status === "ready" && points?.length === 1) ? (
            <small>
              {allCombatLocksActive
                ? "All five combat locks are active, so there is no stat allocation left to vary."
                : "Only one non-dominated AR / bleed outcome exists under these constraints; other allocations may tie."}
            </small>
          ) : null}
        </WorkspaceHeading>
        <button type="button" onClick={status === "loading" ? stop : compute} disabled={status === "ready"}>
          {status === "loading" ? "Stop" : points ? "Trade-offs calculated" : "Compute trade-offs"}
        </button>
      </div>

      <div className="analysis-state" role="status" aria-live="polite">
        {status === "loading" ? "Calculating AR and bleed trade-offs…" : null}
        {status === "error" ? `Trade-off calculation failed: ${error}` : null}
        {status === "ready" && !points?.length ? "No AR / bleed trade-off points were returned." : null}
        {status === "ready" && points?.length ? `${points.length} exact trade-off point${points.length === 1 ? "" : "s"} ready.` : null}
      </div>

      {points?.length ? (
        <>
          <div className="tradeoff-controls">
            <label htmlFor="tradeoff-sacrifice">AR you&apos;re willing to lose</label>
            <span className="tradeoff-sacrifice">
              <input
                id="tradeoff-sacrifice"
                type="number"
                min={0}
                max={100}
                step={0.01}
                value={maxArSacrifice}
                onChange={(event) => setMaxArSacrifice(event.target.value)}
                aria-invalid={sacrifice === null || undefined}
                aria-describedby={sacrifice === null ? "tradeoff-sacrifice-points tradeoff-sacrifice-help tradeoff-sacrifice-error" : "tradeoff-sacrifice-points tradeoff-sacrifice-help"}
              />
              <span aria-hidden="true">%</span>
              {/* The same allowance in AR points, from this loadout's highest AR. */}
              <span id="tradeoff-sacrifice-points" className="tradeoff-sacrifice-points">
                {sacrifice === null ? "" : `up to ${fixed1(points[0].result.ar.total * sacrifice / 100)} AR`}
              </span>
            </span>
            <small id="tradeoff-sacrifice-help">
              Picks the most bleed you can get while losing no more than this share of this fixed loadout&apos;s maximum AR.
            </small>
            {sacrifice === null ? <span id="tradeoff-sacrifice-error" role="alert">Enter 0 to 100 in steps of 0.01%.</span> : null}
          </div>

          <TradeoffTable caption="Trade-off options" choices={choices} selectedIndex={selectedIndex} onSelect={setSelectedIndex} shortlist />

          <details className="tradeoff-all disclosure">
            <summary>Explore all trade-offs ({points.length})</summary>
            <TradeoffPlot points={points} selectedIndex={selectedIndex} onSelect={setSelectedIndex}
              current={sameCombatStats(current, selected.stats) ? selected : null} />
            <TradeoffTable caption="All exact AR / bleed trade-off points" choices={allChoices} selectedIndex={selectedIndex} onSelect={setSelectedIndex} />
          </details>

          <TradeoffInspection point={selectedPoint} labels={selectedChoice?.labels ?? []} current={current} />
        </>
      ) : null}
    </section>
  );
}

function buildChoices(points: ArBleedFrontierPointDto[]): TradeoffChoice[] {
  const byIndex = new Map<number, TradeoffChoice>();
  for (const { label, ...criterion } of CRITERIA) {
    const index = criterion.pick === "within" ? largestBleedIndex(points, criterion.maxLossBps)
      : !points.length ? null
        : criterion.pick === "most_ar" ? 0 : points.length - 1;
    if (index === null) continue;
    const existing = byIndex.get(index);
    if (existing) {
      existing.labels.push(label);
    } else {
      byIndex.set(index, { index, point: points[index], labels: [label] });
    }
  }
  return Array.from(byIndex.values());
}

function largestBleedIndex(points: ArBleedFrontierPointDto[], maxLossBps: number): number | null {
  let index: number | null = null;
  for (let pointIndex = 0; pointIndex < points.length; pointIndex += 1) {
    const point = points[pointIndex];
    if (point.minimumArLossBps <= maxLossBps) index = pointIndex;
  }
  return index;
}

function parseSacrifice(value: string): number | null {
  if (!/^\d+(?:\.\d{1,2})?$/.test(value.trim())) return null;
  const parsed = Number(value);
  return Number.isFinite(parsed) && parsed >= 0 && parsed <= 100 ? parsed : null;
}

function TradeoffTable({
  caption,
  choices,
  selectedIndex,
  onSelect,
  shortlist = false,
}: {
  caption: string;
  choices: TradeoffChoice[];
  selectedIndex: number | null;
  onSelect: (index: number) => void;
  shortlist?: boolean;
}) {
  return (
    <table className={shortlist ? "tradeoff-table tradeoff-shortlist" : "tradeoff-table"}>
      <caption>{caption}</caption>
      <thead><tr><th scope="col">Select an option</th><th scope="col">AR</th><th scope="col">Bleed buildup</th><th scope="col">AR lost</th></tr></thead>
      <tbody>{choices.map((choice) => <TradeoffRow key={choice.index} choice={choice} selected={choice.index === selectedIndex} onSelect={onSelect} />)}</tbody>
    </table>
  );
}

function TradeoffRow({
  choice,
  selected,
  onSelect,
}: {
  choice: TradeoffChoice;
  selected: boolean;
  onSelect: (index: number) => void;
}) {
  const { point } = choice;
  const label = choice.labels.join(" · ") || `Point ${choice.index + 1}`;
  return (
    <tr className={selected ? "selected" : undefined}>
      <th scope="row">
        <button
          type="button"
          aria-pressed={selected}
          aria-label={`${label}: ${fixed1(point.bleedGain)} bleed gain, ${fixed1(point.arLossPercent)}% AR loss`}
          onClick={() => onSelect(choice.index)}
        >
          {label}
        </button>
      </th>
      <td>{fixed1(point.result.ar.total)}</td>
      <td>{fixed1(point.result.bleedBuildup)}</td>
      <td>{formatSacrifice(point)}</td>
    </tr>
  );
}

function TradeoffPlot({
  current,
  points,
  selectedIndex,
  onSelect,
}: {
  current: SolvedBuildDto | null;
  points: ArBleedFrontierPointDto[];
  selectedIndex: number | null;
  onSelect: (index: number) => void;
}) {
  const arValues = points.map((point) => point.result.ar.total);
  const bleedValues = points.map((point) => point.result.bleedBuildup);
  if (current) { arValues.push(current.ar.total); bleedValues.push(current.bleedBuildup); }
  const minAr = Math.min(...arValues);
  const maxAr = Math.max(...arValues);
  const minBleed = Math.min(...bleedValues);
  const maxBleed = Math.max(...bleedValues);
  // Points sit inside the axes with a margin, and the value labels sit outside them, so neither a
  // point nor its focus ring ever lands on an axis line or a label.
  const x = (ar: number) => PLOT.left + ratio(ar, minAr, maxAr) * (PLOT.right - PLOT.left);
  const y = (bleed: number) => PLOT.bottom - ratio(bleed, minBleed, maxBleed) * (PLOT.bottom - PLOT.top);
  return (
    <figure className="tradeoff-plot">
      <figcaption>
        <strong>Exact points</strong>
        <small>AR horizontal / bleed vertical. {current ? "Outlined square: current allocation." : "Current allocation is not shown without a matching evaluated result."}</small>
      </figcaption>
      <svg viewBox={`0 0 1000 ${PLOT.height}`} role="group" aria-label="Bleed buildup against AR; selectable trade-off points">
        <line x1={PLOT.axisX} x2={PLOT.axisX} y1={PLOT.top - PLOT.inset} y2={PLOT.axisY} className="tradeoff-axis" />
        <line x1={PLOT.axisX} x2={PLOT.right + PLOT.inset} y1={PLOT.axisY} y2={PLOT.axisY} className="tradeoff-axis" />
        <text x={PLOT.left} y={PLOT.axisY + 26} textAnchor="middle" className="tradeoff-axis-label">{fixed1(minAr)} AR</text>
        <text x={PLOT.right} y={PLOT.axisY + 26} textAnchor="middle" className="tradeoff-axis-label">{fixed1(maxAr)} AR</text>
        <text x={PLOT.axisX - 10} y={PLOT.top + 5} textAnchor="end" className="tradeoff-axis-label">{fixed1(maxBleed)} bleed</text>
        <text x={PLOT.axisX - 10} y={PLOT.bottom + 5} textAnchor="end" className="tradeoff-axis-label">{fixed1(minBleed)} bleed</text>
        {current ? <g aria-label="Current allocation">
          <rect x={x(current.ar.total) - 6} y={y(current.bleedBuildup) - 6}
            width="12" height="12" fill="none" stroke="var(--text-strong)" strokeWidth="2" />
          <title>Current allocation: {fixed1(current.ar.total)} AR / {fixed1(current.bleedBuildup)} bleed</title>
        </g> : null}
        {points.map((point, index) => {
          const isSelected = index === selectedIndex;
          return (
            <circle
              key={index}
              cx={x(point.result.ar.total)}
              cy={y(point.result.bleedBuildup)}
              r={isSelected ? 9 : 7}
              className={isSelected ? "tradeoff-point selected" : "tradeoff-point"}
              role="button"
              tabIndex={0}
              aria-label={`Point ${index + 1}: ${fixed1(point.result.ar.total)} AR, ${fixed1(point.result.bleedBuildup)} bleed`}
              aria-pressed={isSelected}
              onClick={() => onSelect(index)}
              onKeyDown={(event) => {
                if (event.key === "Enter" || event.key === " ") {
                  event.preventDefault();
                  onSelect(index);
                }
              }}
            >
              <title>Point {index + 1}: {fixed1(point.result.ar.total)} AR / {fixed1(point.result.bleedBuildup)} bleed</title>
            </circle>
          );
        })}
      </svg>
    </figure>
  );
}

// Plot geometry in viewBox units: axes at axisX / axisY, points within left..right and top..bottom.
const PLOT = { height: 250, axisX: 120, axisY: 200, inset: 24, left: 144, right: 956, top: 30, bottom: 176 } as const;

function ratio(value: number, min: number, max: number): number {
  return max === min ? 0.5 : (value - min) / (max - min);
}

function TradeoffInspection({
  point,
  labels,
  current,
}: {
  point: ArBleedFrontierPointDto | null;
  labels: string[];
  current: OptimizeRequestDto;
}) {
  const isExporting = useDesktopStore((state) => state.isExporting);
  if (!point) return <div className="empty-state compact">Select an exact trade-off point to inspect it.</div>;
  return (
    <div className="tradeoff-inspection" aria-live="polite">
      <h3>{labels.length ? labels.join(" · ") : "Selected exact point"}</h3>
      <p>Gain <strong>{fixed1(point.bleedGain)} bleed buildup</strong> for <strong>{fixed1(point.arLoss)} AR ({point.arLossPercent.toFixed(2)}%)</strong> compared with this fixed loadout&apos;s maximum AR allocation.</p>
      <p><strong>Loadout</strong> {point.result.weaponName} / {point.result.affinity} / {point.result.aowName ?? "No skill"} / +{point.result.upgrade}</p>
      <p><strong>Full stat spread</strong> {fullStatLine(current, point.result)}</p>
      <p><strong>Changes from your current stats</strong> {formatStatDelta(current, point.result)}</p>
      <button type="button" disabled={isExporting} aria-describedby={isExporting ? "tradeoff-export-hint" : undefined} onClick={() => {
        useDesktopStore.getState().setWorkspace("rankings");
        void applyExactBuildAndSearch(point.result);
      }}>Use exact allocation</button>
      {isExporting ? <small id="tradeoff-export-hint">Available when the CSV export finishes.</small> : null}
      <small>Modeled AR and buildup; this does not predict bleed procs or damage after enemy defenses.</small>
    </div>
  );
}

function fullStatLine(current: OptimizeRequestDto, result: SolvedBuildDto): string {
  return `VIG ${current.vig} / MND ${current.mnd} / END ${current.end} / ${statLine(result.stats)}`;
}

// The frontier varies only the combat stats; the fixed three always show no change.
function formatStatDelta(current: OptimizeRequestDto, result: SolvedBuildDto): string {
  return EIGHT_STATS
    .map((stat) => {
      const delta = isCombatStat(stat.key) ? result.stats[stat.key] - current[stat.key] : 0;
      return `${stat.label} ${delta >= 0 ? "+" : ""}${delta}`;
    })
    .join(" / ");
}

function formatSacrifice(point: ArBleedFrontierPointDto): string {
  return point.arLoss === 0 ? "None" : `${fixed1(point.arLoss)} (${point.arLossPercent.toFixed(2)}%)`;
}
