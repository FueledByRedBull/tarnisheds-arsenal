import { Check, Clipboard, Download, PencilLine, Save, Trash2, Upload } from "lucide-react";
import { memo, useEffect, useMemo, useRef, useState } from "react";
import { errorMessage } from "../../lib/format";
import { catalogVersion } from "../../lib/preset-activation";
import { repairSummary, restoreSavedRequest } from "../../lib/restore";
import {
  defaultBuildName,
  deleteBuildPreset,
  downloadPresetJson,
  importBuildPreset,
  readBuildPreset,
  parsePresetText,
  previewPresetImport,
  replaceImportedBuildPreset,
  renameBuildPreset,
  saveBuildPreset,
  savedBuildIndex,
  shareTextForPreset,
} from "../../lib/presets";
import { buildOptimizeRequest } from "../../lib/session";
import { useDesktopStore } from "../../lib/state";
import { BuildPreset, SavedBuildIndexEntryV1, SolvedBuildDto } from "../../lib/types";
import { SavedBuildRecovery } from "./SavedBuildRecovery";

// The saved-build library: save, load, rename, delete, share, import and migrate stored builds.
// It is its own task, so Build Detail keeps it folded until it is wanted (Save build opens it).
// The selected build arrives as a prop, so the panel renders with the sections around it in the
// deferred pass after a landing or a selection instead of in the urgent one.
export const SavedBuildPanel = memo(function SavedBuildPanel({ selected }: { selected: SolvedBuildDto | null }) {
  const catalog = useDesktopStore((state) => state.catalog);
  const catalogStatus = useDesktopStore((state) => state.catalogStatus);
  const request = useDesktopStore((state) => state.request);
  const lockedStatMode = useDesktopStore((state) => state.lockedStatMode);
  const compareTarget = useDesktopStore((state) => state.compareTarget);
  const compareBench = useDesktopStore((state) => state.compareBench);
  const resultsStale = useDesktopStore((state) => state.resultsStale);
  const hydrate = useDesktopStore((state) => state.loadBuildPreset);
  const pushNotice = useDesktopStore((state) => state.pushNotice);
  const setError = useDesktopStore((state) => state.setError);
  const [library, setLibrary] = useState(readLibrary);
  const { entries, error: libraryError } = library;
  const [selectedId, setSelectedId] = useState(library.entries[0]?.id ?? "");
  // The name field names a new save only. Untyped, it follows the selected result, as the game
  // names weapons ("Blood Uchigatana +25"). Replacing a saved build keeps its name, and Rename
  // has a field of its own, so no action writes one build's name over another.
  const [typedName, setName] = useState<string | null>(null);
  const name = typedName ?? (selected ? defaultBuildName(selected) : "Build Preset");
  // The rename field, open for one saved build at a time; null when closed.
  const [renameDraft, setRenameDraft] = useState<{ id: string; name: string } | null>(null);
  const renameInput = useRef<HTMLInputElement>(null);
  const [copied, setCopied] = useState(false);
  const [shareFallback, setShareFallback] = useState<string | null>(null);
  const panel = useRef<HTMLDetailsElement>(null);
  // Backup and recovery scans every stored record, so it mounts once the library is first opened.
  const [opened, setOpened] = useState(false);
  const [importText, setImportText] = useState("");
  const [deleteArmedId, setDeleteArmedId] = useState<string | null>(null);
  const [replaceImport, setReplaceImport] = useState(false);
  const [importDataMode, setImportDataMode] = useState<"stale" | "migrate">("stale");
  const [isMigrating, setMigrating] = useState(false);
  const migrationController = useRef<AbortController | null>(null);
  const dataVersion = catalog ? catalogVersion(catalog) : "unknown";
  const canSave = catalogStatus === "ready" && catalog?.dataManifest.profile.id === request.profileId;
  // Loading needs the verified catalog; startup and profile switches must finish first.
  const canLoad = catalogStatus === "ready";

  function refresh() {
    const next = readLibrary();
    setLibrary(next);
    setSelectedId(current => next.entries.some(entry => entry.id === current) ? current : next.entries[0]?.id ?? "");
    setShareFallback(null);
  }

  useEffect(() => () => migrationController.current?.abort(), []);
  // A first Delete click only arms; it lapses so a later click can never confirm it unseen.
  useEffect(() => {
    if (!deleteArmedId) return;
    const timer = window.setTimeout(() => setDeleteArmedId(null), 4000);
    return () => window.clearTimeout(timer);
  }, [deleteArmedId]);
  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(false), 1500);
    return () => window.clearTimeout(timer);
  }, [copied]);

  function cancelMigration() {
    migrationController.current?.abort();
    setMigrating(false);
  }

  function saveCurrent(replacing?: BuildPreset) {
    if (!canSave || (replacing && replacing.profileId !== request.profileId)) return;
    try {
      const { characterLevel, lockStr, lockDex, lockInt, lockFai, lockArc } = buildOptimizeRequest(catalog, request, lockedStatMode);
      const preset = saveBuildPreset({
        id: replacing?.id, name: replacing?.name ?? name,
        request: { ...request, characterLevel, lockStr, lockDex, lockInt, lockFai, lockArc },
        selectedBuild: resultsStale ? null : selected,
        compareTarget: resultsStale ? null : compareTarget,
        compareBench: resultsStale ? [] : compareBench,
        dataVersion,
      });
      cancelMigration();
      setSelectedId(preset.id);
      setRenameDraft(null);
      setShareFallback(null);
      if (!replacing) setName(null);
      refresh();
      pushNotice({ scope: "global", tone: "success", message: `${replacing ? "Updated" : "Saved"} ${preset.name}.${resultsStale ? " Inputs only; rerun search for current results." : ""}` });
    } catch (error) {
      setError(errorMessage(error));
    }
  }

  async function loadCurrent() {
    if (!selectedPreset) return;
    migrationController.current?.abort();
    const controller = new AbortController();
    migrationController.current = controller;
    setMigrating(true);
    try {
      await hydrate(selectedPreset, controller.signal);
    } catch (error) {
      if (!controller.signal.aborted) setError(errorMessage(error));
    } finally {
      if (migrationController.current === controller) setMigrating(false);
    }
  }

  async function migratePreset(preset: BuildPreset): Promise<BuildPreset | null> {
    migrationController.current?.abort();
    const controller = new AbortController();
    migrationController.current = controller;
    setMigrating(true);
    setError(null);
    try {
      if (!catalog) throw new Error("Current catalog metadata is unavailable; retry after game data finishes loading.");
      // All storage reads are inside this lifecycle, never in a store subscriber.
      const original = JSON.stringify(readBuildPreset(preset.id));
      // Restored here as well, for the repairs to name; the load then finds nothing more to change.
      const migration = restoreSavedRequest(preset.request, catalog);
      if (migration.ok === false) throw new Error(migration.message);
      const verified = await hydrate({ ...preset, request: migration.request, dataVersion }, controller.signal);
      if (!verified || controller.signal.aborted) return null;
      if (JSON.stringify(readBuildPreset(preset.id)) !== original) {
        throw new Error("The saved record changed during verification. Load it again; no record was overwritten.");
      }
      const migrated = saveBuildPreset({ ...verified, dataVersion });
      setSelectedId(migrated.id);
      setShareFallback(null);
      refresh();
      pushNotice({ scope: "global", tone: migration.repairs.length ? "warning" : "success",
        message: `Migrated ${migrated.name} and verified its saved configurations on current data.${migration.repairs.length ? ` Adjusted to the current game data: ${repairSummary(migration.repairs)}.` : ""}` });
      return migrated;
    } catch (error) {
      if (!controller.signal.aborted) setError(errorMessage(error));
      return null;
    } finally {
      if (migrationController.current === controller) setMigrating(false);
    }
  }

  function startRename() {
    if (!selectedPreset) return;
    setRenameDraft({ id: selectedPreset.id, name: selectedPreset.name });
    // The field renders on this click; focus it once it exists.
    requestAnimationFrame(() => renameInput.current?.select());
  }

  function renameCurrent() {
    if (!renameDraft) return;
    try {
      const renamed = renameBuildPreset(renameDraft.id, renameDraft.name);
      cancelMigration();
      setRenameDraft(null);
      setShareFallback(null);
      refresh();
      pushNotice({ scope: "global", tone: "success", message: `Renamed to ${renamed.name}.` });
    } catch (error) {
      setError(errorMessage(error));
    }
  }

  function deleteCurrent() {
    if (!selectedId) return;
    if (deleteArmedId !== selectedId) {
      setDeleteArmedId(selectedId);
      return;
    }
    try {
      const deletedName = selectedPreset?.name ?? "saved build";
      deleteBuildPreset(selectedId);
      cancelMigration();
      setSelectedId("");
      setDeleteArmedId(null);
      setShareFallback(null);
      refresh();
      pushNotice({ scope: "global", tone: "success", message: `Deleted ${deletedName}.` });
    } catch (error) {
      setError(errorMessage(error));
    }
  }

  function selectPreset(id: string) {
    try {
      // Reading the record now reports storage that refuses it, before any action relies on it.
      if (id) readBuildPreset(id);
      cancelMigration();
      setSelectedId(id);
      setDeleteArmedId(null);
      setRenameDraft(null);
      setShareFallback(null);
    } catch (error) {
      setError(errorMessage(error));
    }
  }

  async function copyCurrent() {
    const preset = selectedPreset;
    if (!preset) return;
    const text = shareTextForPreset(preset);
    const ok = await copyPresetShareText(text);
    if (ok) {
      // Confirmed on the button itself, where the player is looking (and to screen readers).
      setShareFallback(null);
      setCopied(true);
    } else {
      setCopied(false);
      setShareFallback(text);
      setError("Could not copy to the clipboard. Copy the share text below, or use Export instead.");
    }
  }

  function exportCurrent() {
    const preset = selectedPreset;
    if (!preset) return;
    downloadPresetJson(preset);
    const message = import.meta.env.VITE_WASM_BACKEND === "1"
      ? `Exported ${preset.name} as a JSON file.`
      : `Exported ${preset.name} as a JSON file to your Downloads folder.`;
    pushNotice({ scope: "global", tone: "success", message });
  }

  async function importCurrent() {
    try {
      const parsed = parsePresetText(importText);
      const preset = replaceImport ? replaceImportedBuildPreset(parsed) : importBuildPreset(parsed);
      cancelMigration();
      setSelectedId(preset.id);
      setRenameDraft(null);
      setShareFallback(null);
      setImportText("");
      setReplaceImport(false);
      setImportDataMode("stale");
      refresh();
      if (preset.dataVersion !== dataVersion && importDataMode === "migrate") {
        await migratePreset(preset);
      } else {
        pushNotice({
          scope: "global",
          tone: preset.dataVersion === dataVersion ? "success" : "warning",
          message: preset.dataVersion === dataVersion
            ? `Imported ${preset.name}.`
            : `Imported ${preset.name}, saved on different game data; its results are recomputed when loaded.`,
        });
      }
    } catch (error) {
      setError(errorMessage(error));
    }
  }

  const importPreview = useMemo(() => {
    if (!importText.trim()) return null;
    try {
      return { value: previewPresetImport(importText), error: null };
    } catch (error) {
      return { value: null, error: errorMessage(error) };
    }
  }, [importText]);
  // Read once per selection or library refresh (entries is replaced on every refresh), not on
  // every render of the panel. Only a listed build has a record to read.
  const { selectedPreset, selectedReadError } = useMemo(() => {
    try {
      return { selectedPreset: entries.some((entry) => entry.id === selectedId) ? readBuildPreset(selectedId) : null, selectedReadError: null };
    } catch {
      return { selectedPreset: null, selectedReadError: "Saved builds could not be read. Storage access is unavailable; existing data was preserved." };
    }
  }, [selectedId, entries]);
  // Why the actions are unavailable, said in words beside them and read with each one.
  const saveBlocked = !canSave ? "Saving needs the game data to finish loading." : null;
  const selectionHint = !selectedPreset ? (entries.length ? "Choose a saved build to load, update, rename, delete or share it." : "No saved builds yet. Save new keeps the current query.") : null;
  // A build saved under another profile loads and updates only there; it is not stale data.
  const otherProfile = selectedPreset && selectedPreset.profileId !== request.profileId ? profileName(selectedPreset.profileId) : null;
  const selectedPresetStale = Boolean(selectedPreset && !otherProfile && dataVersion !== "unknown" && selectedPreset.dataVersion !== dataVersion);
  const actionHint = selectionHint ? "saved-builds-hint" : otherProfile ? "saved-builds-profile-hint" : undefined;
  const replaceHint = saveBlocked || selectionHint ? "saved-builds-hint" : otherProfile ? "saved-builds-profile-hint" : undefined;

  // A library problem opens the panel, so its alert is never folded away.
  const libraryProblem = libraryError ?? selectedReadError;
  useEffect(() => {
    if (libraryProblem && panel.current) panel.current.open = true;
  }, [libraryProblem]);
  return (
    <details id="saved-builds-panel" className="saved-builds disclosure" ref={panel} onToggle={(event) => { if (event.currentTarget.open) setOpened(true); }}>
      <summary className="inspector-title">
        <Save size={17} />
        <span>Saved builds</span>
        {entries.length ? <small className="saved-builds-count">{entries.length}</small> : null}
      </summary>
      {libraryError || selectedReadError ? <p className="tone-danger" role="alert">{libraryError || selectedReadError}</p> : null}
      <div className="saved-build-new" role="group" aria-label="Save the current setup">
        <label>
          Name
          <input value={name} onChange={(event) => { cancelMigration(); setName(event.target.value); }} />
        </label>
        <button type="button" onClick={() => saveCurrent()} disabled={!canSave} aria-describedby={saveBlocked ? "saved-builds-hint" : undefined}><Save size={15} />Save new</button>
      </div>
      <label>
        Saved
        <select value={selectedId} onChange={(event) => selectPreset(event.target.value)}>
          <option value="">None</option>
          {entries.map((entry) => (
            <option key={entry.id} value={entry.id}>
              {entry.name} ({profileName(entry.profileId)}{entry.profileId === request.profileId && entry.dataVersion !== dataVersion ? ", different game data" : ""})
            </option>
          ))}
        </select>
      </label>
      {selectedPreset ? (
        <div className="saved-build-meta">
          <span className="profile-tag">{profileName(selectedPreset.profileId)}</span>
          {otherProfile
            ? <small className="saved-build-status" id="saved-builds-profile-hint">Saved under {otherProfile}. Switch profile to {otherProfile} to load or update it.</small>
            : <small className="saved-build-status" title={presetProvenance(selectedPreset.dataVersion)}>{presetVersionLabel(selectedPreset.dataVersion, dataVersion)}</small>}
        </div>
      ) : null}
      {saveBlocked || selectionHint ? <small className="saved-build-status" id="saved-builds-hint">{saveBlocked ?? selectionHint}</small> : null}
      <div className="inspector-actions stacked">
        <button type="button" onClick={() => void loadCurrent()} disabled={!selectedPreset || Boolean(otherProfile) || isMigrating || !canLoad} aria-describedby={actionHint}><Upload size={15} />{isMigrating ? "Verifying…" : "Load"}</button>
        {selectedPresetStale ? (
          <button type="button" onClick={() => selectedPreset && void migratePreset(selectedPreset)} disabled={isMigrating || !canLoad}>
            <Upload size={15} />{isMigrating ? "Migrating…" : "Migrate data"}
          </button>
        ) : null}
      </div>
      <div className="inspector-actions saved-build-replace">
        <button type="button" onClick={() => selectedPreset && saveCurrent(selectedPreset)} disabled={!canSave || !selectedPreset || Boolean(otherProfile)} aria-describedby={replaceHint}>
          <Save size={15} aria-hidden="true" />Replace {selectedPreset?.name ?? "saved build"} with current setup
        </button>
        {otherProfile ? <small className="saved-build-blocked" aria-hidden="true">Switch profile to update</small> : null}
      </div>
      <div className="saved-build-tools" role="group" aria-label="Selected saved build">
        <button type="button" onClick={startRename} disabled={!selectedPreset} aria-describedby={selectionHint ? "saved-builds-hint" : undefined} aria-expanded={renameDraft !== null}><PencilLine size={15} aria-hidden="true" />Rename</button>
        <button
          type="button"
          className={deleteArmedId === selectedId ? "armed" : undefined}
          onClick={deleteCurrent}
          onBlur={() => setDeleteArmedId(null)}
          disabled={!selectedPreset}
          aria-describedby={selectionHint ? "saved-builds-hint" : undefined}
          aria-label={deleteArmedId === selectedId ? "Confirm Delete" : "Delete"}
        >
          <Trash2 size={15} aria-hidden="true" />{deleteArmedId === selectedId ? "Confirm delete" : "Delete"}
        </button>
        <button type="button" onClick={exportCurrent} disabled={!selectedPreset} aria-describedby={selectionHint ? "saved-builds-hint" : undefined} title="Export as a JSON file"><Download size={15} aria-hidden="true" />Export</button>
        <button type="button" onClick={() => void copyCurrent()} disabled={!selectedPreset} aria-describedby={selectionHint ? "saved-builds-hint" : undefined} aria-label="Copy share text" title="Copy share text to the clipboard">
          {copied ? <Check size={15} className="copy-confirm" aria-hidden="true" /> : <Clipboard size={15} aria-hidden="true" />}{copied ? "Copied" : "Copy share text"}
        </button>
        <span className="sr-only" role="status">{copied ? "Copied share text." : ""}</span>
      </div>
      {shareFallback !== null ? (
        <ShareTextFallback text={shareFallback} onDismiss={() => setShareFallback(null)} />
      ) : null}
      {renameDraft && selectedPreset?.id === renameDraft.id ? (
        <form className="saved-build-rename" onSubmit={(event) => { event.preventDefault(); renameCurrent(); }}
          onKeyDown={(event) => { if (event.key === "Escape") { event.stopPropagation(); setRenameDraft(null); } }}>
          <label>
            New name for {selectedPreset.name}
            <input ref={renameInput} value={renameDraft.name} onChange={(event) => setRenameDraft({ ...renameDraft, name: event.target.value })} />
          </label>
          <div className="inspector-actions">
            <button type="submit">Save name</button>
            <button type="button" onClick={() => setRenameDraft(null)}>Cancel</button>
          </div>
        </form>
      ) : null}
      <details className="saved-build-import disclosure">
        <summary>Import a build</summary>
        <label>
          Import JSON or share text
          {/* A Replace choice was made for the previous text; a new paste starts from the safe copy. */}
          <textarea value={importText} onChange={(event) => { setImportText(event.target.value); setReplaceImport(false); }} />
        </label>
        {importPreview?.value ? (
          <div className="import-preview">
            <strong>{importPreview.value.preset.name}</strong>
            <span title={presetProvenance(importPreview.value.preset.dataVersion)}>{presetVersionLabel(importPreview.value.preset.dataVersion, dataVersion)}</span>
            <small>{importPreview.value.bytes.toLocaleString()} bytes · Level {importPreview.value.preset.request.characterLevel}</small>
            {importPreview.value.preset.dataVersion !== dataVersion ? (
              <label>
                Data handling
                <select value={importDataMode} onChange={(event) => setImportDataMode(event.target.value as "stale" | "migrate")}>
                  <option value="stale">Keep stale snapshot (safe)</option>
                  <option value="migrate">Migrate and recompute now</option>
                </select>
              </label>
            ) : null}
            {importPreview.value.idConflict || importPreview.value.nameConflict ? (
              <label>
                Conflict handling
                <select value={replaceImport ? "replace" : "copy"} onChange={(event) => setReplaceImport(event.target.value === "replace")}>
                  <option value="copy">Keep both (safe copy)</option>
                  {importPreview.value.idConflict ? <option value="replace">Replace matching ID</option> : null}
                </select>
              </label>
            ) : null}
          </div>
        ) : importPreview?.error ? <small className="tone-danger">{importPreview.error}</small> : null}
        <button className="clear-locks" type="button" onClick={() => void importCurrent()} disabled={!importPreview?.value || isMigrating}>
          <Upload size={15} />{isMigrating ? "Migrating…" : "Import"}
        </button>
      </details>
      {opened ? <SavedBuildRecovery onChanged={refresh} revision={entries} /> : null}
    </details>
  );
});

export async function copyPresetShareText(
  shareText: string,
  clipboard: { writeText: (text: string) => Promise<void> } | undefined =
    typeof navigator === "undefined" ? undefined : navigator.clipboard,
): Promise<boolean> {
  if (!clipboard || typeof clipboard.writeText !== "function") return false;
  try {
    await clipboard.writeText(shareText);
    return true;
  } catch {
    return false;
  }
}

export function ShareTextFallback({ text, onDismiss }: { text: string; onDismiss: () => void }) {
  return (
    <div className="report-preview saved-build-share-fallback">
      <p>Clipboard access is unavailable. Select and copy the share text below:</p>
      <label>
        Share text
        <textarea
          readOnly
          rows={3}
          value={text}
          onFocus={(event) => event.currentTarget.select()}
        />
      </label>
      <div className="inspector-actions">
        <button type="button" onClick={onDismiss}>Dismiss</button>
      </div>
    </div>
  );
}

function readLibrary(): { entries: SavedBuildIndexEntryV1[]; error: string | null } {
  try {
    return { entries: savedBuildIndex().builds, error: null };
  } catch (error) {
    return { entries: [], error: errorMessage(error) };
  }
}

const PROFILE_NAMES: Record<string, string> = { vanilla: "Vanilla", convergence: "Convergence" };

function profileName(profileId: string): string {
  return PROFILE_NAMES[profileId] ?? profileId;
}

function presetVersionLabel(savedVersion: string | undefined, currentVersion: string): string {
  if (!savedVersion) return "Saved data version unknown";
  return savedVersion === currentVersion
    ? "Saved with the current game data"
    : "Stale: saved with different game data. Results are recomputed on current data when loaded.";
}

/** Full snapshot identity, kept out of the visible label for troubleshooting. */
function presetProvenance(savedVersion: string | undefined): string | undefined {
  if (!savedVersion) return undefined;
  const parts = savedVersion.split(":");
  const [profile, schema, dataset, model] = parts.length === 4 ? parts : ["unknown", ...parts];
  return `profile ${profile} · dataset ${dataset} · schema ${schema} · model ${model}`;
}
