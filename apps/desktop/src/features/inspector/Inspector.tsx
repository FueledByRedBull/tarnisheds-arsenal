import { ChartScatter, LockKeyhole, Pin, Save, Target, TriangleAlert } from "lucide-react";
import { memo, useDeferredValue, useEffect, useMemo, useRef } from "react";
import { bleedTradeoffUnavailableReason } from "../../lib/bleed-tradeoffs";
import { useWeaponProfileResource } from "../../lib/hooks";
import { COMBAT_STATS, hasCombatStatLocks, statLockLine } from "../../lib/combat-stats";
import { compactNumber, fixed1 } from "../../lib/format";
import { aowModelSupported, hasAowDamage, metricForObjective, objectiveLabel } from "../../lib/objectives";
import { DEFAULT_STANCE_MOVE, formatStance, stanceMoveLabel, stanceValue } from "../../lib/requirements";
import { budgetSnapshot, buildOptimizeRequest, rowFingerprint, usesFixedStats } from "../../lib/session";
import { EASE_OUT, reducedMotion } from "../../lib/motion";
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
  // A new selection updates the panel in place and fades it in, instead of rebuilding it.
  const fade = useRef<HTMLDivElement>(null);
  const selectedKey = rowFingerprint(selected);
  useEffect(() => {
    if (!selectedKey) return;
    // Reduced motion keeps the fade and drops the rise.
    fade.current?.animate(
      reducedMotion()
        ? [{ opacity: 0.35 }, { opacity: 1 }]
        : [{ opacity: 0.35, transform: "translateY(4px)" }, { opacity: 1, transform: "none" }],
      { duration: 200, easing: EASE_OUT },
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
    <aside className="inspector" aria-labelledby="build-detail-title">
      <h2 className="inspector-title" id="build-detail-title">
        <Target size={17} />
        <span>Build detail</span>
      </h2>
      {selected ? (
        <div className="selection-detail" ref={fade}>
          <div className="selected-build">
            <div className="selected-build-head">
              <div className="selected-build-title">
                <strong>{selected.weaponName}</strong>
                {/* Shown only while the header is stuck (styles.css), so the answer stays in view. */}
                <span className="selected-build-metric" aria-hidden="true">{selectedMetric === null ? "" : fixed1(selectedMetric)}</span>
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
          <div className="metric-grid">
            <Metric label={objectiveLabel(request.objective)} value={selectedMetric === null ? null : fixed1(selectedMetric)} />
            {request.objective !== "max_ar" ? <Metric label="AR" value={fixed1(selected.ar.total)} /> : null}
            {aowTile ? <Metric label="Raw AoW" value={aowAvailable ? compactNumber(selected.aowFullSequenceDamage) : null} /> : null}
          </div>
          {/* A loaded saved build is alone in the list without having been ranked against anything. */}
          {rank >= 0 && !resultsStale && rowsSetups !== null ? (
            <p className="rank-context">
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
          {/* The one action that searches leads at full width; the bookkeeping pair shares a row. */}
          <div className="inspector-actions build-actions">
            <button type="button" className="build-action-primary" onClick={() => void lockSelected()} disabled={isExporting} aria-describedby={isExporting ? "inspector-export-hint" : undefined}><LockKeyhole size={15} aria-hidden="true" />Lock stats to this build</button>
            {isExporting ? <small id="inspector-export-hint">Available when the CSV export finishes.</small> : null}
            <button
              type="button"
              onClick={() => {
                const panel = document.getElementById("saved-builds-panel") as HTMLDetailsElement | null;
                if (panel) panel.open = true;
                panel?.scrollIntoView({ block: "start" });
                panel?.querySelector("input")?.focus({ preventScroll: true });
              }}
            >
              <Save size={15} aria-hidden="true" />Save build
            </button>
            <button
              type="button"
              aria-pressed={pinned}
              aria-label={`${pinned ? "Unpin compare" : "Pin for compare"}: ${selected.weaponName}`}
              onClick={() => toggleCompareBench(selected)}
            >
              <Pin size={15} aria-hidden="true" />{pinned ? "Unpin compare" : "Pin for compare"}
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
          <span>Search, then pick a ranked row to see why it wins.</span>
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
      <div className="detail-block build-token-detail">
        <span>Status buildup</span>
        <StatusTokens row={selected} />
      </div>
      <StanceDetail row={selected} />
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
      <details className="model-coverage more-details disclosure">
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
      <details className="model-coverage report-problem disclosure">
        <summary>Report a problem</summary>
        <ReproductionReport />
      </details>
    </>
  );
});

// Stance damage for the move Rankings' stance column shows, or its default move while hidden.
function StanceDetail({ row }: { row: SolvedBuildDto }) {
  const move = useDesktopStore((state) => state.stanceColumn) ?? DEFAULT_STANCE_MOVE;
  const value = stanceValue(row, move.stanceMove, move.twoHanded);
  return (
    <div className="detail-block stance-detail">
      <span>Stance damage · {stanceMoveLabel(move.stanceMove, move.twoHanded)}</span>
      <strong>{value === null ? "None listed" : formatStance(value)}</strong>
      <small>Listed stance damage with every hit landing. Stance column in Rankings picks the move.</small>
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
        <strong>{compactNumber(route.totalDamage.total)} dmg{hasPoise ? ` / ${formatPoiseNumber(route.totalPoiseDamage)} poise` : ""} / {fixed1(route.totalStaminaCost)} stamina</strong>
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
                  <strong>{compactNumber(hit.damage.total)} raw{hasPoise ? ` / ${formatPoiseNumber(hit.poiseDamage)} poise` : ""} / {hit.physicalAttackAttribute.replaceAll("_", " ")}</strong>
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
  return values.length ? values.map(([label, value]) => `${label} ${compactNumber(Number(value))}`).join(" / ") : "none";
}

// The build's combat stats in one aligned row, each with how far it moves from the stats as
// entered. Without entered stats to compare (fixed stats, previous query) only values show.
function StatGrid({ row, entered }: { row: SolvedBuildDto; entered: OptimizeRequestDto | null }) {
  const changed = entered !== null && COMBAT_STATS.some((stat) => row.stats[stat.key] !== entered[stat.key]);
  return (
    <div className="detail-block build-token-detail stat-grid-detail">
      <span>Stats</span>
      <span className="metric-token-grid stat-token-grid" role="list" aria-label="Combat stats">
        {COMBAT_STATS.map((stat) => {
          const value = row.stats[stat.key];
          const delta = entered === null ? 0 : value - entered[stat.key];
          const change = delta > 0 ? `up ${delta} from ${entered?.[stat.key]}` : delta < 0 ? `down ${-delta} from ${entered?.[stat.key]}` : null;
          return (
            <span className="metric-token" role="listitem" key={stat.key} aria-label={`${stat.name} ${value}${change ? `, ${change}` : ""}`}>
              <small aria-hidden="true">{stat.label}</small>
              <b aria-hidden="true">{value}</b>
              {entered !== null ? (
                <small aria-hidden="true" className={`stat-change${delta > 0 ? " up" : delta < 0 ? " down" : ""}`}>
                  {delta > 0 ? `+${delta}` : delta < 0 ? `−${-delta}` : "–"}
                </small>
              ) : null}
            </span>
          );
        })}
      </span>
      {entered !== null ? <small className="stat-grid-note">{changed ? "Change from the stats you entered" : "Uses your stats as entered"}</small> : null}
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
function ArSplit({ ar }: { ar: DamageBreakdownDto }) {
  const parts = AR_PARTS.filter(([key]) => ar[key] > 0);
  return (
    <div className="detail-block ar-split">
      <span>AR split</span>
      <strong>{parts.length ? parts.map(([key, name]) => `${name} ${fixed1(ar[key])}`).join(" · ") : "No damage"}</strong>
    </div>
  );
}

// A null value is unmodeled: it reads as "Unavailable", in a quieter style than a figure.
function Metric({ label, value }: { label: string; value: string | null }) {
  return (
    <div className="metric-tile">
      <span>{label}</span>
      <strong className={value === null ? "metric-unavailable" : undefined}>{value ?? "Unavailable"}</strong>
    </div>
  );
}
