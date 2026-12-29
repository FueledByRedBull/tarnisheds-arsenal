import { ArrowLeft, ChartScatter, Flame, LockKeyhole, Pin, Save, SlidersHorizontal, Swords, Target, TriangleAlert } from "lucide-react";
import { memo, type PointerEvent as ReactPointerEvent, type RefObject, useDeferredValue, useEffect, useMemo, useRef } from "react";
import { bleedTradeoffUnavailableReason } from "../../lib/bleed-tradeoffs";
import { useWeaponProfileResource } from "../../lib/hooks";
import { COMBAT_STATS, hasCombatStatLocks, statLockLine } from "../../lib/combat-stats";
import { fixed1, metricNumber } from "../../lib/format";
import { aowModelSupported, hasAowDamage, metricForObjective, objectiveLabel } from "../../lib/objectives";
import { DEFAULT_STANCE_MOVE, formatStance, stanceMoveLabel, stanceValue } from "../../lib/requirements";
import { budgetSnapshot, buildOptimizeRequest, rowFingerprint, usesFixedStats } from "../../lib/session";
import { EASE_DRAWER, EASE_OUT, projectMomentum, reducedMotion, rubberband, SPRING_CRISP, SPRING_PILL } from "../../lib/motion";
import { activeProfileRules, useDesktopStore } from "../../lib/state";
import { AowEffectDto, AowHitDto, AowRouteDto, CatalogDto, DamageBreakdownDto, OptimizeRequestDto, SolvedBuildDto, StatusBuildupDto, WeaponProfileDto } from "../../lib/types";
import { lockRowAndSearch } from "../../lib/workflows";
import { ScalingTokens, StatusTokens } from "../shared/BuildMetricTokens";
import { exploreTradeoffs } from "../compare/LoadoutTradeoffs";
import packageInfo from "../../../package.json";
import { explainBuild, leadOver } from "../../lib/build-explanation";
import { ReproductionReport } from "../shared/ReproductionReport";
import { SavedBuildPanel } from "../saved-builds/SavedBuildPanel";

export function Inspector() {
  const catalog = useDesktopStore((state) => state.catalog);
  const selected = useDesktopStore((state) => state.selected);
  const rows = useDesktopStore((state) => state.rows);
  const rowsSetups = useDesktopStore((state) => state.rowsSetups);
  const request = useDesktopStore((state) => state.request);
  const resultsStale = useDesktopStore((state) => state.resultsStale);
  const lockedStatMode = useDesktopStore((state) => state.lockedStatMode);
  const compareBench = useDesktopStore((state) => state.compareBench);
  const toggleCompareBench = useDesktopStore((state) => state.toggleCompareBench);
  const isExporting = useDesktopStore((state) => state.isExporting);
  const mobileInspectorOpen = useDesktopStore((state) => state.mobileInspectorOpen);
  const setMobileInspectorOpen = useDesktopStore((state) => state.setMobileInspectorOpen);
  const asideRef = useRef<HTMLElement>(null);
  useEffect(() => {
    if (!mobileInspectorOpen) {
      const sheet = asideRef.current;
      if (sheet) {
        sheet.style.transform = "";
        sheet.style.transition = "";
      }
      return;
    }
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") setMobileInspectorOpen(false);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [mobileInspectorOpen, setMobileInspectorOpen]);
  const fixedStats = usesFixedStats(catalog, request.className);
  const aowSupported = aowModelSupported(catalog?.dataManifest);
  const aowAvailable = selected && hasAowDamage(selected, aowSupported);
  // Skill damage shows only when these results model it; Rankings says once when they don't.
  const aowTile = aowAvailable || rows.some((row) => hasAowDamage(row, aowSupported));
  const selectedMetric = selected ? metricForObjective(selected, request.objective, aowSupported) : null;
  const pinned = Boolean(selected && compareBench.some((entry) => rowFingerprint(entry) === rowFingerprint(selected)));
  const rank = selected ? rows.findIndex((row) => rowFingerprint(row) === rowFingerprint(selected)) : -1;
  const leaderMetric = rows[0] ? metricForObjective(rows[0], request.objective, aowSupported) : null;
  const behindLeader = rank > 0 && leaderMetric !== null && selectedMetric !== null ? leaderMetric - selectedMetric : null;
  // The trust line: how far #1 leads #2, and the stat changes it asks of the entered build.
  const runnerUp = rank === 0 ? rows[1] ?? null : null;
  const lead = selected && runnerUp ? leadOver(selected, runnerUp, request.objective, aowSupported) : null;
  const showStatChanges = Boolean(selected && !fixedStats && !resultsStale);
  // The same rule as Compare: only bleed that can grow with Arcane has a trade-off to explore.
  const canExploreTradeoffs = Boolean(selected && catalog && !resultsStale && bleedTradeoffUnavailableReason({
    selected, fixedStats, statusBuildup: catalog.dataManifest.capabilities.statusBuildup,
    statusBuildupScales: catalog.dataManifest.rules.statusBuildupScales,
  }) === null);
  const modelWarnings = [...new Set(selected?.aowRoute?.actions.flatMap(
    (action) => action.hits.flatMap((hit) => hit.warnings),
  ) ?? [])];
  // A new selection updates the panel in place and materializes it with crisp spring physics.
  const fade = useRef<HTMLDivElement>(null);
  const selectedKey = rowFingerprint(selected);
  useEffect(() => {
    if (!selectedKey) return;
    // Reduced motion keeps a quick fade and drops travel, scale and blur.
    const still = reducedMotion();
    fade.current?.animate(
      still
        ? [{ opacity: 0.45 }, { opacity: 1 }]
        : [
          { opacity: 0.42, transform: "translate3d(0, 6px, 0) scale(0.994)", filter: "blur(1.5px)" },
          { opacity: 1, transform: "none", filter: "blur(0px)" },
        ],
      still ? { duration: 150, easing: EASE_OUT } : { duration: 240, easing: SPRING_CRISP },
    );
  }, [selectedKey]);
  const weaponResource = useWeaponProfileResource(request.profileId, selected?.weaponName ?? null, selected?.affinity ?? null);
  const weaponProfile = weaponResource.profile;
  // The sections below the answer render from this snapshot in a deferred pass, so a landing or a
  // new selection paints the header, metrics and rank lines first (the rest cost ~3 ms more).
  const detail = useDeferredValue(useMemo((): DetailSnapshot => (
    { catalog, selected, rows, request, resultsStale, lockedStatMode, weaponProfile }
  ), [catalog, selected, rows, request, resultsStale, lockedStatMode, weaponProfile]));

  async function lockSelected() {
    if (!selected) return;
    await lockRowAndSearch(selected);
  }

  return (
    <aside
      ref={asideRef}
      className={`inspector${!selected ? " is-empty-inspector" : ""}`}
      data-mobile-sheet={mobileInspectorOpen ? "open" : "closed"}
      aria-labelledby="build-detail-title"
    >
      <MobileSheetBar onClose={() => setMobileInspectorOpen(false)} sheetRef={asideRef} />
      <h2 className="inspector-title" id="build-detail-title">
        <Target size={17} />
        <span>Build detail</span>
      </h2>
      {selected ? (
        <div className="selection-detail" ref={fade}>
          <div className="selected-build" data-rank={rank >= 0 ? rank + 1 : undefined}>
            <div className="selected-build-head">
              <div className="selected-build-title">
                <strong>{selected.weaponName}</strong>
                {/* Shown only while the header is stuck (styles.css), so the answer stays in view. */}
                <span className="selected-build-metric" aria-hidden="true">{selectedMetric === null ? "" : metricNumber(selectedMetric)}</span>
              </div>
              <span>{selected.affinity} / {selected.aowName ?? "No skill"} / +{selected.upgrade}</span>
              {resultsStale ? <small className="stale-label">Previous query build</small> : null}
            </div>
          </div>
          {modelWarnings.length ? (
            <div className="selection-notes" role="note" aria-label={modelWarnings.length === 1 ? "Model note" : "Model notes"}>
              <div className="selection-notes-head">
                <TriangleAlert size={13} aria-hidden="true" />
                <span>{modelWarnings.length === 1 ? "Model note" : `Model notes (${modelWarnings.length})`}</span>
              </div>
              {modelWarnings.length === 1 ? (
                <p>{modelWarnings[0]}</p>
              ) : (
                <ul>
                  {modelWarnings.map((warning) => <li key={warning}>{warning}</li>)}
                </ul>
              )}
            </div>
          ) : null}
          {weaponResource.status === "loading" ? <WeaponPoiseSkeleton /> : null}
          {weaponResource.status === "error" ? <div role="alert">
            <small>{weaponResource.error}</small>
            <button type="button" onClick={weaponResource.retry}>Retry weapon profile</button>
          </div> : null}
          <MetricGrid
            objective={request.objective}
            selectedMetric={selectedMetric}
            arTotal={selected.ar.total}
            aowTile={aowTile}
            aowAvailable={Boolean(aowAvailable)}
            aowFirstHitDamage={selected.aowFirstHitDamage}
            aowFullSequenceDamage={selected.aowFullSequenceDamage}
          />
          {/* A loaded saved build is alone in the list without having been ranked against anything. */}
          {rank >= 0 && !resultsStale && rowsSetups !== null ? (
            <p
              className="rank-context"
              title={rank === 0 && lead !== null ? "Lead calculated from exact values before 1-decimal display rounding" : behindLeader !== null ? "Gap calculated from exact values before 1-decimal display rounding" : undefined}
            >
              Rank <strong>{rank + 1}</strong> of {rows.length}
              {rank === 0
                ? lead === null ? " · best for this query"
                  : lead < 0.05 ? " · less than 0.05 ahead of #2" : ` · ${fixed1(lead)} ahead of #2`
                : behindLeader === null ? ""
                  : behindLeader < 0.05 ? " · less than 0.05 behind #1" : ` · ${fixed1(behindLeader)} behind #1`}
            </p>
          ) : null}
          {rank >= 0 && !resultsStale && rowsSetups !== null ? (
            <p className="rank-proof">
              Compared exactly against {rowsSetups.toLocaleString()} scored {rowsSetups === 1 ? "setup" : "setups"}.
            </p>
          ) : null}
          <StatGrid row={selected} entered={showStatChanges ? request : null} />
          {/* Secondary actions share one hierarchy beneath the query strip's single primary Search button. */}
          <div className="inspector-actions build-actions">
            <button type="button" className="build-action-secondary build-action-wide" onClick={() => void lockSelected()} disabled={isExporting} aria-describedby={isExporting ? "inspector-export-hint" : undefined}><LockKeyhole size={15} aria-hidden="true" />Lock stats to this build</button>
            {isExporting ? <small id="inspector-export-hint">Available when the CSV export finishes.</small> : null}
            <button
              type="button"
              aria-label="Save build"
              onClick={() => {
                const panel = document.getElementById("saved-builds-panel") as HTMLDetailsElement | null;
                if (panel) panel.open = true;
                panel?.scrollIntoView({ block: "start" });
                panel?.querySelector("input")?.focus({ preventScroll: true });
              }}
            >
              <Save size={15} aria-hidden="true" />Save
            </button>
            <button
              type="button"
              aria-pressed={pinned}
              aria-label={`${pinned ? "Unpin compare" : "Pin for compare"}: ${selected.weaponName}`}
              onClick={() => toggleCompareBench(selected)}
            >
              <Pin size={15} aria-hidden="true" />{pinned ? "Unpin" : "Pin"}
            </button>
            {canExploreTradeoffs ? (
              <button type="button" className="build-action-wide" onClick={exploreTradeoffs}>
                <ChartScatter size={15} aria-hidden="true" />Explore AR and bleed trade-offs
              </button>
            ) : null}
          </div>
          {/* The reference blocks below render after the answer above (see DetailSnapshot). */}
          {detail.selected ? <SelectionSections {...detail} /> : null}
        </div>
      ) : (
        <div className="empty-state compact">
          <strong>No build selected</strong>
          <span>Run a search and pick any row to inspect its exact math.</span>
          <ul className="empty-inspector-preview">
            <li><Flame size={14} aria-hidden="true" /><span>Attack rating &amp; damage type split</span></li>
            <li><SlidersHorizontal size={14} aria-hidden="true" /><span>Optimal stat allocation &amp; scaling</span></li>
            <li><Swords size={14} aria-hidden="true" /><span>Skill sequence &amp; stance reference</span></li>
          </ul>
        </div>
      )}
      <ReferenceSections {...detail} />
    </aside>
  );
}

type DetailSnapshot = {
  catalog: CatalogDto | null;
  selected: SolvedBuildDto | null;
  rows: SolvedBuildDto[];
  request: OptimizeRequestDto;
  resultsStale: boolean;
  lockedStatMode: boolean;
  weaponProfile: WeaponProfileDto | null;
};

// Stats, scaling, status, AR split, skill route and the explanation of the selected build.
const SelectionSections = memo(function SelectionSections({ catalog, selected, rows, request, resultsStale, lockedStatMode }: DetailSnapshot) {
  const aowSupported = aowModelSupported(catalog?.dataManifest);
  const aowAvailable = selected && hasAowDamage(selected, aowSupported);
  const rank = selected ? rows.findIndex((row) => rowFingerprint(row) === rowFingerprint(selected)) : -1;
  const runnerUp = rank === 0 ? rows[1] ?? null : null;
  // Results come only from a loaded catalog, and a profile switch clears both together.
  if (!selected || !catalog) return null;
  return (
    <>
      <div className="detail-block build-token-detail">
        <span>Attribute scaling</span>
        <ScalingTokens
          scaling={selected.effectiveScaling}
          extended={catalog.dataManifest.rules.extendedScalingGrades}
        />
      </div>
      <StatusAndStancePair row={selected} twoHanding={request.twoHanding} />
      <ArSplit ar={selected.ar} />
      <AowRouteDetails route={aowAvailable ? selected.aowRoute : null} />
      {!resultsStale ? <details className="model-coverage build-explanation disclosure">
        <summary>Why this build?</summary>
        {explainBuild(selected, buildOptimizeRequest(catalog, request, lockedStatMode), aowSupported, runnerUp).map(line => <p key={line}>{line}</p>)}
      </details> : null}
    </>
  );
});

// Reference detail: weapon poise, the stat budget and locks (also shown in the strip), and what
// the model covers, folded so the answer stays short; then saved builds and the problem report.
const ReferenceSections = memo(function ReferenceSections({ catalog, selected, request, lockedStatMode, weaponProfile }: DetailSnapshot) {
  const snapshot = budgetSnapshot(catalog, request);
  const fixedStats = usesFixedStats(catalog, request.className);
  const aowAvailable = selected && hasAowDamage(selected, aowModelSupported(catalog?.dataManifest));
  return (
    <>
      <details className="model-coverage more-details disclosure inspector-disclosure">
        <summary>More details</summary>
        {selected ? <WeaponPoiseDetails profile={weaponProfile} route={aowAvailable ? selected.aowRoute : null} twoHanding={request.twoHanding} /> : null}
        <div className="detail-block">
          <span>Stat budget</span>
          <strong>{fixedStats
            ? `Fixed stat total ${snapshot.level}` : `Level ${snapshot.level} / +${snapshot.levelUps} level ups`}</strong>
          <small>{fixedStats
            ? "Entered combat stats are evaluated as-is; class budgets and redistribution are unavailable."
            : `${snapshot.redistributable} respec points · ${snapshot.total} total points`}</small>
        </div>
        <div className="detail-block">
          <span>Stat locks</span>
          <strong>{fixedStats
            ? "Fixed stats evaluated as entered"
            : lockedStatMode && hasCombatStatLocks(request) ? "Stat locks active" : "No stat locks"}</strong>
          <small>
            {fixedStats
              ? "This profile does not derive a class budget or redistribute combat stats."
              : !lockedStatMode || !hasCombatStatLocks(request)
                ? "Every combat stat is free to move."
                : statLockLine(request)}
          </small>
        </div>
        <ModelCoverage />
      </details>
      <SavedBuildPanel selected={selected} />
      <details className="model-coverage report-problem disclosure inspector-disclosure">
        <summary>Report a problem</summary>
        <ReproductionReport />
      </details>
    </>
  );
});

export function hasStatusBuildup(row: Pick<SolvedBuildDto, "bleedBuildup" | "frostBuildup" | "poisonBuildup" | "scarletRotBuildup" | "sleepBuildup" | "madnessBuildup" | "deathBuildup">): boolean {
  return row.bleedBuildup > 0
    || row.frostBuildup > 0
    || row.poisonBuildup > 0
    || row.scarletRotBuildup > 0
    || row.sleepBuildup > 0
    || row.madnessBuildup > 0
    || row.deathBuildup > 0;
}

export function StatusAndStancePair({
  row,
  twoHanding,
}: {
  row: SolvedBuildDto;
  twoHanding: boolean;
}) {
  const emptyStatus = !hasStatusBuildup(row);
  return (
    <div className={`detail-compact-pair${emptyStatus ? " is-empty-status" : ""}`}>
      <div className={`detail-block build-token-detail${emptyStatus ? " is-empty-status" : ""}`}>
        <span>Status buildup</span>
        <StatusTokens row={row} />
      </div>
      <StanceDetail row={row} twoHanding={twoHanding} />
    </div>
  );
}

// Stance damage for the move Rankings' stance column shows, or its default move while hidden.
export function StanceDetail({ row, twoHanding }: { row: SolvedBuildDto; twoHanding: boolean }) {
  const move = useDesktopStore((state) => state.stanceColumn) ?? DEFAULT_STANCE_MOVE;
  const value = stanceValue(row, move.stanceMove, move.twoHanded);
  return (
    <div
      className="detail-block stance-detail"
      title="Listed stance damage with every hit landing. Stance column in Rankings picks the move."
    >
      <span>Stance damage · {stanceMoveLabel(move.stanceMove, move.twoHanded)}</span>
      <strong>{value === null ? "None listed" : formatStance(value)}</strong>
      {!twoHanding && move.twoHanded ? (
        <small className="stance-benchmark-note">
          {move.stanceMove === "charged_heavy" ? "Standard 2H R2 reference" : "2H reference"}
        </small>
      ) : null}
    </div>
  );
}

function ModelCoverage() {
  const catalog = useDesktopStore((state) => state.catalog);
  const request = useDesktopStore((state) => state.request);
  const aowModelUnavailable = catalog && !aowModelSupported(catalog.dataManifest);
  const profileRules = useDesktopStore(activeProfileRules);
  // weaponArForAmmunition is not yet forwarded on ProfileCapabilitiesDto (dto.rs / types.ts);
  // bundled mod profiles (Convergence) omit it while Vanilla supports ammunition AR.
  const ammoArUnavailable = Boolean(catalog && catalog.dataManifest.profile.modVersion !== null);
  const fixedStatusBuildup = profileRules?.statusBuildupScales === false;
  const objectiveWarning = aowModelUnavailable
    ? "Weapon AR, status, passives, affinities, and AoW compatibility are modeled. This profile's AoW hit and route damage is not mapped, so those objectives are unavailable."
    : request.objective === "max_ar_plus_bleed"
      ? "Buildup is modeled, but enemy resistance growth and proc explosion damage are not."
      : request.objective === "aow_first_hit" || request.objective === "aow_full_sequence"
        ? "Legal route damage, status, buff timing, physical attribute, and stamina are reported. Stamina is not optimized and unsupported effects remain warnings."
        : "Attack rating is calculated before enemy defense and negation.";
  return (
    <div className="model-coverage-notes">
      <strong>Model coverage and assumptions</strong>
      <p>{objectiveWarning}</p>
      {ammoArUnavailable ? <p>Bow and ammunition AR are not modeled for this profile.</p> : null}
      {fixedStatusBuildup ? <p>Status buildup is fixed for this profile and does not scale with Arcane.</p> : null}
      {aowModelUnavailable ? null : <p>Profile capabilities do not guarantee every skill is modeled; a skill that isn&apos;t shows no skill damage.</p>}
      <p>Scored setups count stat spreads that differ only in stats a setup doesn't use once.</p>
      <p>Temporary buff stacking is not a universal layer. Values are raw model outputs, not expected damage against a specific enemy.</p>
      <small>
        App {packageInfo.version} · {catalog?.dataManifest.profile.displayName ?? "unknown profile"} · dataset {catalog?.dataManifest.datasetVersion ?? "unknown"} · schema {catalog?.dataManifest.schemaVersion ?? "unknown"} · model {catalog?.dataManifest.modelVersion ?? "unknown"}
      </small>
      <small>
        {request.twoHanding ? "Two-handed" : "One-handed"} · {profileRules?.scadutreeScaling
          ? request.dlcScaling ? `Scadutree ${request.scadutreeLevel}` : "DLC scaling off"
          : "Scadutree unavailable"} · upgrade {request.exactUpgrade ? "exact" : "open range"}
      </small>
    </div>
  );
}

function WeaponPoiseSkeleton() {
  return (
    <div className="detail-block weapon-poise-detail" role="status" aria-label="Loading weapon data">
      <span className="skeleton" style={{ width: "38%" }} />
      <span className="skeleton" style={{ width: "72%", height: 14 }} />
      <div>
        {Array.from({ length: 6 }, (_, index) => <span className="skeleton" key={index} style={{ height: 34 }} />)}
      </div>
    </div>
  );
}

function WeaponPoiseDetails({ profile, route, twoHanding }: { profile: WeaponProfileDto | null; route: AowRouteDto | null; twoHanding: boolean }) {
  if (!profile || (!profile.moveCount && !profile.weight)) return null;
  const isTwoHanded = twoHanding || profile.forcesTwoHanding;
  const poise = isTwoHanded ? profile.twoHandedPoise : profile.oneHandedPoise;
  const aowPoise = route && route.totalPoiseDamage > 0
    ? route.actions.flatMap((action) => action.hits.map((hit) => hit.poiseDamage))
    : [];
  // Without mapped moves the attack values are unknown, not zero, so they are not shown as "None".
  const poiseEntries: [string, string | number[]][] = profile.moveCount ? [
    ["R1", poise.light],
    ["R2", poise.heavy],
    ["Charged R2", poise.chargedHeavy],
    ["Jumping R1", poise.jumpingLight],
    ["Jumping R2", poise.jumpingHeavy],
  ] : [];
  if (aowPoise.length) poiseEntries.push(["AoW", aowPoise]);
  return (
    <div className="detail-block weapon-poise-detail">
      <span>Weapon data</span>
      <strong>Weight {fixed1(profile.weight)} · {profile.moveCount} mapped poise moves · {isTwoHanded ? "2H" : "1H"}</strong>
      <small className="poise-damage-note">
        {profile.moveCount ? "PvE stance / poise damage" : "Attack poise damage isn't mapped for this weapon."}
      </small>
      {poiseEntries.length ? (
        <div>
          {poiseEntries
            .map(([label, value]) => <small key={label}><b>{label}</b>{formatPoiseDamage(value)}</small>)}
        </div>
      ) : null}
    </div>
  );
}

function formatHitEffectLabel(effect: Pick<AowEffectDto, "effectId" | "effectName">): string {
  return effect.effectName.trim() || `Effect ${effect.effectId}`;
}

export function dedupeHitWarnings(hit: Pick<AowHitDto, "effects" | "warnings">) {
  const shownEffects = new Set<string>();
  const coveredWarnings = new Set<string>();
  const effects: AowEffectDto[] = [];
  for (const effect of hit.effects) {
    if (effect.role !== "per_hit_status" && effect.isSupported) continue;
    const trimmedName = effect.effectName.trim();
    const label = trimmedName || `Effect ${effect.effectId}`;
    if (!effect.isSupported) {
      // Matches the warning emitted in core/er_optimizer_core/src/math.rs for unsupported per-hit effects.
      if (trimmedName) {
        coveredWarnings.add(`effect ${effect.effectId} (${trimmedName}) is not modeled: ${effect.reason}`);
        coveredWarnings.add(`${trimmedName}: ${effect.reason}`);
      } else {
        coveredWarnings.add(`effect ${effect.effectId} is not modeled: ${effect.reason}`);
        coveredWarnings.add(`effect ${effect.effectId} () is not modeled: ${effect.reason}`);
        coveredWarnings.add(`Effect ${effect.effectId}: ${effect.reason}`);
      }
    }
    const displayKey = `${label}\0${effect.isSupported}\0${effect.reason}`;
    if (shownEffects.has(displayKey)) continue;
    shownEffects.add(displayKey);
    effects.push(effect);
  }
  const warnings = [...new Set(hit.warnings)].filter((warning) => !coveredWarnings.has(warning));
  return { effects, warnings };
}

export function AowRouteDetails({ route }: { route: AowRouteDto | null }) {
  if (!route) return null;
  const hasPoise = route.totalPoiseDamage > 0;
  return (
    <details className="aow-route-details">
      <summary>
        <span>{route.routeLabel}</span>
        <span className="sequence-metrics">
          <span className="sequence-metric-item">
            <strong>{metricNumber(route.totalDamage.total)}</strong>
            <span>dmg</span>
          </span>
          {hasPoise ? (
            <span className="sequence-metric-item">
              <strong>{formatPoiseNumber(route.totalPoiseDamage)}</strong>
              <span>poise</span>
            </span>
          ) : null}
          <span className="sequence-metric-item">
            <strong>{fixed1(route.totalStaminaCost)}</strong>
            <span>stamina</span>
          </span>
        </span>
      </summary>
      {route.buffActivationActionId ? (
        <small>Weapon buff activates at: {route.buffActivationActionId}</small>
      ) : null}
      <small>Total status: {formatStatus(route.totalStatusBuildup)}</small>
      <div className="aow-actions">
        {route.actions.map((action) => (
          <div className="aow-action" key={`${action.actionOrder}-${action.actionId}`}>
            <b>{action.actionOrder}. {formatActionLabel(action.actionId)}</b>
            <small>{fixed1(action.staminaCost)} stamina</small>
            {action.hits.map((hit) => {
              const notes = dedupeHitWarnings(hit);
              return (
                <div className="aow-hit" key={`${hit.sheetRow}-${hit.hitOrder}`}>
                  <span>{hit.rawName}</span>
                  <strong>{metricNumber(hit.damage.total)} raw{hasPoise ? ` / ${formatPoiseNumber(hit.poiseDamage)} poise` : ""} / {hit.physicalAttackAttribute.replaceAll("_", " ")}</strong>
                  <small>{formatStatus(hit.statusBuildup)}{hit.buffActive ? " / buff active" : ""}</small>
                  {notes.effects.map((effect) => (
                    <small key={`${hit.sheetRow}-${effect.effectId}-${effect.isSupported}-${effect.reason}`} className={effect.isSupported ? "" : "tone-warning"}>
                      {formatHitEffectLabel(effect)}: {effect.reason}
                    </small>
                  ))}
                  {notes.warnings.map((warning) => <small className="tone-warning" key={warning}>{warning}</small>)}
                </div>
              );
            })}
          </div>
        ))}
      </div>
    </details>
  );
}

function formatActionLabel(actionId: string): string {
  if (actionId === "activation") return "Skill";
  if (actionId === "r1") return "R1";
  if (actionId === "r2") return "R2";
  const stage = /^stage_(\d+)$/.exec(actionId);
  return stage ? `Stage ${stage[1]}` : actionId.replaceAll("_", " ");
}

function formatPoiseDamage(value: string | number[]): string {
  const hits = Array.isArray(value) ? value : value.match(/\d+(?:\.\d+)?/g)?.map(Number) ?? [];
  if (!hits.length) return "None";
  const breakdown = hits.map(formatPoiseNumber).join(" + ");
  return hits.length > 1
    ? `${breakdown} (${formatPoiseNumber(hits.reduce((total, hit) => total + hit, 0))} total)`
    : breakdown;
}

const formatPoiseNumber = (value: number) => Number(value.toFixed(2)).toString();

function formatStatus(status: StatusBuildupDto): string {
  const values = [
    ["bleed", status.bleed],
    ["frost", status.frost],
    ["poison", status.poison],
    ["rot", status.scarletRot],
    ["sleep", status.sleep],
    ["madness", status.madness],
    ["death", status.death],
  ].filter((entry) => Number(entry[1]) > 0);
  return values.length ? values.map(([label, value]) => `${label} ${metricNumber(Number(value))}`).join(" / ") : "none";
}

// The build's combat stats in one aligned row, each with how far it moves from the stats as
// entered. Without entered stats to compare (fixed stats, previous query) only values show.
export function StatGrid({ row, entered }: { row: SolvedBuildDto; entered: OptimizeRequestDto | null }) {
  const changed = entered !== null && COMBAT_STATS.some((stat) => row.stats[stat.key] !== entered[stat.key]);
  const matchesEntered = entered !== null && !changed;
  return (
    <div className="detail-block build-token-detail stat-grid-detail">
      <div className="stat-grid-head">
        <span>Stats</span>
        {matchesEntered ? <small className="stat-grid-match">Matches entered stats</small> : null}
      </div>
      <span className="metric-token-grid stat-token-grid" role="list" aria-label="Combat stats">
        {COMBAT_STATS.map((stat) => {
          const value = row.stats[stat.key];
          const delta = entered === null ? 0 : value - entered[stat.key];
          const change = delta > 0 ? `up ${delta} from ${entered?.[stat.key]}` : delta < 0 ? `down ${-delta} from ${entered?.[stat.key]}` : null;
          return (
            <span className="metric-token" role="listitem" key={stat.key} aria-label={`${stat.name} ${value}${change ? `, ${change}` : ""}`}>
              <small aria-hidden="true">{stat.label}</small>
              <b aria-hidden="true">{value}</b>
              {changed ? (
                <small aria-hidden="true" className={`stat-change${delta > 0 ? " up" : delta < 0 ? " down" : ""}`}>
                  {delta > 0 ? `+${delta}` : delta < 0 ? `−${-delta}` : "–"}
                </small>
              ) : null}
              <span className="stat-bar-track" aria-hidden="true">
                <i className="stat-bar-fill" style={{ transform: `scaleX(${Math.max(0.04, Math.min(1, value / 99))})` }} />
              </span>
            </span>
          );
        })}
      </span>
      {changed ? <small className="stat-grid-note">Change from the stats you entered</small> : null}
    </div>
  );
}

const AR_PARTS = [
  ["physical", "Physical"],
  ["magic", "Magic"],
  ["fire", "Fire"],
  ["lightning", "Lightning"],
  ["holy", "Holy"],
] as const;

// Only the damage types the weapon deals: a row of zeros hides the one or two that matter.
export function ArSplit({ ar }: { ar: DamageBreakdownDto }) {
  const parts = AR_PARTS.filter(([key]) => ar[key] > 0);
  const total = parts.reduce((sum, [key]) => sum + ar[key], 0);
  return (
    <div className="detail-block ar-split">
      <span>AR split</span>
      {parts.length > 1 && total > 0 ? (
        <div className="ar-split-bar" aria-hidden="true">
          {parts.map(([key]) => (
            <span
              key={key}
              className={`ar-seg ar-seg-${key}`}
              style={{ width: `${(ar[key] / total) * 100}%` }}
            />
          ))}
        </div>
      ) : null}
      {parts.length ? (
        <div className="ar-split-legend">
          {parts.map(([key, name]) => (
            <span className="ar-split-item" key={key}>
              <span className={`ar-split-swatch ar-seg-${key}`} data-type={key} aria-hidden="true" />
              <strong>{name}&nbsp;{fixed1(ar[key])}</strong>
            </span>
          ))}
        </div>
      ) : (
        <strong>No damage</strong>
      )}
    </div>
  );
}

function setSheetStyle(sheet: HTMLElement, transform: string, transition: string): void {
  sheet.style.transform = transform;
  sheet.style.transition = transition;
}

export function MobileSheetBar({
  onClose,
  sheetRef,
}: {
  onClose: () => void;
  sheetRef?: RefObject<HTMLElement | null>;
}) {
  const gestureRef = useRef<{
    pointerId: number;
    startY: number;
    lastY: number;
    lastTime: number;
    velocity: number;
    dragging: boolean;
  } | null>(null);
  const sheetAnimRef = useRef<Animation | null>(null);

  function releaseCapture(target: HTMLDivElement, pointerId: number) {
    try {
      if (target.hasPointerCapture(pointerId)) target.releasePointerCapture(pointerId);
    } catch {
      // Capture may already be released on cancel or detach.
    }
  }

  function onPointerDown(event: ReactPointerEvent<HTMLDivElement>) {
    if (event.button !== 0) return;
    if ((event.target as HTMLElement | null)?.closest("button")) return;
    const sheet = sheetRef?.current;
    if (!sheet || window.innerWidth > 760) return;
    if (gestureRef.current !== null) return;

    // Catch a mid-flight spring animation cleanly from its live presentation offset.
    let baseOffset = 0;
    const running = sheetAnimRef.current;
    if (running) {
      const m = new DOMMatrixReadOnly(getComputedStyle(sheet).transform);
      baseOffset = Number.isFinite(m.m42) ? m.m42 : 0;
      running.cancel();
      sheetAnimRef.current = null;
      setSheetStyle(sheet, `translate3d(0, ${baseOffset}px, 0)`, "none");
    }

    gestureRef.current = {
      pointerId: event.pointerId,
      startY: event.clientY - baseOffset,
      lastY: event.clientY,
      lastTime: event.timeStamp,
      velocity: 0,
      dragging: baseOffset > 0,
    };
    event.currentTarget.setPointerCapture(event.pointerId);
  }

  function onPointerMove(event: ReactPointerEvent<HTMLDivElement>) {
    const gesture = gestureRef.current;
    const sheet = sheetRef?.current;
    if (!gesture || !sheet || event.pointerId !== gesture.pointerId) return;

    const dy = event.clientY - gesture.startY;
    if (!gesture.dragging) {
      if (Math.abs(dy) < 8) return;
      gesture.dragging = true;
    }

    const dt = event.timeStamp - gesture.lastTime;
    if (dt > 0) {
      const instant = (event.clientY - gesture.lastY) / dt;
      gesture.velocity = gesture.velocity === 0 ? instant : gesture.velocity * 0.3 + instant * 0.7;
      gesture.lastY = event.clientY;
      gesture.lastTime = event.timeStamp;
    }

    const y = dy < 0 ? -rubberband(-dy, window.innerHeight * 0.4) : dy;
    setSheetStyle(sheet, `translate3d(0, ${y}px, 0)`, "none");
  }

  function finishGesture(event: ReactPointerEvent<HTMLDivElement>, cancelled: boolean) {
    const gesture = gestureRef.current;
    if (!gesture || event.pointerId !== gesture.pointerId) return;
    gestureRef.current = null;
    releaseCapture(event.currentTarget, event.pointerId);

    const sheet = sheetRef?.current;
    if (!sheet || !gesture.dragging) return;

    const rawDy = event.clientY - gesture.startY;
    const offsetY = rawDy < 0 ? -rubberband(-rawDy, window.innerHeight * 0.4) : rawDy;
    const velocityPxPerSec = event.timeStamp - gesture.lastTime > 100 ? 0 : gesture.velocity * 1000;
    const projected = offsetY + projectMomentum(velocityPxPerSec);
    const shouldDismiss = !cancelled && (offsetY >= 96 || projected >= 180 || velocityPxPerSec > 450);
    const still = reducedMotion();

    if (shouldDismiss) {
      if (still) {
        setSheetStyle(sheet, "", "");
        onClose();
        return;
      }
      setSheetStyle(sheet, "translate3d(0, 100%, 0)", "none");
      const anim = sheet.animate(
        [
          { transform: `translate3d(0, ${offsetY}px, 0)` },
          { transform: "translate3d(0, 100%, 0)" },
        ],
        { duration: 220, easing: EASE_DRAWER },
      );
      sheetAnimRef.current = anim;
      anim.onfinish = () => {
        if (sheetAnimRef.current !== anim) return;
        sheetAnimRef.current = null;
        setSheetStyle(sheet, "", "");
        if (sheet.dataset.mobileSheet === "open") onClose();
      };
      return;
    }

    if (still) {
      setSheetStyle(sheet, "", "");
      return;
    }

    setSheetStyle(sheet, "translate3d(0, 0, 0)", "none");
    const anim = sheet.animate(
      [
        { transform: `translate3d(0, ${offsetY}px, 0)` },
        { transform: "translate3d(0, 0, 0)" },
      ],
      { duration: 320, easing: SPRING_PILL },
    );
    sheetAnimRef.current = anim;
    anim.onfinish = () => {
      if (sheetAnimRef.current !== anim) return;
      sheetAnimRef.current = null;
      setSheetStyle(sheet, "", "");
    };
  }

  return (
    <div
      className="mobile-sheet-bar"
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={(event) => finishGesture(event, false)}
      onPointerCancel={(event) => finishGesture(event, true)}
    >
      <button
        type="button"
        className="mobile-sheet-back"
        aria-label="Back to rankings"
        onClick={onClose}
      >
        <ArrowLeft size={16} aria-hidden="true" />
        <span>Rankings</span>
      </button>
      <span className="mobile-sheet-label">Build detail</span>
      <span className="mobile-sheet-spacer" aria-hidden="true" />
    </div>
  );
}

export function MetricGrid({
  objective,
  selectedMetric,
  arTotal,
  aowTile,
  aowAvailable,
  aowFirstHitDamage,
  aowFullSequenceDamage,
}: {
  objective: OptimizeRequestDto["objective"];
  selectedMetric: number | null;
  arTotal: number;
  aowTile: boolean;
  aowAvailable: boolean;
  aowFirstHitDamage: number | null;
  aowFullSequenceDamage: number | null;
}) {
  const tiles: { label: string; value: string | null; primary?: boolean }[] = [
    { label: objectiveLabel(objective), value: selectedMetric === null ? null : metricNumber(selectedMetric), primary: true },
  ];
  if (objective !== "max_ar") {
    tiles.push({ label: "AR", value: metricNumber(arTotal) });
  }
  if (aowTile) {
    tiles.push(
      objective === "aow_full_sequence"
        ? { label: "1st hit", value: aowAvailable ? metricNumber(aowFirstHitDamage) : null }
        : { label: "Raw AoW", value: aowAvailable ? metricNumber(aowFullSequenceDamage) : null },
    );
  }
  return (
    <div className={`metric-grid${tiles.length === 3 ? " metric-grid--three" : ""}`}>
      {tiles.map((tile) => (
        <Metric key={tile.label} label={tile.label} value={tile.value} primary={tile.primary} />
      ))}
    </div>
  );
}

// A null value is unmodeled: it reads as "Unavailable", in a quieter style than a figure.
function Metric({ label, value, primary = false }: { label: string; value: string | null; primary?: boolean }) {
  return (
    <div className={`metric-tile${primary ? " metric-tile--primary" : ""}`}>
      <span>{label}</span>
      <strong className={value === null ? "metric-unavailable" : undefined}>{value ?? "Unavailable"}</strong>
    </div>
  );
}
