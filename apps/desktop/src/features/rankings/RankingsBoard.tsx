import { ArrowDown, ArrowDownUp, ArrowUp, ChevronLeft, ChevronRight, Download, Info, LockKeyhole, MoreHorizontal, Pin, RefreshCcw, SlidersHorizontal, Sparkles, TrendingUp } from "lucide-react";
import { memo, ReactNode, useCallback, useDeferredValue, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { downloadText, rankingsCsvFilename, rankingsToCsv } from "../../lib/csv";
import { activeMinimumCount, hasCombatStatLocks } from "../../lib/combat-stats";
import { errorMessage, fixed1, metricDecimal1, metricNumber } from "../../lib/format";
import { aowModelSupported, hasAowDamage, metricForObjective, objectiveLabel } from "../../lib/objectives";
import { buildOptimizeRequest, classLabel, CUSTOM_STATS_CLASS, derivedLevel, rowFingerprint, upgradeCapPatch, usesFixedStats } from "../../lib/session";
import { WORKSPACE_LOCK_REASON_ID, workspaceLockReason } from "../../lib/workspace-lock";
import { resetWeaponFiltersPatch } from "../query-strip/QueryEditors";
import { EASE_OUT, reducedMotion, settleRanking } from "../../lib/motion";
import { RankedEntry, RankMovement, RankSortKey, rankMovements, sortRanked } from "../../lib/ranking-view";
import {
  formatStance, STANCE_MOVE_OPTIONS, StanceMoveChoice, stanceMoveFromKey, stanceMoveKey, stanceMoveLabel, stanceValue,
} from "../../lib/requirements";
import { useDesktopStore, useLoadedCatalog } from "../../lib/state";
import { ObjectiveId, OptimizeRequestDto, SearchProgressDto, SolvedBuildDto } from "../../lib/types";
import { lockRowAndSearch, runSearchFromStore, runSearchRequestForRows } from "../../lib/workflows";
import packageInfo from "../../../package.json";
import { COMBAT_STAT_LABELS, ScalingTokens, StatTokens } from "../shared/BuildMetricTokens";
import { Popover } from "../shared/Popover";
import { SkeletonRows } from "../shared/SkeletonRows";

// The first-run example: a standard-path weapon, so its upgrade fits either cap rule.
const STARTER_EXAMPLE = { weaponName: "Uchigatana", affinity: "Standard", upgrade: 3 } as const;

// What each column means, said once in the column guide and read as each header's description.
const COLUMN_GUIDE = [
  ["loadout", "Loadout", "Weapon, affinity, skill, and reinforcement level."],
  ["scaling", "Scaling", "Attribute contribution grade at the shown reinforcement level."],
  ["stats", "Stats", "The combat stats this build uses."],
  ["ar", "AR", "Raw attack rating before enemy defense and negation. Build Detail splits it by damage type."],
  ["skill", "Skill damage", "Raw damage of one complete legal Ash of War route, with its first damaging hit. Native skills are the weapon's fixed skill."],
  ["stance", "Stance", "Optional, chosen with Stance column: the move's listed stance damage with every hit landing. – means the weapon lists none."],
  ["score", "Objective", "The value the active ranking objective sorts by."],
  ["pin", "Pin (P)", "Adds the result to Compare as a target."],
  ["lock", "Lock stats (L)", "Sets the next search's exact STR, DEX, INT, FAI and ARC to the result's stats and searches again."],
] as const;
const guideId = (key: string) => `column-guide-${key}`;

export function RankingsBoard() {
  const liveRows = useDesktopStore((state) => state.rows);
  // New results render in a deferred pass, which React splits into short tasks, and commit
  // with their movement baseline; the board keeps its searching look until then.
  const rows = useDeferredValue(liveRows);
  const rankBaseline = useDeferredValue(useDesktopStore((state) => state.rankBaseline));
  const liveSelected = useDesktopStore((state) => state.selected);
  // The selection results bring waits for their rows; a click on a row shows at once.
  const deferredSelected = useDeferredValue(liveSelected);
  const selected = rows === liveRows ? liveSelected : deferredSelected;
  const selectRow = useDesktopStore((state) => state.selectRow);
  const setMobileInspectorOpen = useDesktopStore((state) => state.setMobileInspectorOpen);
  const handleSelectRow = useCallback((row: SolvedBuildDto) => {
    selectRow(row);
    if (typeof window !== "undefined" && window.matchMedia("(max-width: 760px)").matches) {
      setMobileInspectorOpen(true);
    }
  }, [selectRow, setMobileInspectorOpen]);
  const compareBench = useDesktopStore((state) => state.compareBench);
  const toggleCompareBench = useDesktopStore((state) => state.toggleCompareBench);
  const catalog = useLoadedCatalog();
  const request = useDesktopStore((state) => state.request);
  const patchRequest = useDesktopStore((state) => state.patchRequest);
  const lockedStatMode = useDesktopStore((state) => state.lockedStatMode);
  const isSearching = useDesktopStore((state) => state.isSearching);
  const searchGeneration = useDesktopStore((state) => state.searchGeneration);
  const resultsStale = useDesktopStore((state) => state.resultsStale);
  const rowsSetups = useDesktopStore((state) => state.rowsSetups);
  const pushNotice = useDesktopStore((state) => state.pushNotice);
  const setError = useDesktopStore((state) => state.setError);
  // The board stays rendered while another workspace is shown (App.tsx), so it follows that here,
  // deferred like the other workspaces so that both switch in the same commit.
  const shown = useDeferredValue(useDesktopStore((state) => state.activeWorkspace === "rankings"));
  const objective = useDesktopStore((state) => state.request.objective);
  // A finished search leaves its objective with the rows, so zero rows after one means it found none.
  const searched = useDesktopStore((state) => state.rowsObjective !== null);
  const isExporting = useDesktopStore((state) => state.isExporting);
  const setExporting = useDesktopStore((state) => state.setExporting);
  const exportController = useRef<AbortController | null>(null);
  const [exportProgress, setExportProgress] = useState<SearchProgressDto | null>(null);
  const [mobileMoreOpen, setMobileMoreOpen] = useState(false);
  const mobileExportTitleId = useId();
  const exportCache = useRef<{ signature: string; rows: SolvedBuildDto[] } | null>(null);
  const [sort, setSort] = useState<{ key: RankSortKey; reverse: boolean }>({ key: "rank", reverse: false });
  const [showIdenticalStats, setShowIdenticalStats] = useState(false);
  const stanceColumn = useDesktopStore((state) => state.stanceColumn);
  const setStanceColumn = useDesktopStore((state) => state.setStanceColumn);
  const chooseStanceColumn = (key: string) => {
    const move = stanceMoveFromKey(key);
    setStanceColumn(move);
    // Hiding the column returns a stance sort to rank order.
    if (!move) setSort((current) => current.key === "stance" ? { key: "rank", reverse: false } : current);
  };
  const [horizontalScroll, setHorizontalScroll] = useState({ overflow: false, left: false, right: false });
  const resultBoard = useRef<HTMLDivElement>(null);
  const aowSupported = aowModelSupported(catalog?.dataManifest);
  const rankedRows = useMemo(
    () => sortRanked(rows, sort.key, sort.reverse, objective, aowSupported, stanceColumn ?? undefined),
    [aowSupported, objective, rows, sort.key, sort.reverse, stanceColumn],
  );
  const movements = useMemo(
    () => rankMovements(rows, rankBaseline, objective, aowSupported),
    [aowSupported, objective, rankBaseline, rows],
  );
  const sortBy = (key: RankSortKey) => setSort((current) => ({ key, reverse: current.key === key ? !current.reverse : false }));
  const ariaSort = (key: RankSortKey) => sort.key !== key ? undefined
    : (key === "rank") !== sort.reverse ? "ascending" as const : "descending" as const;
  // A column that would read "Unavailable" on every row says so once, in the header, instead.
  // In AoW Sequence mode the objective column already shows the full sequence damage.
  const hideDuplicateSkillColumn = objective === "aow_full_sequence";
  const skillColumn = !hideDuplicateSkillColumn && (rows.length === 0 || rows.some((row) => hasAowDamage(row, aowSupported)));
  const isFirstRun = rows.length === 0 && !searched && !isSearching;
  const allRowsShareStats = rows.length > 1 && rows.every((r) =>
    r.stats.strStat === rows[0].stats.strStat
    && r.stats.dex === rows[0].stats.dex
    && r.stats.intStat === rows[0].stats.intStat
    && r.stats.fai === rows[0].stats.fai
    && r.stats.arc === rows[0].stats.arc);
  const sharedStats = allRowsShareStats && rows.length > 1 ? rows[0].stats : null;
  const hideStatColumns = sharedStats !== null && !showIdenticalStats;
  const suppressNewBadges = Boolean(rankBaseline && rankBaseline.objective !== objective);
  const gridClass = [
    objective !== "max_ar" ? "with-score" : "",
    skillColumn ? "" : "no-skill",
    stanceColumn ? "with-stance" : "",
    hideStatColumns ? "compact-stats" : "",
  ].filter(Boolean).join(" ");
  const { separateUpgradeCaps, scadutreeScaling: scadutreeAvailable, extendedScalingGrades } = catalog.dataManifest.rules;
  const fixedStats = usesFixedStats(catalog, request.className);
  const currentLevel = derivedLevel(catalog, request);
  const firstRunContext = `${fixedStats ? "Custom stats" : classLabel(catalog, request.className)} · ${fixedStats ? `Total ${currentLevel}` : `Lv ${currentLevel}`} · ${objectiveLabel(objective)} · ${separateUpgradeCaps ? `${request.exactUpgrade ? "Exact" : "Up to"} +${request.standardMaxUpgrade}/+${request.somberMaxUpgrade}` : `${request.exactUpgrade ? "Exact" : "Up to"} +${request.standardMaxUpgrade}`}`;
  const sortButtonText = sort.key === "rank"
    ? rows.length > 1
      ? sort.reverse ? `Rank #${rows.length} → #1` : `Rank #1 → #${rows.length}`
      : sort.reverse ? "Lowest first" : "Best first"
    : sort.reverse ? "Lowest first" : "Highest first";
  const sortButtonLabel = sort.key === "rank"
    ? `${sortButtonText} · ${sort.reverse ? "Show best rank first" : "Show lowest rank first"}`
    : `${sortButtonText} · ${sort.reverse ? "Show highest first" : "Show lowest first"}`;
  const lockReason = workspaceLockReason({
    classBudget: catalog.dataManifest.capabilities.classBudget,
    customStats: request.className === CUSTOM_STATS_CLASS,
    hasSelection: liveSelected !== null,
    resultsStale,
  });

  // Any input or profile change cancels an export; exportCsv cancels it on leaving Rankings.
  useEffect(() => () => exportController.current?.abort(), [catalog, request, lockedStatMode, searchGeneration]);

  // The board's scroll position and height as of its last scroll or resize, read without layout.
  const view = useRef({ top: 0, height: 0 });
  useEffect(() => {
    const board = resultBoard.current;
    if (!board) return;
    const update = () => {
      view.current = { top: board.scrollTop, height: board.clientHeight };
      const max = Math.max(0, board.scrollWidth - board.clientWidth);
      const next = {
        overflow: max > 1,
        left: board.scrollLeft > 1,
        right: board.scrollLeft < max - 1,
      };
      setHorizontalScroll((previous) => previous.overflow === next.overflow
        && previous.left === next.left && previous.right === next.right ? previous : next);
    };
    // The observer's first callback measures after layout. Measuring here would force a full
    // layout of the board inside the click that reveals it.
    board.addEventListener("scroll", update, { passive: true });
    const observer = new ResizeObserver(update);
    observer.observe(board);
    return () => {
      board.removeEventListener("scroll", update);
      observer.disconnect();
    };
  }, [rows.length]);

  const selectedKey = rowFingerprint(selected);
  const pinnedKeys = useMemo(() => new Set(compareBench.map(rowFingerprint)), [compareBench]);
  // One tab stop for the whole grid: the selected row, or the first row before any selection.
  const tabStopKey = rows.some((row) => rowFingerprint(row) === selectedKey) ? selectedKey : rowFingerprint(rows[0] ?? null);

  const rowsContainer = useRef<HTMLDivElement>(null);
  // Rows stay in rank order in the DOM and a sort sets their flex order, so only the rows' own
  // styles and positions update (1.6 ms for 50 rows); reading-flow gives keyboard and screen
  // readers the order shown. Moving the row nodes restyled and laid out all of them (~15 ms), and
  // rendering each place's row into it rewrote every row's contents (8 ms).
  useLayoutEffect(() => {
    const rowElements = rowsContainer.current?.children;
    rankedRows.forEach(({ rank }, place) => {
      const row = rowElements?.[rank];
      if (row instanceof HTMLElement) row.style.order = String(place);
    });
  }, [rankedRows]);

  // Rows well outside the board's view rest (styles.css) while Rankings is hidden, while the
  // window is resized and as new results land, so a return, a width step or a landing renders
  // only the rows near the view instead of all 50; the others wake a few per frame afterwards.
  const nearRows = useRef(new Set<Element>());
  const wakeFrame = useRef(0);
  const resizing = useRef(0);

  // A sort or an updated search re-forges the ranking. Results that land while another
  // workspace is shown re-forge when the board is shown again.
  const laidOut = useRef({ rows, rankedRows });
  useLayoutEffect(() => {
    const container = rowsContainer.current;
    if (!shown) return;
    const previous = laidOut.current;
    laidOut.current = { rows, rankedRows };
    if (!container || previous.rankedRows === rankedRows) return;
    const freshResults = previous.rows !== rows;
    if (freshResults) {
      // Rows keep their places' heights when the count holds; otherwise the view's height
      // bounds how many rows can reach it.
      restRows(container, nearRows.current.size && previous.rows.length === rows.length
        ? rowsAtSamePlaces(container, nearRows.current, previous.rankedRows, rankedRows)
        : rowsWithinView(container, rankedRows, view.current));
      // Waking starts in the frame after the one that draws the results; a resize in
      // progress wakes them when it settles.
      if (!resizing.current) {
        cancelAnimationFrame(wakeFrame.current);
        wakeFrame.current = requestAnimationFrame(() => { wakeFrame.current = requestAnimationFrame(() => wakeRows(container, wakeFrame)); });
      }
    }
    settleRanking(container, freshResults, resultBoard.current);
  }, [rankedRows, rows, shown]);

  // Hidden workspaces lose their display and replay the stage entrance in CSS when shown; this
  // one is only skipped while hidden (styles.css), so it replays the entrance itself.
  const panel = useRef<HTMLElement>(null);
  const wasShown = useRef(shown);
  useLayoutEffect(() => {
    if (shown && !wasShown.current && !reducedMotion()) {
      panel.current?.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 140, easing: EASE_OUT });
    }
    const container = rowsContainer.current;
    if (container && shown !== wasShown.current) {
      cancelAnimationFrame(wakeFrame.current);
      if (!shown) restRows(container, nearRows.current);
      // Waking starts in the frame after the one that shows the board.
      else wakeFrame.current = requestAnimationFrame(() => { wakeFrame.current = requestAnimationFrame(() => wakeRows(container, wakeFrame)); });
    }
    wasShown.current = shown;
  }, [shown]);

  useEffect(() => {
    const board = resultBoard.current;
    const container = rowsContainer.current;
    if (!board || !container) return;
    const near = nearRows.current;
    near.clear();
    const offstage = () => panel.current?.hasAttribute("data-offstage") ?? true;
    const observer = new IntersectionObserver((entries) => {
      // A hidden board reports every row out of view, so it keeps the rows it last showed.
      if (offstage()) return;
      for (const { target, isIntersecting } of entries) {
        if (!isIntersecting) {
          near.delete(target);
        } else {
          near.add(target);
          target.removeAttribute("data-resting");
        }
      }
    }, { root: board, rootMargin: "96px 0px" });
    for (const row of container.children) observer.observe(row);
    const onResize = () => {
      if (offstage()) return;
      if (!resizing.current) {
        cancelAnimationFrame(wakeFrame.current);
        restRows(container, near);
      }
      clearTimeout(resizing.current);
      resizing.current = window.setTimeout(() => {
        resizing.current = 0;
        wakeRows(container, wakeFrame);
      }, 150);
    };
    window.addEventListener("resize", onResize);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", onResize);
    };
  }, [rows.length]);
  // A pending wake outlives a change in the row count, which new results can bring.
  useEffect(() => () => {
    clearTimeout(resizing.current);
    cancelAnimationFrame(wakeFrame.current);
  }, []);

  async function exportCsv(requestedRows: number) {
    if (useDesktopStore.getState().isSearching || useDesktopStore.getState().isExporting) return;
    const controller = new AbortController();
    const isCurrent = () => {
      const current = useDesktopStore.getState();
      return !controller.signal.aborted && current.searchGeneration === searchGeneration
        && current.activeWorkspace === "rankings";
    };
    // Watches the urgent store: the deferred `shown` can miss a visit elsewhere within one render.
    const stop = useDesktopStore.subscribe(() => { if (!isCurrent()) controller.abort(); });
    exportController.current = controller;
    setExporting(true);
    setExportProgress(null);
    setError(null);
    try {
      const exportRequest = {
        ...buildOptimizeRequest(catalog, request, lockedStatMode),
        topK: requestedRows,
      };
      const signature = JSON.stringify([catalog.dataManifest, exportRequest]);
      let exportRows: SolvedBuildDto[];
      if (!resultsStale && requestedRows <= liveRows.length) {
        exportRows = liveRows.slice(0, requestedRows);
      } else if (exportCache.current?.signature === signature) {
        exportRows = exportCache.current.rows;
      } else {
        exportRows = await runSearchRequestForRows(exportRequest, controller.signal, setExportProgress);
        if (!isCurrent()) return;
        exportCache.current = { signature, rows: exportRows };
      }
      if (!isCurrent()) return;
      downloadText(rankingsCsvFilename(request.profileId), rankingsToCsv(exportRows, {
        profileId: request.profileId,
        appVersion: packageInfo.version,
        schemaVersion: String(catalog.dataManifest.schemaVersion),
        datasetVersion: catalog.dataManifest.datasetVersion,
        modelVersion: catalog.dataManifest.modelVersion,
        objective: request.objective,
        assumptions: [
          request.twoHanding ? "two-handed" : "one-handed",
          scadutreeAvailable
            ? request.dlcScaling ? `Scadutree ${request.scadutreeLevel}` : "no DLC attack scaling"
            : "Scadutree scaling unavailable for this profile",
          "raw values; enemy defense and negation not applied",
          ...(request.objective === "max_ar_plus_bleed"
            ? ["status resistance growth and proc damage excluded"]
            : []),
          ...(request.objective === "aow_first_hit" || request.objective === "aow_full_sequence"
            ? ["stamina is reported but not optimized; unsupported effects remain warnings"]
            : []),
          "temporary buff stacking not universal",
        ].join("; "),
        separateUpgradeCaps,
        aowModelSupported: aowSupported,
        extendedScalingGrades,
      }), "text/csv;charset=utf-8");
      pushNotice({
        scope: "rankings",
        tone: "success",
        message: `Exported ${exportRows.length} ranked rows to your Downloads folder.`,
      });
    } catch (error) {
      if (!controller.signal.aborted) setError(errorMessage(error));
    } finally {
      stop();
      if (exportController.current === controller) setExporting(false);
    }
  }

  async function runStarterExample() {
    const { weaponName, affinity, upgrade } = STARTER_EXAMPLE;
    patchRequest({
      ...request,
      weaponTypeKey: null,
      weaponName,
      affinity,
      aowName: null,
      somberFilter: "all",
      filters: { version: 1, entries: [] },
      ...upgradeCapPatch(separateUpgradeCaps, false, upgrade),
      exactUpgrade: true,
      objective: "max_ar",
      requirements: undefined,
    });
    const completed = await runSearchFromStore();
    if (completed && useDesktopStore.getState().rows.length === 0) {
      pushNotice({ scope: "rankings", tone: "warning", message: `No legal ${weaponName} +${upgrade} build fits your retained character constraints. Review your stat locks, floors, and available level budget, then search again.` });
    }
  }
  // Clears what narrows the weapon pool (saved profile filters stay) and searches again.
  function resetFiltersAndSearch() {
    patchRequest(resetWeaponFiltersPatch(useDesktopStore.getState().request));
    void runSearchFromStore();
  }
  // Offered only where the profile's data has the example's weapon and affinity.
  const starterExample = catalog.weaponNames.includes(STARTER_EXAMPLE.weaponName) && catalog.affinityNames.includes(STARTER_EXAMPLE.affinity)
    ? () => void runStarterExample() : null;

  function scrollResults(direction: -1 | 1) {
    resultBoard.current?.scrollBy({
      left: direction * 360,
      behavior: reducedMotion() ? "auto" : "smooth",
    });
  }

  return (
    <section className="workspace-panel rankings-panel" ref={panel} data-offstage={shown ? undefined : ""}>
      <div className="workspace-header">
        <div>
          <div className="workspace-title-row">
            <h1 className="rankings-title-heading">Rankings</h1>
            {isFirstRun ? null : (
              <Popover
                label="Column guide"
                trigger={<><Info size={13} aria-hidden="true" />Column guide</>}
                triggerLabel="Column guide"
                triggerClassName="help-trigger"
                panelClassName="editor-panel column-guide-panel"
              >
                <dl className="editor-body column-guide">
                  {COLUMN_GUIDE.map(([key, term, definition]) => (
                    <div key={key}><dt>{term}</dt><dd id={guideId(key)}>{definition}</dd></div>
                  ))}
                </dl>
              </Popover>
            )}
          </div>
          {rows.length ? (
            <div className="rankings-meta-line">
              <span>{rows.length} ranked rows</span>
              {rowsSetups !== null && !resultsStale ? (
                <small className="rows-scored-meta">{rowsSetups.toLocaleString()} scored</small>
              ) : null}
            </div>
          ) : null}
          {isSearching ? <small id="export-search-hint">Export CSV is available when the search finishes.</small> : null}
          {!hideDuplicateSkillColumn && !skillColumn ? <small>Skill damage isn't modeled for these results.</small> : null}
          {lockReason ? <small className="workspace-lock-reason" id={WORKSPACE_LOCK_REASON_ID}>{lockReason}</small> : null}
        </div>
        {isFirstRun ? null : <div className="result-scroll-actions">
          <label className="stance-column-picker rankings-desktop-utility">
            Stance column
            <select
              value={stanceColumn ? stanceMoveKey(stanceColumn) : ""}
              aria-describedby={guideId("stance")}
              onChange={(event) => chooseStanceColumn(event.target.value)}
            >
              <option value="">Hidden</option>
              {STANCE_MOVE_OPTIONS.map((option) => (
                <option key={stanceMoveKey(option)} value={stanceMoveKey(option)}>{option.label}</option>
              ))}
            </select>
          </label>
          <button
            type="button"
            className="reverse-order-button"
            title="Reverse the current order; click again to restore it"
            aria-label={sortButtonLabel}
            aria-pressed={sort.reverse}
            onClick={() => setSort((current) => ({ ...current, reverse: !current.reverse }))}
          >
            <ArrowDownUp size={15} aria-hidden="true" />
            <span>{sortButtonText}</span>
          </button>
          <Popover
            label="Ranking display and export options"
            trigger={<MoreHorizontal size={16} aria-hidden="true" />}
            triggerLabel="Ranking display and export options"
            triggerClassName="mobile-rankings-more-trigger"
            panelClassName="editor-panel mobile-rankings-more-panel"
            onOpenChange={setMobileMoreOpen}
          >
            {(close) => mobileMoreOpen ? (
              <div className="editor-body mobile-rankings-more-body">
                <label className="stance-column-picker">
                  Stance column
                  <select
                    value={stanceColumn ? stanceMoveKey(stanceColumn) : ""}
                    aria-describedby={guideId("stance")}
                    onChange={(event) => chooseStanceColumn(event.target.value)}
                  >
                    <option value="">Hidden</option>
                    {STANCE_MOVE_OPTIONS.map((option) => (
                      <option key={stanceMoveKey(option)} value={stanceMoveKey(option)}>{option.label}</option>
                    ))}
                  </select>
                </label>
                {isExporting ? (
                  <button
                    className="export-csv-button"
                    type="button"
                    onClick={() => { close(); exportController.current?.abort(); }}
                  >
                    <Download size={16} aria-hidden="true" /><span>Cancel export</span>
                  </button>
                ) : (
                  <div className="mobile-export-section">
                    <strong id={mobileExportTitleId}>Export CSV</strong>
                    <div className="export-choices" role="group" aria-labelledby={mobileExportTitleId}>
                      {[25, 100, 500, 2000].map((limit) => (
                        <button
                          type="button"
                          key={limit}
                          disabled={isSearching}
                          onClick={() => { close(); void exportCsv(limit); }}
                        >
                          {limit === 2000 ? "2,000 rows (max)" : `${limit} rows`}
                        </button>
                      ))}
                    </div>
                    <p className="editor-note">
                      {isSearching
                        ? "Export CSV is available when the search finishes."
                        : "Rows beyond the current results are ranked again for the file, which lists every assumption."}
                    </p>
                  </div>
                )}
              </div>
            ) : null}
          </Popover>
          {horizontalScroll.overflow ? (
            <>
              <button type="button" title="Show columns hidden to the left" disabled={!horizontalScroll.left} onClick={() => scrollResults(-1)}>
                <ChevronLeft size={16} /><span className="sr-only">Show columns hidden to the left</span>
              </button>
              <button type="button" title="Show columns hidden to the right" disabled={!horizontalScroll.right} onClick={() => scrollResults(1)}>
                <ChevronRight size={16} /><span className="sr-only">Show columns hidden to the right</span>
              </button>
            </>
          ) : null}
          {isExporting ? (
            <button className="export-csv-button rankings-desktop-utility" type="button" onClick={() => exportController.current?.abort()}>
              <Download size={16} aria-hidden="true" /><span>Cancel export</span>
            </button>
          ) : (
            <Popover
              label="Export CSV"
              trigger={<><Download size={16} aria-hidden="true" /><span>Export CSV</span></>}
              triggerLabel="Export CSV"
              triggerClassName="export-csv-button rankings-desktop-utility"
              panelClassName="editor-panel export-panel"
              triggerDescribedBy={isSearching ? "export-search-hint" : undefined}
              disabled={isSearching}
            >
              {(close) => (
                <div className="editor-body">
                  <strong id="export-choices-title">Rows to export</strong>
                  <div className="export-choices" role="group" aria-labelledby="export-choices-title">
                    {[25, 100, 500, 2000].map((limit) => (
                      <button type="button" key={limit} onClick={() => { close(); void exportCsv(limit); }}>
                        {limit === 2000 ? "2,000 rows (max)" : `${limit} rows`}
                      </button>
                    ))}
                  </div>
                  <p className="editor-note">Rows beyond the current results are ranked again for the file, which lists every assumption.</p>
                </div>
              )}
            </Popover>
          )}
        </div>}
      </div>
      {isExporting ? <div className="estimate-strip" role="status">
        <span>Exporting CSV</span>
        <strong>{exportProgress ? `${exportProgress.checked.toLocaleString()} / ${exportProgress.total.toLocaleString()}` : "Preparing search…"}</strong>
        <small id="export-busy-hint">Locking stats and the updated search are available when the CSV export finishes.</small>
      </div> : null}
      {resultsStale && rows.length > 0 ? (
        <div className="stale-results-banner" id="stale-results-message" role="status">
          <div>
            <strong>Inputs changed</strong>
            <span>These rankings are retained from the previous query until the updated search finishes.</span>
          </div>
          <button type="button" onClick={() => void runSearchFromStore()} disabled={isSearching || isExporting} aria-describedby={isExporting ? "export-busy-hint" : undefined}>
            <RefreshCcw size={14} />{isSearching ? "Updating…" : "Run updated search"}
          </button>
        </div>
      ) : null}
      {sharedStats ? (
        <div className="shared-stats-banner" role="region" aria-label="Shared combat stats">
          <span className="shared-stats-copy">
            <strong>Shared stats</strong>
            <span>{`STR ${sharedStats.strStat} · DEX ${sharedStats.dex} · INT ${sharedStats.intStat} · FAI ${sharedStats.fai} · ARC ${sharedStats.arc}`}</span>
          </span>
          <button
            type="button"
            className="shared-stats-toggle"
            aria-expanded={showIdenticalStats}
            onClick={() => setShowIdenticalStats((current) => !current)}
          >
            {showIdenticalStats ? "Hide identical stats" : "Show stat columns"}
          </button>
        </div>
      ) : null}
      <div
        ref={resultBoard}
        className="result-board"
        role="grid"
        data-same-stats={allRowsShareStats ? "true" : undefined}
        aria-label={resultsStale ? "Ranked builds from the previous query" : "Ranked builds"}
        aria-describedby={resultsStale ? "stale-results-message" : undefined}
      >
        {isFirstRun ? null : <div className={`result-head ${gridClass}`} role="row">
          <span role="columnheader" aria-sort={ariaSort("rank")}>
            <SortButton label="Rank" direction={ariaSort("rank")} onClick={() => sortBy("rank")}>#</SortButton>
          </span>
          <span role="columnheader" title="Weapon, affinity, skill, and reinforcement level" aria-describedby={guideId("loadout")}>Loadout</span>
          <span role="columnheader" className="token-column-head" title="Attribute scaling grade at this reinforcement level" aria-describedby={guideId("scaling")}>
            Scaling<StatKeys />
          </span>
          {hideStatColumns ? null : (
            <span role="columnheader" className="token-column-head stats-group-start" title="Combat stats of this build" aria-describedby={guideId("stats")}>
              Stats<StatKeys />
            </span>
          )}
          <span role="columnheader" className={objective === "max_ar" ? "is-active-objective" : undefined} aria-sort={ariaSort("ar")} title="Raw attack rating before enemy defense and negation">
            <SortButton direction={ariaSort("ar")} describedBy={guideId("ar")} onClick={() => sortBy("ar")}>AR</SortButton>
          </span>
          {skillColumn ? (
            <span role="columnheader" aria-sort={ariaSort("skill")} title="Raw skill damage for the full route, and its first damaging hit">
              <SortButton direction={ariaSort("skill")} describedBy={guideId("skill")} onClick={() => sortBy("skill")}>Skill damage</SortButton>
            </span>
          ) : null}
          {stanceColumn ? (
            <span role="columnheader" aria-sort={ariaSort("stance")} title={`Listed stance damage of ${stanceMoveLabel(stanceColumn.stanceMove, stanceColumn.twoHanded)}`}>
              <SortButton direction={ariaSort("stance")} describedBy={guideId("stance")} onClick={() => sortBy("stance")}>
                {/* The move shows in the Stance column picker above; the header names it to screen readers. */}
                Stance<span className="sr-only"> {stanceMoveLabel(stanceColumn.stanceMove, stanceColumn.twoHanded)}</span>
              </SortButton>
            </span>
          ) : null}
          {objective !== "max_ar" ? (
            <span role="columnheader" className="is-active-objective" aria-sort={ariaSort("score")} title="Value used by the active ranking objective">
              <SortButton direction={ariaSort("score")} describedBy={guideId("score")} onClick={() => sortBy("score")}>{objectiveLabel(objective)}</SortButton>
            </span>
          ) : null}
          <span role="columnheader" title="Pin for comparison (P) or lock stats to this result (L)" aria-describedby={`${guideId("pin")} ${guideId("lock")}`}>
            <span className="sr-only">Actions</span>
          </span>
        </div>}
        {rows.length === 0 ? (
          // A grid may only own rows, so the empty state sits in one full-width cell.
          <div role="row">
            <div role="gridcell">
              {isSearching ? (
                <div className="forging-state" role="status">
                  <span>Ranking every legal setup…</span>
                  <SkeletonRows count={8} />
                </div>
              ) : (
                searched
                  ? <NoMatchRows constraints={activeConstraints(request, lockedStatMode, usesFixedStats(catalog, request.className))}
                    onResetFilters={weaponFiltersActive(request) ? resetFiltersAndSearch : null}
                    onExample={starterExample} busy={isExporting} classBudget={!usesFixedStats(catalog, request.className)} />
                  : <EmptyRows contextSummary={firstRunContext} onExample={starterExample} busy={isExporting} classBudget={!fixedStats} />
              )}
            </div>
          </div>
        ) : null}
        <div className="result-rows" role="rowgroup" ref={rowsContainer} data-searching={isSearching || rows !== liveRows || undefined}>
        {rows.map((row, rank) => {
          const key = rowFingerprint(row);
          return (
            <ResultRow
              // Keyed by place: new results update the rows already on screen instead of
              // rebuilding all 50 (~3,200 elements) and leaving the old ones as garbage.
              key={rank}
              index={rank}
              row={row}
              movement={movements?.[rank] ?? null}
              suppressNewBadges={suppressNewBadges}
              active={selectedKey === key}
              tabStop={tabStopKey === key}
              objective={objective}
              gridClass={gridClass}
              skillColumn={skillColumn}
              hideStatColumns={hideStatColumns}
              stanceColumn={stanceColumn}
              lockDisabled={isExporting}
              aowModelSupported={aowSupported}
              extendedScalingGrades={extendedScalingGrades}
              separateUpgradeCaps={separateUpgradeCaps}
              onSelect={handleSelectRow}
              onLock={lockRowAndSearch}
              pinned={pinnedKeys.has(key)}
              onPin={toggleCompareBench}
            />
          );
        })}
        </div>
      </div>
    </section>
  );
}

// The direction mark is aria-hidden so the column keeps its name; aria-sort carries the order.
function SortButton({ label, direction, describedBy, onClick, children }: {
  label?: string;
  direction: "ascending" | "descending" | undefined;
  describedBy?: string;
  onClick: () => void;
  children: ReactNode;
}) {
  const Arrow = direction === "ascending" ? ArrowUp : ArrowDown;
  return (
    <button type="button" className={`sort-header${direction ? " active" : ""}`} aria-label={label} aria-describedby={describedBy} onClick={onClick}>
      {children}
      {direction ? <Arrow size={11} aria-hidden="true" /> : null}
    </button>
  );
}

function movementText(movement: RankMovement | null): string {
  if (!movement) return "";
  if (movement.places === null) return "new since the previous search";
  if (movement.places === 0) return "";
  return `${movement.places > 0 ? "up" : "down"} ${Math.abs(movement.places)} since the previous search`;
}

function MetricDelta({ movement, objective }: { movement: RankMovement | null; objective: ObjectiveId }) {
  const delta = movement?.metricDelta ?? null;
  if (delta === null || Math.abs(delta) < 0.05) return null;
  return (
    <small className={`metric-delta ${delta > 0 ? "up" : "down"}`} title={`${objectiveLabel(objective)} ${delta > 0 ? "+" : ""}${fixed1(delta)} since the previous search`}>
      {delta > 0 ? "+" : ""}{fixed1(delta)}
    </small>
  );
}

// Rests every row outside `near` except one holding focus. Without a row in view yet, none rest.
function restRows(container: HTMLElement, near: Set<Element>) {
  if (!near.size) return;
  for (const row of container.children) {
    if (!near.has(row) && !row.contains(document.activeElement)) row.setAttribute("data-resting", "");
  }
}

// The rows a new ranking shows at the places the `near` rows hold now: under a sort, new
// results can reorder which row is drawn there.
function rowsAtSamePlaces(container: HTMLElement, near: Set<Element>, previous: RankedEntry[], next: RankedEntry[]) {
  const rows = [...container.children];
  const placeOf: number[] = [];
  previous.forEach(({ rank }, place) => { placeOf[rank] = place; });
  const shownThere = new Set<Element>();
  for (const row of near) {
    const entry = next[placeOf[rows.indexOf(row)]];
    if (entry) shownThere.add(rows[entry.rank]);
  }
  return shownThere;
}

// The first rows shown, as many as could reach the view and the observer's margin: no row is
// shorter than 48 px (styles.css). Without a measured view, none.
function rowsWithinView(container: HTMLElement, order: RankedEntry[], view: { top: number; height: number }) {
  const rows = [...container.children];
  const count = view.height ? Math.ceil((view.top + view.height + 96) / 48) : 0;
  return new Set(order.slice(0, count).map(({ rank }) => rows[rank]));
}

// Wakes resting rows twelve per frame; a hidden board keeps them resting until it is shown.
function wakeRows(container: HTMLElement, frame: { current: number }) {
  frame.current = 0;
  if (container.closest("[data-offstage]")) return;
  const resting = [...container.querySelectorAll("[data-resting]")];
  resting.slice(0, 12).forEach((row) => row.removeAttribute("data-resting"));
  if (resting.length > 12) frame.current = requestAnimationFrame(() => wakeRows(container, frame));
}

// Arrow keys move between rows like a grid, in the order shown; Enter and Space still select.
function moveRowFocus(row: HTMLElement, key: string) {
  const order = (element: HTMLElement) => Number(element.style.order);
  const rows = [...(row.parentElement?.querySelectorAll<HTMLElement>(".result-row") ?? [])]
    .sort((a, b) => order(a) - order(b));
  const index = rows.indexOf(row);
  const target = key === "Home" ? rows[0] : key === "End" ? rows.at(-1) : rows[index + (key === "ArrowDown" ? 1 : -1)];
  target?.focus();
}

// Memoised with row-taking handlers, so a selection, sort or query edit re-renders only the
// rows whose own props changed.
const ResultRow = memo(function ResultRow({
  row,
  index,
  movement,
  suppressNewBadges,
  active,
  tabStop,
  objective,
  gridClass,
  skillColumn,
  hideStatColumns,
  stanceColumn,
  lockDisabled,
  aowModelSupported,
  extendedScalingGrades,
  separateUpgradeCaps,
  onSelect,
  onLock,
  pinned,
  onPin,
}: {
  row: SolvedBuildDto;
  index: number;
  movement: RankMovement | null;
  suppressNewBadges: boolean;
  active: boolean;
  tabStop: boolean;
  objective: Parameters<typeof metricForObjective>[1];
  gridClass: string;
  skillColumn: boolean;
  hideStatColumns: boolean;
  stanceColumn: StanceMoveChoice | null;
  aowModelSupported: boolean;
  extendedScalingGrades: boolean;
  /** One shared upgrade path (Convergence) gives Somber no meaning. */
  separateUpgradeCaps: boolean;
  onSelect: (row: SolvedBuildDto) => void;
  onLock: (row: SolvedBuildDto) => Promise<unknown>;
  lockDisabled: boolean;
  pinned: boolean;
  onPin: (row: SolvedBuildDto) => void;
}) {
  const aowAvailable = hasAowDamage(row, aowModelSupported);
  const metric = metricForObjective(row, objective, aowModelSupported);
  const stance = stanceColumn ? stanceValue(row, stanceColumn.stanceMove, stanceColumn.twoHanded) : null;
  const showMove = Boolean(movement && movement.places !== 0 && !(suppressNewBadges && movement.places === null));
  const useFixedDecimal1 = objective === "aow_full_sequence" || objective === "aow_first_hit";
  const formatObjectiveMetric = (value: number) => useFixedDecimal1 ? metricDecimal1(value) : metricNumber(value);
  // The name carries the ranked number, so arrowing through rows reads the answer itself.
  const metricName = `${objective === "max_ar" ? "AR" : objectiveLabel(objective)} ${metric === null ? "unavailable" : fixed1(metric)}`;
  return (
    <div
      className={`result-row ${gridClass} ${active ? "active" : ""}`}
      data-rank={index + 1}
      role="row"
      aria-selected={active}
      aria-label={`Select ${row.weaponName}, ${row.affinity}, rank ${index + 1}, ${metricName}${showMove && movementText(movement) ? `, ${movementText(movement)}` : ""}`}
      aria-keyshortcuts="P L"
      tabIndex={tabStop ? 0 : -1}
      onClick={() => onSelect(row)}
      onKeyDown={(event) => {
        if (event.target !== event.currentTarget) {
          return;
        }
        const key = event.key.toLowerCase();
        const plain = !event.ctrlKey && !event.metaKey && !event.altKey;
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          onSelect(row);
        } else if (event.key === "ArrowDown" || event.key === "ArrowUp" || event.key === "Home" || event.key === "End") {
          event.preventDefault();
          moveRowFocus(event.currentTarget, event.key);
        } else if (plain && key === "p") {
          event.preventDefault();
          onPin(row);
        } else if (plain && key === "l" && !lockDisabled) {
          event.preventDefault();
          void onLock(row);
        }
      }}
    >
      <span role="gridcell" className="rank-cell">
        {index + 1}
        {showMove && movement ? (
          <small className={`rank-move ${movement.places === null ? "new" : movement.places > 0 ? "up" : "down"}`} title={movementText(movement)}>
            {movement.places === null ? "New" : <>{movement.places > 0 ? <ArrowUp size={10} aria-hidden="true" /> : <ArrowDown size={10} aria-hidden="true" />}{Math.abs(movement.places)}</>}
          </small>
        ) : null}
      </span>
      <span role="gridcell" className="weapon-cell">
        <span className="weapon-line">
          <strong>{row.weaponName}</strong>
          {separateUpgradeCaps && row.isSomber ? <span className="loadout-tag">Somber</span> : null}
        </span>
        <small className="loadout-line">
          <span className="loadout-affinity">{row.affinity}</span>
          <span className="loadout-skill">{row.aowName ?? "No skill"}</span>
          <span className="loadout-upgrade">+{row.upgrade}</span>
        </small>
        <span className="mobile-row-metric" aria-hidden="true">
          <b>{metric === null ? "—" : metricNumber(metric)}</b>
          <small>{objective === "max_ar" ? "AR" : objective === "aow_full_sequence" ? "AoW" : objective === "aow_first_hit" ? "1st hit" : "Score"}</small>
        </span>
        <span className="mobile-row-chevron" aria-hidden="true">›</span>
      </span>
      <span role="gridcell" className="scaling-cell">
        <ScalingTokens scaling={row.effectiveScaling} extended={extendedScalingGrades} labels={false} />
      </span>
      {hideStatColumns ? null : (
        <span role="gridcell" className="stats-cell stats-group-start">
          <StatTokens row={row} />
        </span>
      )}
      <span role="gridcell" className={`result-metric-cell ar-cell${objective === "max_ar" ? " is-active-objective" : ""}`}>
        <strong>{metricNumber(row.ar.total)}</strong>
        {objective === "max_ar" ? <MetricDelta movement={movement} objective={objective} /> : null}
      </span>
      {skillColumn ? (
        <span role="gridcell" className="result-metric-cell skill-cell" title={aowAvailable ? undefined : "Skill damage isn't modeled for this loadout."}>
          {aowAvailable
            ? <><strong>{metricNumber(row.aowFullSequenceDamage)}</strong><small>1st hit {metricNumber(row.aowFirstHitDamage)}</small></>
            : <span className="result-unavailable">Unavailable</span>}
        </span>
      ) : null}
      {stanceColumn ? (
        <span role="gridcell" className="result-metric-cell stance-cell">
          {stance === null
            ? <span className="result-unavailable">None<span className="sr-only"> listed</span></span>
            : <strong>{formatStance(stance)}</strong>}
        </span>
      ) : null}
      {objective !== "max_ar" ? (
        <span role="gridcell" className="objective-score is-active-objective">
          <strong>{metric === null ? "Unavailable" : formatObjectiveMetric(metric)}</strong>
          {objective === "aow_full_sequence" && aowAvailable ? (
            <small className="objective-submetric">1st hit {metricNumber(row.aowFirstHitDamage)}</small>
          ) : null}
          <MetricDelta movement={movement} objective={objective} />
        </span>
      ) : null}
      {/* Row actions sit outside the tab order: the focused row's P and L reach them, so 25
          rows are 25 tab stops, not 75. They stay clickable and readable. */}
      <span role="gridcell" className="rank-actions-cell">
        <button
          className="inline-lock"
          type="button"
          tabIndex={-1}
          aria-pressed={pinned}
          aria-keyshortcuts="P"
          aria-label={`${pinned ? "Unpin" : "Compare"} ${row.weaponName}, ${row.affinity}, rank ${index + 1}`}
          title={pinned ? "Unpin from comparison (P)" : "Pin for comparison (P)"}
          onClick={(event) => {
            event.stopPropagation();
            onPin(row);
          }}
        >
          <Pin size={15} aria-hidden="true" />
        </button>
        <button
          className="inline-lock"
          type="button"
          tabIndex={-1}
          aria-keyshortcuts="L"
          aria-label={`Lock stats to ${row.weaponName}, ${row.affinity}, rank ${index + 1}`}
          title={lockDisabled ? "Available when the CSV export finishes" : "Lock stats to this result (L)"}
          aria-describedby={lockDisabled ? "export-busy-hint" : undefined}
          disabled={lockDisabled}
          onClick={(event) => {
            event.stopPropagation();
            void onLock(row);
          }}
        >
          <LockKeyhole size={15} aria-hidden="true" />
        </button>
      </span>
    </div>
  );
});

/** Column keys shown once in the header so rows can carry bare values. */
function StatKeys() {
  return (
    <span className="token-keys" aria-hidden="true">
      {COMBAT_STAT_LABELS.map((key) => <span key={key}>{key}</span>)}
    </span>
  );
}

// What the current query restricts, named so a search that found nothing says what to relax.
function activeConstraints(request: OptimizeRequestDto, lockedStatMode: boolean, fixedStats: boolean): string[] {
  const filters = request.filters.entries;
  return [
    request.weaponName ? `the ${request.weaponName} weapon` : null,
    request.affinity ? `the ${request.affinity} affinity` : null,
    request.aowName ? `the ${request.aowName} skill` : null,
    request.weaponTypeKey || filters.some((entry) => entry.dimension === "weapon_type") ? "the weapon type" : null,
    filters.some((entry) => entry.dimension === "affinity") ? "the affinity filter" : null,
    filters.some((entry) => entry.dimension === "coverage") ? "the saved profile filters" : null,
    request.somberFilter !== "all" ? "the reinforcement filter" : null,
    request.exactUpgrade ? "the exact upgrade level" : null,
    fixedStats ? "the entered combat stats" : lockedStatMode && hasCombatStatLocks(request) ? "the stat locks" : null,
    activeMinimumCount(request) > 0 ? "the minimum stats" : null,
  ].filter((entry): entry is string => entry !== null);
}

// Whether the weapon, affinity, skill, type or reinforcement choices narrow the search. Saved
// profile filters are not weapon filters: resetting the weapon filters keeps them.
function weaponFiltersActive(request: OptimizeRequestDto): boolean {
  return Boolean(request.weaponName || request.affinity || request.aowName || request.weaponTypeKey)
    || request.somberFilter !== "all"
    || request.filters.entries.some((entry) => entry.dimension !== "coverage");
}

// A finished search with no rows: the constraint to relax is the answer, not the first-run prompt.
function NoMatchRows({ constraints, onResetFilters, onExample, busy, classBudget }: {
  constraints: string[];
  onResetFilters: (() => void) | null;
  onExample: (() => void) | null;
  busy: boolean;
  classBudget: boolean;
}) {
  return (
    <div className="empty-state" role="status">
      <strong>No legal setup fits this query</strong>
      <span>
        The last search ranked nothing.{" "}
        {constraints.length
          ? `Relax ${constraints.length === 1 ? constraints[0] : `${constraints.slice(0, -1).join(", ")} or ${constraints.at(-1)}`}, or raise the level, then search again.`
          : "Raise the level so a weapon's requirements fit, then search again."}
      </span>
      {onResetFilters || (classBudget && onExample) ? (
        <div className="empty-state-actions">
          {onResetFilters ? (
            <button className="empty-state-primary" type="button" onClick={onResetFilters} disabled={busy}>
              Reset weapon filters and search
            </button>
          ) : null}
          {classBudget && onExample ? <StarterButton onExample={onExample} busy={busy} /> : null}
        </div>
      ) : null}
    </div>
  );
}

// First run: say what to do next, once, with a direct trigger alongside the starter example.
function EmptyRows({ contextSummary, onExample, busy, classBudget }: {
  contextSummary: string;
  onExample: (() => void) | null;
  busy: boolean;
  classBudget: boolean;
}) {
  return (
    <div className="empty-state first-run-empty">
      <div className="empty-hero-card">
        <strong>Find the best weapon for this character</strong>
        <span className="empty-state-context">{contextSummary}</span>
        <div className="empty-state-actions">
          <button className="empty-run-search" type="button" onClick={() => void runSearchFromStore()} disabled={busy}>
            Find best builds
          </button>
          {classBudget && onExample ? <StarterButton onExample={onExample} busy={busy} /> : null}
        </div>
        <ul className="empty-capability-pills" aria-label="Included analyses">
          <li><Sparkles size={13} aria-hidden="true" /><span>Exact AR &amp; skill math</span></li>
          <li><SlidersHorizontal size={13} aria-hidden="true" /><span>Optimal stat respec</span></li>
          <li><TrendingUp size={13} aria-hidden="true" /><span>Level paths &amp; affinity curves</span></li>
        </ul>
      </div>
    </div>
  );
}

// The example replaces part of the query, so the button says which part before it is pressed.
function StarterButton({ onExample, busy }: { onExample: () => void; busy: boolean }) {
  const noteId = useId();
  return (
    <div className="empty-example-group">
      <button className="empty-example-btn" type="button" onClick={onExample} disabled={busy} aria-describedby={noteId}>
        Try an {STARTER_EXAMPLE.weaponName} +{STARTER_EXAMPLE.upgrade} example
      </button>
      <small className="empty-state-note" id={noteId}>
        Loads {STARTER_EXAMPLE.weaponName} +{STARTER_EXAMPLE.upgrade} preview; keeps your stats, minimums, locks and world settings.
      </small>
    </div>
  );
}
