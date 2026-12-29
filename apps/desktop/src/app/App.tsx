import { Activity, useCallback, useDeferredValue, useEffect, useEffectEvent, useRef, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { Check, CircleAlert, GitCompareArrows, Radar, RotateCcw, Route, Table2, X } from "lucide-react";
import { api } from "../lib/api";
import { setAnalysisCacheVersion } from "../lib/analysis-cache";
import { WORKSPACES } from "../lib/commands";
import { keyboardOwnedByOverlay } from "../lib/keyboard";
import { isCancelled } from "../lib/native-jobs";
import { catalogVersion } from "../lib/preset-activation";
import { CUSTOM_STATS_CLASS, rowFingerprint } from "../lib/session";
import { persistProfileQueries, useDesktopStore } from "../lib/state";
import { WorkspaceTab } from "../lib/types";
import { WORKSPACE_LOCK_REASON_ID, workspaceLockReason } from "../lib/workspace-lock";
import { AffinityWatchView } from "../features/affinity-watch/AffinityWatchView";
import { QueryStrip } from "../features/query-strip/QueryStrip";
import { Popover } from "../features/shared/Popover";
import { CompareView } from "../features/compare/CompareView";
import { Inspector } from "../features/inspector/Inspector";
import { PathsView } from "../features/paths/PathsView";
import { SkeletonRows } from "../features/shared/SkeletonRows";
import { EASE_OUT, reducedMotion } from "../lib/motion";
import { RankingsBoard } from "../features/rankings/RankingsBoard";
import { ReproductionReport } from "../features/shared/ReproductionReport";
import { AppErrorBoundary } from "./AppErrorBoundary";
import { errorMessage } from "../lib/format";
import { aowModelSupported } from "../lib/objectives";
import { ANNOUNCER_ID } from "../lib/announce";
import { warmFonts } from "../lib/font-warmup";

const TAB_ICONS: Record<WorkspaceTab, typeof Table2> = {
  rankings: Table2, compare: GitCompareArrows, paths: Route, affinity_watch: Radar,
};
const tabs = WORKSPACES.map((workspace) => ({ ...workspace, icon: TAB_ICONS[workspace.id] }));

const PROFILE_STORAGE_KEY = "tarnisheds-arsenal.gameProfile.v1";

function readStoredProfile(): string | null {
  try {
    return localStorage.getItem(PROFILE_STORAGE_KEY);
  } catch {
    return null;
  }
}

// Hoisted so React reuses the same elements: fresh ones would re-render all four workspaces
// on every tab switch.
const rankingsBoard = <RankingsBoard />;
const compareView = <CompareView />;
const pathsView = <PathsView />;
const affinityWatchView = <AffinityWatchView />;
const inspector = <Inspector />;

export function App() {
  const profiles = useDesktopStore((state) => state.profiles);
  const setProfiles = useDesktopStore((state) => state.setProfiles);
  const profileId = useDesktopStore((state) => state.request.profileId);
  const beginProfileSwitch = useDesktopStore((state) => state.beginProfileSwitch);
  const setCatalog = useDesktopStore((state) => state.setCatalog);
  const catalogStatus = useDesktopStore((state) => state.catalogStatus);
  const catalogError = useDesktopStore((state) => state.catalogError);
  const setCatalogLoading = useDesktopStore((state) => state.setCatalogLoading);
  const setCatalogFailure = useDesktopStore((state) => state.setCatalogFailure);
  const error = useDesktopStore((state) => state.error);
  const setError = useDesktopStore((state) => state.setError);
  const [catalogAttempt, setCatalogAttempt] = useState(0);
  const profileGeneration = useRef(0);

  useEffect(() => persistProfileQueries(), []);

  // A promise nobody awaited still reaches the error strip instead of failing silently.
  useEffect(() => {
    const onRejection = (event: PromiseRejectionEvent) => {
      if (isCancelled(event.reason)) return;
      setError(errorMessage(event.reason));
    };
    // The same for a script error outside React's render. Browsers raise this one for a resize
    // observer that needed another frame, which breaks nothing.
    const onError = (event: ErrorEvent) => {
      if (event.message.startsWith("ResizeObserver loop")) return;
      setError(errorMessage(event.error ?? event.message));
    };
    window.addEventListener("unhandledrejection", onRejection);
    window.addEventListener("error", onError);
    return () => {
      window.removeEventListener("unhandledrejection", onRejection);
      window.removeEventListener("error", onError);
    };
  }, [setError]);

  const loadProfile = useCallback(async (nextProfileId: string, generation = ++profileGeneration.current) => {
    // Ending every run slot's generation makes each queue cancel its native job and own the
    // recovery when that cancellation fails.
    beginProfileSwitch(nextProfileId);
    setAnalysisCacheVersion(`profile-switch:${nextProfileId}`);
    try {
      const catalog = await api.catalog(nextProfileId);
      if (
        generation !== profileGeneration.current ||
        useDesktopStore.getState().request.profileId !== nextProfileId
      ) return;
      setAnalysisCacheVersion(catalogVersion(catalog));
      setCatalog(catalog);
      try {
        localStorage.setItem(PROFILE_STORAGE_KEY, nextProfileId);
      } catch {
        // Profile persistence is optional; the selected verified profile remains active.
      }
    } catch (err) {
      if (generation !== profileGeneration.current) return;
      setCatalogFailure(errorMessage(err));
    }
  }, [beginProfileSwitch, setCatalog, setCatalogFailure]);

  useEffect(() => {
    const generation = ++profileGeneration.current;
    setCatalogLoading();
    api.profiles().then(async (availableProfiles) => {
      if (generation !== profileGeneration.current) return;
      if (availableProfiles.length === 0) throw new Error("No verified game profiles are available.");
      const currentState = useDesktopStore.getState();
      const retryProfile = currentState.profiles.length > 0
        ? currentState.request.profileId
        : null;
      setProfiles(availableProfiles);
      const stored = readStoredProfile();
      const preferred = retryProfile ?? stored;
      const initialProfile = preferred !== null && availableProfiles.some((entry) => entry.profile.id === preferred)
        ? preferred
        : availableProfiles.some((entry) => entry.profile.id === "vanilla")
          ? "vanilla"
          : availableProfiles[0].profile.id;
      await loadProfile(initialProfile, generation);
    }).catch((err) => {
      if (generation !== profileGeneration.current) return;
      setCatalogFailure(errorMessage(err));
    });
    return () => {
      if (profileGeneration.current === generation) profileGeneration.current += 1;
    };
  }, [catalogAttempt, loadProfile, setCatalogFailure, setCatalogLoading, setProfiles]);

  const activeProfile = profiles.find((entry) => entry.profile.id === profileId) ?? null;
  const profileReady = catalogStatus === "ready";
  // Idle time after the first load measures the fonts the first search and tab visits would load.
  useEffect(() => (profileReady && (isTauri() || import.meta.env.VITE_WASM_BACKEND === "1") ? warmFonts() : undefined), [profileReady]);
  const modVersion = activeProfile?.profile.modVersion ?? null;
  // A mod profile stays experimental with AoW data: its skills are not measured in game.
  const limitedAowModel = modVersion !== null || (activeProfile && !aowModelSupported(activeProfile));

  const profileSwitch = (
          <div className="profile-switch" role="radiogroup" aria-label="Game profile" onKeyDown={(event) => {
            const direction = ["ArrowRight", "ArrowDown"].includes(event.key) ? 1
              : ["ArrowLeft", "ArrowUp"].includes(event.key) ? -1 : 0;
            if (!direction || catalogStatus === "loading") return;
            event.preventDefault();
            // Arrows only move focus; Enter or Space switches, because a switch cancels running
            // work and replaces the results (manual activation, as the APG allows for costly radios).
            const radios = [...event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="radio"]')];
            const focused = Math.max(0, radios.indexOf(document.activeElement as HTMLButtonElement));
            radios[(focused + direction + radios.length) % radios.length]?.focus();
          }}>
            {profiles.map((profile) => {
              const active = profile.profile.id === profileId;
              const version = profile.profile.modVersion ?? profile.profile.gameVersion;
              return (
                <button
                  key={profile.profile.id}
                  type="button"
                  role="radio"
                  aria-checked={active}
                  tabIndex={active ? 0 : -1}
                  className={active ? "active" : ""}
                  disabled={catalogStatus === "loading" && !active}
                  onClick={() => {
                    if (!active) void loadProfile(profile.profile.id);
                  }}
                >
                  <span>
                    {active ? <Check size={13} aria-hidden="true" /> : null}
                    {profile.profile.displayName}
                    {profile.profile.modVersion !== null ? <span className="sr-only"> Beta</span> : null}
                  </span>
                  <small>
                    <span className="profile-version">{version}</span>
                    {profile.profile.modVersion !== null ? <span className="profile-beta-mark" aria-hidden="true">Beta</span> : null}
                  </small>
                </button>
              );
            })}
          </div>
  );
  const coverageStatus = profileReady ? (limitedAowModel ? "Experimental model" : "Snapshot loaded") : "Loading profile…";
  // A healthy snapshot is the normal case: it is announced, not shown. Loading and the
  // experimental model stay visible; the experimental notes sit behind the label.
  const profileCoverage = (
    <div
      className={`profile-coverage ${profileReady ? (limitedAowModel ? "limited" : "complete") : "loading"}`}
      role="status"
    >
      {profileReady && !limitedAowModel ? <span className="sr-only">{coverageStatus}</span> : (
        <Popover
          label="Model coverage and assumptions"
          trigger={<strong>{coverageStatus}</strong>}
          triggerLabel={`${coverageStatus}. Model coverage and assumptions`}
          triggerTitle={profileReady ? "Validated snapshot loaded; available calculations follow its declared capabilities." : "Loading and validating the selected data snapshot."}
          triggerClassName="coverage-token"
          panelClassName="editor-panel coverage-panel"
          disabled={!profileReady}
        >
          <div className="editor-body coverage-body">
            <strong>Model coverage and assumptions</strong>
            <p className="editor-note">
              {activeProfile && modVersion !== null
                ? `${activeProfile.profile.displayName} ${modVersion} (game ${activeProfile.profile.gameVersion}) weapon AR is checked against the mod's regulation, not measured in game.`
                : "Values are checked against this profile's data snapshot, not measured in game."}
            </p>
            <div className="coverage-section">
              <span className="coverage-heading">Modeled</span>
              <ul className="coverage-list">
                <li>Weapon AR, {activeProfile?.rules.statusBuildupScales === false ? "fixed status buildup" : "status buildup"}, classes, and Ash permissions.</li>
                {activeProfile && !aowModelSupported(activeProfile)
                  ? null
                  : <li>AoW hits, routes and attack poise come from the mod&apos;s animations where mapped (matching Vanilla where left unchanged).</li>}
              </ul>
            </div>
            <div className="coverage-section">
              <span className="coverage-heading">Not yet modeled</span>
              <ul className="coverage-list">
                {modVersion !== null ? <li>Bow and ammunition AR remain unsupported.</li> : null}
                <li>{activeProfile && !aowModelSupported(activeProfile) ? "AoW hit and route damage are not mapped for this profile." : "Some skills have no mapped hit data."}</li>
              </ul>
            </div>
            <p className="editor-note">Custom stats evaluates entered stats exactly, without Compare, Paths, or Affinity Watch.</p>
          </div>
        </Popover>
      )}
    </div>
  );

  return (
    <main className="desktop-shell" aria-busy={catalogStatus === "loading"}>
      <div id={ANNOUNCER_ID} className="sr-only" role="status" />
      <QueryStrip profile={profileSwitch} coverage={profileCoverage} onProfileChange={(id) => void loadProfile(id)} />
      <section className="center-workspace">
        <WorkspaceTabs ready={profileReady} classBudget={activeProfile?.capabilities.classBudget !== false} />
        {error ? (
          <div className="error-strip" role="alert">
            <CircleAlert size={16} />
            <span>{error}</span>
            <button type="button" onClick={() => setError(null)} aria-label="Dismiss error"><X size={14} /></button>
          </div>
        ) : null}
        <WorkspaceNotices />
        {catalogStatus === "error" ? (
          <div className="startup-state error" role="alert">
            <CircleAlert size={24} />
            <strong>Game data could not be loaded</strong>
            <span>{catalogError}</span>
            <ReproductionReport />
            <button type="button" onClick={() => setCatalogAttempt((attempt) => attempt + 1)}>
              <RotateCcw size={15} />Retry loading
            </button>
          </div>
        ) : null}
        <div className="workspace-stage">
          {catalogStatus === "loading" ? (
            <div className="workspace-panel startup-skeleton" role="status">
              <div className="workspace-header">
                <div>
                  <strong>Loading verified game data</strong>
                  <span>Checking the snapshot manifest and preparing weapon filters.</span>
                  <span className="forge-bar indeterminate" aria-hidden="true"><i /></span>
                </div>
              </div>
              <SkeletonRows count={9} />
            </div>
          ) : null}
          {catalogStatus === "ready" ? <Workspaces /> : null}
        </div>
      </section>
      <BuildDetailPanel />
    </main>
  );
}

// The tab bar, notices and stage follow the active workspace themselves, so a tab switch or a
// selection re-renders only them, not the query strip and Build Detail beside them.
function WorkspaceTabs({ ready, classBudget }: { ready: boolean; classBudget: boolean }) {
  const activeWorkspace = useDesktopStore((state) => state.activeWorkspace);
  const setWorkspace = useDesktopStore((state) => state.setWorkspace);
  const selected = useDesktopStore((state) => state.selected);
  const resultsStale = useDesktopStore((state) => state.resultsStale);
  const pinnedCount = useDesktopStore((state) => state.compareBench.length);
  const customStats = useDesktopStore((state) => state.request.className === CUSTOM_STATS_CLASS);

  const tabState = (id: WorkspaceTab) => {
    const requiresSelection = id !== "rankings" && (!selected || resultsStale);
    const unsupportedBudget = id !== "rankings" && (!classBudget || customStats);
    return { requiresSelection, unsupportedBudget, disabled: !ready || requiresSelection || unsupportedBudget };
  };
  // Why the analysis tabs are unavailable is said once in Rankings, beside its results, and
  // each locked tab points to that sentence.
  const lockReason = ready
    ? workspaceLockReason({ classBudget, customStats, hasSelection: Boolean(selected), resultsStale })
    : null;

  // Ctrl+1 to Ctrl+4 follow the tab order, and only reach tabs that are currently available.
  const onTabShortcut = useEffectEvent((event: KeyboardEvent) => {
    const index = Number(event.key) - 1;
    if (!(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey || !tabs[index]) return;
    if (keyboardOwnedByOverlay()) return;
    event.preventDefault();
    if (!tabState(tabs[index].id).disabled) setWorkspace(tabs[index].id);
  });

  // One pill slides to the active tab, so a workspace switch reads as movement along the bar.
  // Its size is set once per switch and the slide is a transform, so no frame lays out. It is
  // measured in the next frame, reusing that frame's layout: measuring during the commit would
  // lay out the new workspace twice once its effects change it.
  const tabBar = useRef<HTMLElement>(null);
  const tabPill = useRef<HTMLSpanElement>(null);
  const pillPlaced = useRef(false);
  // Only pointer switches slide: Ctrl+1-4, the palette and Enter on a tab place the pill at once.
  const pointerInput = useRef(false);
  useEffect(() => {
    const onPointer = () => { pointerInput.current = true; };
    const onKey = () => { pointerInput.current = false; };
    window.addEventListener("pointerdown", onPointer, { capture: true, passive: true });
    window.addEventListener("keydown", onKey, { capture: true, passive: true });
    return () => {
      window.removeEventListener("pointerdown", onPointer, { capture: true });
      window.removeEventListener("keydown", onKey, { capture: true });
    };
  }, []);
  useEffect(() => {
    const bar = tabBar.current;
    const pill = tabPill.current;
    if (!bar || !pill) return;
    const place = (slide: boolean) => {
      const active = bar.querySelector<HTMLElement>('button[aria-current="page"]');
      pill.style.opacity = active ? "1" : "0";
      if (!active) return;
      // Where the pill is drawn now, mid-slide included.
      const from = pill.getBoundingClientRect();
      const left = from.left - bar.getBoundingClientRect().left - bar.clientLeft;
      pill.getAnimations().forEach((animation) => animation.cancel());
      pill.style.width = `${active.offsetWidth}px`;
      pill.style.transform = `translateX(${active.offsetLeft}px)`;
      if (slide && pointerInput.current && pillPlaced.current && from.width > 0 && !reducedMotion()) {
        pill.animate(
          [{ transform: `translateX(${left}px) scaleX(${from.width / active.offsetWidth})` }, { transform: `translateX(${active.offsetLeft}px)` }],
          { duration: 200, easing: EASE_OUT },
        );
      }
      pillPlaced.current = true;
    };
    const frame = requestAnimationFrame(() => place(true));
    const observer = new ResizeObserver(() => place(false));
    observer.observe(bar);
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
    };
  }, [activeWorkspace, ready]);

  useEffect(() => {
    const listener = (event: KeyboardEvent) => onTabShortcut(event);
    window.addEventListener("keydown", listener);
    return () => window.removeEventListener("keydown", listener);
  }, []);

  return (
    <nav className="workspace-tabs" ref={tabBar}>
      <span className="tab-pill" ref={tabPill} aria-hidden="true" />
      {tabs.map(({ id, label, icon: Icon }, index) => {
        const { requiresSelection, unsupportedBudget, disabled } = tabState(id);
        return (
          <button
            key={id}
            className={`${activeWorkspace === id ? "active" : ""} ${requiresSelection ? "locked" : ""}`}
            type="button"
            aria-label={label}
            aria-current={activeWorkspace === id ? "page" : undefined}
            aria-keyshortcuts={`Control+${index + 1}`}
            aria-describedby={[
              id === "compare" && pinnedCount ? "compare-pinned-count" : null,
              disabled && lockReason ? WORKSPACE_LOCK_REASON_ID : null,
            ].filter(Boolean).join(" ") || undefined}
            onClick={() => setWorkspace(id)}
            title={unsupportedBudget ? "Requires verified profile class budgets" : requiresSelection ? `${label} requires a current selected ranking` : `${label} (Ctrl+${index + 1})`}
            disabled={disabled}
          >
            <Icon size={16} aria-hidden="true" />
            <span>{label}</span>
            {/* Keyed by the count so each pin replays the pop (styles.css). */}
            {id === "compare" && pinnedCount ? <>
              <span className="tab-count" key={pinnedCount} aria-hidden="true">{pinnedCount}</span>
              <span className="sr-only" id="compare-pinned-count">{pinnedCount} pinned</span>
            </> : null}
          </button>
        );
      })}
    </nav>
  );
}

// One live region that is always mounted, so screen readers hear each notice as it arrives.
// Notices are keyed by content: a newer one arriving must not remount, and so replay the
// entrance of, one that is still shown.
function WorkspaceNotices() {
  const activeWorkspace = useDesktopStore((state) => state.activeWorkspace);
  const notices = useDesktopStore((state) => state.notices);
  const dismissNotice = useDesktopStore((state) => state.dismissNotice);
  const shown = new Map(notices
    .filter((notice) => notice.scope === "global" || notice.scope === activeWorkspace)
    .map((notice) => [`${notice.scope}:${notice.tone}:${notice.message}`, notice]));
  return (
    <div role="status">
      {[...shown].slice(-2).map(([key, notice]) => (
        <div className={`notice-strip ${notice.tone}`} key={key}>
          <span>{notice.message}</span>
          {/* Copies with the same text are one notice on screen, so dismissing removes them all. */}
          <button
            type="button"
            className="notice-dismiss"
            aria-label="Dismiss notice"
            title="Dismiss"
            onClick={() => {
              for (const entry of notices) if (`${entry.scope}:${entry.tone}:${entry.message}` === key) dismissNotice(entry);
            }}
          >
            <X size={14} aria-hidden="true" />
          </button>
        </div>
      ))}
    </div>
  );
}

// Workspaces stay mounted while hidden, so switching tabs shows them instantly; a hidden
// workspace's effects stop, exactly as if it had unmounted. Rankings is the exception: it stays
// rendered and only skips layout and paint while hidden (RankingsBoard.tsx), because laying out
// its 50 rows again took ~13 ms on every return to the tab.
function Workspaces() {
  // Deferred, as is the Rankings flag: revealing a workspace (its render and effects, 11-13 ms
  // for Compare) then runs after the key press in frame-sized slices instead of inside it.
  const activeWorkspace = useDeferredValue(useDesktopStore((state) => state.activeWorkspace));
  const profileId = useDesktopStore((state) => state.request.profileId);
  return (
    <AppErrorBoundary panel="This workspace" resetKey={`${activeWorkspace}:${profileId}`}>
      {rankingsBoard}
      <Activity mode={activeWorkspace === "compare" ? "visible" : "hidden"}>{compareView}</Activity>
      <Activity mode={activeWorkspace === "paths" ? "visible" : "hidden"}>{pathsView}</Activity>
      <Activity mode={activeWorkspace === "affinity_watch" ? "visible" : "hidden"}>{affinityWatchView}</Activity>
    </AppErrorBoundary>
  );
}

// A crashed Build Detail clears when another build is selected.
function BuildDetailPanel() {
  const selection = useDesktopStore((state) => rowFingerprint(state.selected) ?? "");
  return <AppErrorBoundary panel="Build Detail" resetKey={selection}>{inspector}</AppErrorBoundary>;
}
