import { ChevronDown, ChevronUp, Play, Redo2, RotateCcw, Terminal, Undo2 } from "lucide-react";
import { lazy, ReactNode, Suspense, useEffect, useEffectEvent, useMemo, useRef, useState } from "react";
import brandMark from "../../assets/brand-mark.png";
import { CommandAction, CommandContext } from "../../lib/commands";
import { activeMinimumCount, EIGHT_STAT_KEYS, EIGHT_STATS, hasCombatStatLocks, noStatLocks, statLine, statLockLine } from "../../lib/combat-stats";
import { fixed1 } from "../../lib/format";
import { useWeaponProfile } from "../../lib/hooks";
import { whenIdle } from "../../lib/idle";
import { isTextEntry, keyboardOwnedByOverlay } from "../../lib/keyboard";
import { objectiveLabel } from "../../lib/objectives";
import { describeStep, redoQuery, trackQueryHistory, undoQuery, useQueryHistory } from "../../lib/query-history";
import { requirementsAreEmpty, requirementsError, requirementsLabel } from "../../lib/requirements";
import {
  budgetSnapshot, classLabel, classMeta, derivedLevel, levelPatch, levelRange, optimalStartingClass, startingClassLevel, usesFixedStats,
} from "../../lib/session";
import { activeProfileRules, defaultRequest, useDesktopStore } from "../../lib/state";
import { EightStatsDto } from "../../lib/types";
import { effectiveWeaponStrength } from "../../lib/weapon-handling";
import { ShortcutsDialog } from "../command-palette/ShortcutsDialog";
import { Popover } from "../shared/Popover";
import { DraftNumberInput } from "./DraftNumberInput";
import {
  ClassEditor,
  ClassResult,
  groupingLabel,
  handednessLabel,
  HandednessEditor,
  LimitsEditor,
  loadoutSummary,
  LoadoutEditor,
  ObjectiveEditor,
  REQUIREMENT_FIELD_IDS,
  RequirementsEditor,
  resetWeaponFiltersPatch,
  ResultsEditor,
  ScalingEditor,
  UpgradeEditor,
  weaponPatch,
} from "./QueryEditors";
import { useSearchRunner } from "./useSearchRunner";

const IS_MAC = typeof navigator !== "undefined" && /Mac|iPhone|iPad|iPod/i.test(navigator.platform || navigator.userAgent);

const CommandPalette = lazy(() => import("../command-palette/CommandPalette")
  .then((module) => ({ default: module.CommandPalette })));

// The whole query as one editable line: tokens open their editors, the ribbon below keeps
// every stat visible and editable in place, and Ctrl+K edits anything by typing.
export function QueryStrip({ profile, coverage, onProfileChange }: {
  profile: ReactNode;
  coverage: ReactNode;
  onProfileChange: (profileId: string) => void;
}) {
  const catalog = useDesktopStore((state) => state.catalog);
  const profiles = useDesktopStore((state) => state.profiles);
  const request = useDesktopStore((state) => state.request);
  const loadoutSelectionRevision = useDesktopStore((state) => state.loadoutSelectionRevision);
  const patchRequest = useDesktopStore((state) => state.patchRequest);
  const applyClass = useDesktopStore((state) => state.applyClass);
  const resultsStale = useDesktopStore((state) => state.resultsStale);
  const hasRows = useDesktopStore((state) => state.rows.length > 0);
  const hasSelection = useDesktopStore((state) => state.selected !== null);
  const isSearching = useDesktopStore((state) => state.isSearching);
  const isExporting = useDesktopStore((state) => state.isExporting);
  const searchWaitingForExport = useDesktopStore((state) => state.searchWaitingForExport);
  const lockedStatMode = useDesktopStore((state) => state.lockedStatMode);
  const setLockedStatMode = useDesktopStore((state) => state.setLockedStatMode);
  const setWorkspace = useDesktopStore((state) => state.setWorkspace);
  const requestPathTrace = useDesktopStore((state) => state.requestPathTrace);
  const runner = useSearchRunner();
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [paletteLoaded, setPaletteLoaded] = useState(false);
  const [mobileQueryExpanded, setMobileQueryExpanded] = useState(false);
  const shortcuts = useRef<HTMLDivElement>(null);
  const undoStep = useQueryHistory((state) => state.past.at(-1) ?? null);
  const redoStep = useQueryHistory((state) => state.future.at(-1) ?? null);
  const announcement = useQueryHistory((state) => state.announcement);
  const undoLabel = undoStep ? describeStep(undoStep) : null;
  const redoLabel = redoStep ? describeStep(redoStep) : null;

  const meta = classMeta(catalog, request.className);
  const budget = useMemo(() => budgetSnapshot(catalog, request, lockedStatMode), [catalog, request, lockedStatMode]);
  const levels = useMemo(() => levelRange(catalog, request), [catalog, request]);
  // Mounted once here so a selected weapon's legal affinity is enforced while editors are closed.
  const profileResource = useWeaponProfile(request, patchRequest);
  const weaponProfile = profileResource.profile;
  const effectiveStr = effectiveWeaponStrength(request.strStat, request.twoHanding, weaponProfile);
  const requirementGaps = useMemo((): Record<string, number> | null => {
    const requirements = weaponProfile?.requirements;
    if (!requirements || effectiveStr === null) return null;
    return {
      strStat: Math.max(requirements.strStat - effectiveStr, 0),
      dex: Math.max(requirements.dex - request.dex, 0),
      intStat: Math.max(requirements.intStat - request.intStat, 0),
      fai: Math.max(requirements.fai - request.fai, 0),
      arc: Math.max(requirements.arc - request.arc, 0),
    };
  }, [effectiveStr, request.arc, request.dex, request.fai, request.intStat, weaponProfile]);
  const missingRequirements = requirementGaps ? Object.values(requirementGaps).some((gap) => gap > 0) : false;

  const fixedStats = usesFixedStats(catalog, request.className);
  // While a profile's catalog loads, its own rules from the profile list shape the strip.
  const rules = useDesktopStore(activeProfileRules);
  const separateUpgradeCaps = rules?.separateUpgradeCaps ?? true;
  const scadutreeAvailable = rules?.scadutreeScaling ?? true;
  const scadutreeMultipliers = rules?.scadutreeAttackMultipliers ?? [];
  const blessingMultiplier = scadutreeMultipliers[request.scadutreeLevel];
  const standardUpgradeLimit = rules?.standardMaxUpgrade ?? 25;
  const somberUpgradeLimit = rules?.somberMaxUpgrade ?? 10;
  const exactLocksActive = lockedStatMode && hasCombatStatLocks(request);
  const activeMinimums = activeMinimumCount(request);
  const savedCoverageCount = request.filters.entries.filter((entry) => entry.dimension === "coverage").length;
  const analysesAvailable = catalog !== null && hasSelection && !resultsStale && !fixedStats;
  const searchBusy = isSearching || runner.isPreparingSearch;

  const upgradeSummary = separateUpgradeCaps
    ? `${request.exactUpgrade ? "Exact" : "Up to"} +${request.standardMaxUpgrade} / +${request.somberMaxUpgrade}`
    : `${request.exactUpgrade ? "Exact" : "Up to"} +${request.standardMaxUpgrade}`;
  const scalingSummary = !scadutreeAvailable
    ? "No Scadutree"
    : request.dlcScaling
      ? `Blessing ${request.scadutreeLevel}`
      : "Base game";
  const resultsSummary = `Top ${request.topK}${request.resultGrouping === "automatic" ? "" : `, ${groupingLabel(request.resultGrouping).toLowerCase()}`}`;
  const limitParts = [
    exactLocksActive ? "Exact stats" : null,
    activeMinimums ? `${activeMinimums} minimum${activeMinimums === 1 ? "" : "s"}` : null,
    savedCoverageCount ? "Profile filters" : null,
  ].filter(Boolean);
  const limitsSummary = limitParts.length ? limitParts.join(", ") : "No minimum or exact stats";
  const optionParts = [
    scadutreeAvailable && request.dlcScaling ? scalingSummary : null,
    request.topK !== defaultRequest.topK || request.resultGrouping !== defaultRequest.resultGrouping ? resultsSummary : null,
    ...limitParts,
  ].filter(Boolean);
  const optionsSummary = optionParts.join(", ");
  const loadout = loadoutSummary(catalog, request);
  const classSummary = fixedStats ? "Custom stats" : classLabel(catalog, request.className);

  const handedness = handednessLabel(request.twoHanding);
  const requirementsSummary = requirementsLabel(request.requirements);
  const requirementsProblem = requirementsError(request);
  const statusBuildup = catalog?.dataManifest.capabilities.statusBuildup ?? true;
  // The last "Find lowest-level starting class", shown while the query still has its class and level.
  const [classResult, setClassResult] = useState<ClassResult | null>(null);
  const currentLevel = derivedLevel(catalog, request);
  const shownClassResult = classResult && !fixedStats && classResult.className === request.className && classResult.level === currentLevel
    ? classResult : null;

  useEffect(() => trackQueryHistory(), []);

  // Mount the palette (closed) once the app is idle, so the first Ctrl+K opens instantly
  // and keystrokes typed right after it are never lost to a chunk download.
  useEffect(() => {
    if (!catalog || paletteLoaded) return;
    return whenIdle(() => setPaletteLoaded(true), 500);
  }, [catalog, paletteLoaded]);

  function startSearch() {
    if (searchBusy || !catalog) return;
    setMobileQueryExpanded(false);
    setWorkspace("rankings");
    void runner.runSearch();
  }

  const onShortcut = useEffectEvent((event: KeyboardEvent) => {
    const command = (event.ctrlKey || event.metaKey) && !event.altKey;
    const key = event.key.toLowerCase();
    if (command && key === "k") {
      event.preventDefault();
      // An open shortcut list keeps the keyboard until it closes.
      if (!catalog || document.querySelector(".shortcuts-dialog:popover-open")) return;
      setPaletteLoaded(true);
      setPaletteOpen((open) => !open);
      return;
    }
    // An open modal (palette or shortcut list) owns the keyboard.
    if (event.defaultPrevented || keyboardOwnedByOverlay()) return;
    if (command && (key === "z" || key === "y") && !isTextEntry(event.target)) {
      event.preventDefault();
      if (key === "y" || event.shiftKey) redoQuery();
      else undoQuery();
    } else if (command && event.key === "Enter") {
      event.preventDefault();
      startSearch();
    } else if (event.key === "?" && !command && !isTextEntry(event.target)) {
      event.preventDefault();
      shortcuts.current?.showPopover();
    }
  });

  useEffect(() => {
    const listener = (event: KeyboardEvent) => onShortcut(event);
    window.addEventListener("keydown", listener);
    return () => window.removeEventListener("keydown", listener);
  }, []);

  const commandContext = useMemo<CommandContext | null>(() => catalog ? {
    catalog,
    request,
    lockedStatMode,
    fixedStats,
    isSearching: searchBusy,
    resultsStale,
    hasRows,
    analysesAvailable,
    profiles: profiles.map((entry) => ({
      id: entry.profile.id,
      label: `${entry.profile.displayName} ${entry.profile.modVersion ?? entry.profile.gameVersion}`,
    })),
    undoLabel,
    redoLabel,
  } : null, [analysesAvailable, catalog, fixedStats, hasRows, lockedStatMode, profiles, redoLabel, request, resultsStale, searchBusy, undoLabel]);

  function optimizeClass() {
    const targets: EightStatsDto = request;
    const optimal = optimalStartingClass(catalog, targets, request.className);
    const targetLevel = startingClassLevel(optimal, targets);
    const stats = Object.fromEntries(EIGHT_STAT_KEYS.map((key) => [
      key,
      Math.max(optimal.baseStats[key], targets[key]),
    ])) as unknown as EightStatsDto;
    patchRequest({ className: optimal.name, characterLevel: targetLevel, ...stats });
    setClassResult({ className: optimal.name, level: derivedLevel(catalog, useDesktopStore.getState().request) });
  }

  function resetStats() {
    if (fixedStats) patchRequest(Object.fromEntries(EIGHT_STAT_KEYS.map((key) => [key, 1])));
    else patchRequest({ ...classMeta(catalog, useDesktopStore.getState().request.className).baseStats });
  }

  // The objective editor's "Max AR with minimum bleed": rank by AR, then open the requirement.
  function maxArWithBleed() {
    patchRequest({ objective: "max_ar" });
    const panel = document.querySelector<HTMLElement>(".requirements-panel");
    panel?.showPopover();
    document.getElementById(REQUIREMENT_FIELD_IDS.minBleed)?.querySelector("input")?.focus();
  }

  function clearLocks() {
    setLockedStatMode(false);
    patchRequest(noStatLocks());
  }

  function runCommand(action: CommandAction) {
    const current = useDesktopStore.getState().request;
    switch (action.kind) {
      case "patch":
        patchRequest(action.patch);
        break;
      case "lock":
        patchRequest(action.patch);
        setLockedStatMode(true);
        break;
      case "class":
        applyClass(action.className);
        break;
      case "weapon":
        patchRequest(weaponPatch(current, action.weaponName));
        runner.markManualWeapon();
        break;
      case "lockedMode":
        setLockedStatMode(action.value);
        break;
      case "clearLocks":
        clearLocks();
        break;
      case "workspace":
        setWorkspace(action.workspace);
        break;
      case "planLevels":
        requestPathTrace(action.horizon);
        setWorkspace("paths");
        break;
      case "profile":
        onProfileChange(action.profileId);
        break;
      case "search":
        startSearch();
        break;
      case "cancelSearch":
        void runner.cancelSearch();
        break;
      case "optimizeClass":
        optimizeClass();
        break;
      case "resetStats":
        resetStats();
        break;
      case "resetFilters":
        patchRequest(resetWeaponFiltersPatch(current));
        break;
      case "undo":
        undoQuery();
        break;
      case "redo":
        redoQuery();
        break;
      case "shortcuts":
        shortcuts.current?.showPopover();
        break;
    }
  }

  return (
    <header className="query-strip" data-mobile-expanded={mobileQueryExpanded ? "true" : "false"}>
      <div className="strip-line">
        <div className="strip-brand" role="img" aria-label="Tarnished's Arsenal">
          <img src={brandMark} width={30} height={30} alt="" />
          <span aria-hidden="true">Arsenal</span>
        </div>
        {profile}
        <fieldset className="strip-query" disabled={!catalog} aria-busy={!catalog}>
          <legend className="sr-only">Search query</legend>
          <Popover label="Objective" changeKey={request.objective} trigger={objectiveLabel(request.objective)} triggerLabel={`Objective: ${objectiveLabel(request.objective)}`} triggerClassName="strip-token" panelClassName="editor-panel">
            {(close) => (
              <ObjectiveEditor
                objectives={catalog?.objectiveIds ?? []}
                objective={request.objective}
                patchRequest={patchRequest}
                close={close}
                onMaxArWithBleed={statusBuildup ? () => {
                  close();
                  maxArWithBleed();
                } : undefined}
              />
            )}
          </Popover>
          <span className="strip-joiner">with</span>
          <Popover label="Loadout" changeKey={loadout} trigger={<span className="token-text">{loadout}</span>} triggerLabel={`Loadout: ${loadout}`} triggerTitle={loadout} triggerClassName="strip-token loadout-token" panelClassName="editor-panel loadout-panel">
            <LoadoutEditor
              catalog={catalog}
              request={request}
              patchRequest={patchRequest}
              runner={runner}
              loadoutSelectionRevision={loadoutSelectionRevision}
              separateUpgradeCaps={separateUpgradeCaps}
            />
          </Popover>
          <span className="strip-joiner">at</span>
          <Popover label="Upgrades" changeKey={upgradeSummary} trigger={upgradeSummary} triggerLabel={`Upgrades: ${upgradeSummary}`} triggerClassName="strip-token" panelClassName="editor-panel">
            <UpgradeEditor
              request={request}
              patchRequest={patchRequest}
              separateUpgradeCaps={separateUpgradeCaps}
              standardUpgradeLimit={standardUpgradeLimit}
              somberUpgradeLimit={somberUpgradeLimit}
              weaponProfile={weaponProfile}
            />
          </Popover>
          <Popover
            label="Handedness"
            changeKey={handedness}
            trigger={handedness}
            triggerLabel={`Handedness: ${handedness}`}
            triggerTitle="Two-handing counts Strength as 1.5x where the weapon allows it"
            triggerClassName="strip-token"
            panelClassName="editor-panel"
          >
            {(close) => <HandednessEditor twoHanding={request.twoHanding} patchRequest={patchRequest} close={close} />}
          </Popover>
          <Popover
            label="Build requirements"
            changeKey={requirementsSummary}
            trigger={<span className="token-text">{requirementsAreEmpty(request.requirements) ? "No requirements" : requirementsSummary}</span>}
            triggerLabel={`Build requirements: ${requirementsAreEmpty(request.requirements) ? "No requirements" : requirementsSummary}`}
            triggerTitle={requirementsProblem ?? "Minimum bleed buildup, AR and stance a ranked build must reach"}
            triggerClassName={`strip-token requirements-token${requirementsProblem ? " attention" : ""}`}
            panelClassName="editor-panel requirements-panel"
          >
            <RequirementsEditor request={request} patchRequest={patchRequest} statusBuildup={statusBuildup} />
          </Popover>
          {/* Rarely changed settings share one token, which names only what differs from the defaults. */}
          <Popover
            label="More options"
            changeKey={optionsSummary}
            trigger={optionParts.length ? optionsSummary : "More options"}
            triggerLabel={`More options: ${scalingSummary}, ${resultsSummary}, ${limitsSummary}`}
            triggerTitle={scadutreeAvailable && request.dlcScaling && blessingMultiplier !== undefined
              ? `Scadutree Blessing ${request.scadutreeLevel}: x${blessingMultiplier.toFixed(2)} damage`
              : "Scadutree Blessing, result count and grouping, minimum and exact stats"}
            triggerClassName={`strip-token${limitParts.length ? " attention" : ""}`}
            panelClassName="editor-panel options-panel"
          >
            <div className="editor-sections">
              <section aria-labelledby="options-scaling">
                <h3 id="options-scaling">DLC scaling</h3>
                {scadutreeAvailable ? (
                  <ScalingEditor request={request} patchRequest={patchRequest} attackMultipliers={scadutreeMultipliers} />
                ) : (
                  <div className="editor-body profile-rule-note" role="note">
                    <span>Profile rule</span>
                    <strong>No Scadutree Blessing</strong>
                    <small>This profile calculates weapon AR without blessing controls.</small>
                  </div>
                )}
              </section>
              <section aria-labelledby="options-results">
                <h3 id="options-results">Results</h3>
                <ResultsEditor request={request} patchRequest={patchRequest} />
              </section>
              <section aria-label="Minimum and exact stats" className="options-limits">
                <LimitsEditor
                  request={request}
                  patchRequest={patchRequest}
                  fixedStats={fixedStats}
                  lockedStatMode={lockedStatMode}
                  exactLocksActive={exactLocksActive}
                  onClearLocks={clearLocks}
                />
              </section>
            </div>
          </Popover>
        </fieldset>
        <div className="strip-actions">
          <div className="strip-history" role="group" aria-label="Query history">
            <button
              type="button"
              className="strip-icon"
              aria-label={undoLabel ? `Undo ${undoLabel}` : "Undo"}
              title={undoLabel ? `Undo ${undoLabel} (Ctrl+Z)` : "Nothing to undo"}
              aria-keyshortcuts="Control+Z"
              disabled={!undoLabel}
              onClick={() => undoQuery()}
            >
              <Undo2 size={15} aria-hidden="true" />
            </button>
            <button
              type="button"
              className="strip-icon"
              aria-label={redoLabel ? `Redo ${redoLabel}` : "Redo"}
              title={redoLabel ? `Redo ${redoLabel} (Ctrl+Y)` : "Nothing to redo"}
              aria-keyshortcuts="Control+Y Control+Shift+Z"
              disabled={!redoLabel}
              onClick={() => redoQuery()}
            >
              <Redo2 size={15} aria-hidden="true" />
            </button>
            <span className="sr-only" role="status">{announcement}</span>
          </div>
          <button
            type="button"
            className="strip-palette"
            aria-label="Edit anything"
            aria-keyshortcuts="Control+K"
            title="Edit anything by typing (Ctrl+K). Press ? for every shortcut."
            disabled={!catalog}
            onClick={() => {
              setPaletteLoaded(true);
              setPaletteOpen(true);
            }}
          >
            <Terminal size={14} aria-hidden="true" />
            <span className="strip-palette-label">Edit anything</span>
            {/* Shortcut hint renders via CSS ::before so aria-keyshortcuts stays the single AT label
                and WCAG 2.5.3 label-content-name-mismatch is never tripped when the text label hides. */}
            <kbd className="strip-kbd" aria-hidden="true" data-shortcut={IS_MAC ? "⌘K" : "Ctrl K"} />
          </button>
          {/* Search keeps its place on every tab; from another tab it opens Rankings, like Ctrl+Enter. */}
          <button
            className={`search-button ${searchBusy ? "busy" : ""}`}
            type="button"
            title={searchBusy ? undefined : "Shortcut: Ctrl+Enter"}
            aria-keyshortcuts={searchBusy ? undefined : "Control+Enter"}
            onClick={searchBusy ? runner.cancelSearch : startSearch}
            aria-describedby={isExporting ? "search-export-hint" : undefined}
            disabled={runner.searchCancellationRequested || (!isSearching && !catalog)}
          >
            {searchBusy ? <RotateCcw size={16} aria-hidden="true" /> : <Play size={16} aria-hidden="true" />}
            {searchBusy
              ? (runner.searchCancellationRequested ? "Cancelling…" : "Cancel search")
              : resultsStale ? "Update results" : "Search"}
          </button>
        </div>
      </div>

      <div className="mobile-query-summary">
        <button
          type="button"
          className="mobile-query-toggle"
          aria-expanded={mobileQueryExpanded}
          aria-controls="query-controls-drawer"
          onClick={() => setMobileQueryExpanded((v) => !v)}
        >
          {mobileQueryExpanded ? (
            <span className="mobile-query-summary-text mobile-query-editing-title">
              <strong>Edit search &amp; stats</strong>
              <span>Adjust filters, level, or attributes below</span>
            </span>
          ) : (
            <span className="mobile-query-summary-text">
              <strong>{`${objectiveLabel(request.objective)} · ${loadout} · ${upgradeSummary}`}</strong>
              <span>{`${classSummary} · ${fixedStats ? `Total ${currentLevel}` : `Lv ${currentLevel}`} · ${handedness}${optionParts.length ? ` · ${optionParts.length} opt` : ""}`}</span>
            </span>
          )}
          <span className="mobile-query-toggle-action">
            {mobileQueryExpanded ? "Done" : "Edit"}
            {mobileQueryExpanded
              ? <ChevronUp size={15} aria-hidden="true" />
              : <ChevronDown size={15} aria-hidden="true" />}
          </span>
        </button>
      </div>

      <fieldset id="query-controls-drawer" className="strip-ribbon" disabled={!catalog}>
        <legend className="sr-only">Character stats</legend>
        {/* Starting class sits with the level and stats it sets. */}
        <span className="ribbon-class">
          <span className="ribbon-caption" aria-hidden="true">Starting class</span>
          <Popover
            label="Starting class"
            changeKey={classSummary}
            trigger={classSummary}
            triggerLabel={`Starting class: ${classSummary}`}
            triggerClassName="strip-token"
            panelClassName="editor-panel"
          >
            <ClassEditor
              catalog={catalog}
              request={request}
              fixedStats={fixedStats}
              applyClass={applyClass}
              onOptimize={optimizeClass}
              onReset={resetStats}
              result={shownClassResult}
            />
          </Popover>
        </span>
        {fixedStats ? (
          <label className="ribbon-level">
            Stat total
            <input readOnly value={currentLevel} />
          </label>
        ) : (
          // Level is the stat total: a new level adds or removes STR to ARC points for Search to spend.
          <label className="ribbon-level" title="Set a target level: Search spends the extra STR, DEX, INT, FAI and ARC points">
            Level
            <DraftNumberInput
              min={levels.min}
              max={levels.max}
              value={currentLevel}
              onCommit={(level) => patchRequest(levelPatch(catalog, useDesktopStore.getState().request, level))}
            />
          </label>
        )}
        {/* Definitions are also read in place, so keyboard and screen-reader users get them too. */}
        {!fixedStats ? (
          <span className="ribbon-readout" title={`Levels above ${request.className}'s base level ${budget.baseLevel}`}>
            <span>Level-ups</span>
            <strong>{budget.levelUps}</strong>
            <span className="sr-only">, levels above {request.className}'s base level {budget.baseLevel}</span>
          </span>
        ) : null}
        <span
          className="ribbon-readout"
          title={fixedStats
            ? "Search uses the entered combat stats exactly"
            : "STR/DEX/INT/FAI/ARC points a respec can move: what is left after class minimums, fixed VIG/MND/END, minimum floors and exact stats in use"}
        >
          <span>{fixedStats ? "Mode" : "Respec points"}</span>
          <strong>{fixedStats ? "Fixed stats" : budget.redistributable}</strong>
          <span className="sr-only">{fixedStats
            ? ", search uses the entered combat stats exactly"
            : ", STR, DEX, INT, FAI and ARC points a respec can move, after class minimums, fixed VIG, MND and END, minimum floors and exact stats in use"}</span>
        </span>
        <span className="ribbon-divider" aria-hidden="true" />
        <div className="ribbon-stats">
          {EIGHT_STATS.map(({ label, key }, index) => (
            <label
              key={key}
              className={`ribbon-stat ${index >= 3 ? "combat-stat" : "base-stat"}${index === 3 ? " combat-start" : ""}${requirementGaps && (requirementGaps[key] ?? 0) > 0 ? " stat-short" : ""}`}
              title={requirementGaps && (requirementGaps[key] ?? 0) > 0 ? `${requirementGaps[key]} below the selected weapon's requirement` : undefined}
            >
              {label}
              <DraftNumberInput
                description={requirementGaps && (requirementGaps[key] ?? 0) > 0 ? `${requirementGaps[key]} below the selected weapon's requirement` : undefined}
                min={Math.max(1, meta.baseStats[key])}
                max={99}
                value={request[key]}
                onCommit={(value) => patchRequest({ [key]: value })}
              />
            </label>
          ))}
        </div>
        <span className="ribbon-divider" aria-hidden="true" />
        <div className="ribbon-status">
          {exactLocksActive ? (
            <span className="active-lock-warning">
              <span role="status" title="Changing class, level or loadout keeps these exact stats and may leave no legal build.">
                <strong>Exact stats:</strong> <span>{statLockLine(request)}</span>
              </span>
              <button type="button" className="ribbon-clear" onClick={clearLocks}>Clear exact stats</button>
            </span>
          ) : fixedStats ? null : (
            // Fixed-stat profiles already say so in the Mode readout.
            <span className="ribbon-mode" title="Search moves STR, DEX, INT, FAI and ARC within your level; VIG, MND and END stay as entered.">Search optimizes STR–ARC</span>
          )}
          {weaponProfile ? (
            <span className={`requirements-strip ${missingRequirements ? "missing" : ""}`}>
              <span>{missingRequirements ? "Requirements unmet" : "Requirements clear"}</span>
              <strong>{statLine(weaponProfile.requirements)}</strong>
            </span>
          ) : null}
          {profileResource.status === "loading" ? (
            <span className="requirements-skeleton" role="status" aria-label="Loading weapon requirements">
              <span className="skeleton" />
              <span className="skeleton" />
            </span>
          ) : null}
          {profileResource.status === "error" ? (
            <span className="ribbon-error" role="alert">
              <small>Weapon profile unavailable: {profileResource.error}</small>
              <button type="button" onClick={profileResource.retry}>Retry weapon profile</button>
            </span>
          ) : null}
          {savedCoverageCount ? <span className="ribbon-alert">Profile filters active</span> : null}
        </div>
        <div className="ribbon-end">
          {runner.isPreparingSearch ? <small className="ribbon-checking" role="status">Checking loadout…</small> : null}
          {isExporting ? <small className="ribbon-checking" id="search-export-hint">{searchWaitingForExport
            ? "Search queued. It runs when the CSV export finishes."
            : "A search started now runs when the CSV export finishes."}</small> : null}
          {coverage}
        </div>
      </fieldset>

      <SearchProgress searching={isSearching} searchStartedAt={runner.searchStartedAt} objective={objectiveLabel(request.objective)} />

      <ShortcutsDialog ref={shortcuts} />
      {paletteLoaded ? (
        <Suspense fallback={null}>
          <CommandPalette
            open={paletteOpen}
            context={commandContext}
            onRun={runCommand}
            onClose={() => setPaletteOpen(false)}
          />
        </Suspense>
      ) : null}
    </header>
  );
}

// The forge bar runs along the bottom edge of the query strip while a search is active,
// keeping the strip's height invariant across idle, searching, and completed states.
function SearchProgress({ searching, searchStartedAt, objective }: { searching: boolean; searchStartedAt: number | null; objective: string }) {
  const rows = useDesktopStore((state) => state.rows);
  const [run, setRun] = useState({ searching, rows, landed: false });
  if (run.searching !== searching) setRun({ searching, rows, landed: !searching && rows !== run.rows });
  useEffect(() => {
    if (!run.landed) return;
    const timer = window.setTimeout(() => setRun((current) => ({ ...current, landed: false })), 700);
    return () => window.clearTimeout(timer);
  }, [run.landed]);
  // The live region stays mounted and names start and finish only, not every progress poll.
  return <>
    <span className="sr-only" role="status">{searching ? "Searching" : run.landed ? `Search done, ${rows.length} ranked` : ""}</span>
    {searching || run.landed ? (
      <div className="query-strip-progress-overlay">
        {searching
          ? <SearchProgressPanel searchStartedAt={searchStartedAt} objective={objective} />
          : (
            <div className="progress-strip landed" aria-hidden="true">
              <span className="forge-bar">
                <i />
                <b className="forge-sheen" style={{ width: "100%" }} />
                <i className="forge-edge" />
              </span>
            </div>
          )}
      </div>
    ) : null}
  </>;
}

function SearchProgressPanel({ searchStartedAt, objective }: { searchStartedAt: number | null; objective: string }) {
  const progress = useDesktopStore((state) => state.progress);
  const [elapsedMs, setElapsedMs] = useState(0);
  const ticking = progress === null;
  useEffect(() => {
    if (!ticking) return;
    const startedAt = searchStartedAt ?? Date.now();
    const tick = window.setInterval(() => setElapsedMs(Date.now() - startedAt), 200);
    return () => window.clearInterval(tick);
  }, [searchStartedAt, ticking]);
  const pct = progress ? Math.min(100, (progress.checked / Math.max(progress.total, 1)) * 100) : null;
  const fill = pct === null ? undefined : { transform: `translateX(${pct - 100}%)` };
  return (
    <div className="progress-strip">
      <span className="progress-meta">
        <span>{pct === null ? "Starting" : `${fixed1(pct)}%`}</span>
        <strong aria-label={progress ? `${objective} best score` : "Elapsed time"}>
          {progress ? fixed1(progress.bestScore) : formatDuration(elapsedMs)}
        </strong>
        <span>{progress ? `${progress.eligible} covered` : "checking"}</span>
      </span>
      <span className={`forge-bar ${pct === null ? "indeterminate" : ""}`}>
        <i style={fill} />
        <b className="forge-sheen" style={pct === null ? undefined : { width: `${pct}%` }} />
        <i className="forge-edge" style={fill} />
      </span>
      <small>{formatDuration(progress?.elapsedMs ?? elapsedMs)}</small>
    </div>
  );
}

function formatDuration(ms: number): string {
  const seconds = Math.max(0, ms / 1000);
  return `${seconds.toFixed(seconds < 10 ? 1 : 0)}s`;
}
