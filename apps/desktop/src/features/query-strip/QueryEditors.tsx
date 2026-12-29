import { RotateCcw, Sparkles } from "lucide-react";
import { useId, useState } from "react";
import { AowSelect } from "../../lib/AowSelect";
import { COMBAT_STATS, hasCombatStatLocks, statLine, statLocksAt } from "../../lib/combat-stats";
import { objectiveHint, objectiveLabel } from "../../lib/objectives";
import {
  DEFAULT_STANCE_MOVE, MAX_MIN_AR, MAX_MIN_BLEED_BUILDUP, MAX_MIN_STANCE, MIN_AR_OBJECTIVE, NO_REQUIREMENTS, requirementsAreEmpty,
  requirementsError, requirementsPatch, STANCE_MOVE_OPTIONS, StanceMoveChoice, stanceMoveFromKey, stanceMoveKey,
} from "../../lib/requirements";
import { PickerViews, SearchableSelect, openOption } from "../../lib/SearchableSelect";
import { classLabel, classOptions, clearTypeAndAffinityFilters, replaceFilterEntries, upgradeCapPatch } from "../../lib/session";
import { useDesktopStore } from "../../lib/state";
import {
  CatalogDto, FilterDimensionDto, ObjectiveId, OptimizeRequestDto, SearchRequirementsDto, WeaponProfileDto,
} from "../../lib/types";
import { DraftNumberInput } from "./DraftNumberInput";
import { SearchRunner } from "./useSearchRunner";

type Patch = (patch: Partial<OptimizeRequestDto>) => void;

export function selectedFilterIds(
  dimension: FilterDimensionDto | undefined,
  entries: OptimizeRequestDto["filters"]["entries"],
  legacyLabel: string | null,
  mode: "include" | "exclude" = "include",
): string[] {
  const selected = entries
    .filter((entry) => entry.dimension === dimension?.id && entry.mode === mode)
    .map((entry) => entry.id);
  if (selected.length || !legacyLabel || mode === "exclude") return selected;
  const legacy = dimension?.options.find((option) => option.label === legacyLabel);
  return legacy ? [legacy.id] : [];
}

/** The reinforcement choices, named the same in the Loadout and Compare editors. */
export function reinforcementLabel(value: string): string {
  if (value === "all") return "All";
  if (value === "standard_only") return "Standard (Smithing)";
  if (value === "somber_only") return "Somber";
  return value
    .split("_")
    .map((word, index) => index === 0 ? `${word.slice(0, 1).toUpperCase()}${word.slice(1)}` : word)
    .join(" ");
}

export const REINFORCEMENT_VALUES = ["all", "standard_only", "somber_only"] as const;

export function ReinforcementChoices({ name, values, value, onChange }: {
  /** The group's accessible name; the visible caption is always "Reinforcement". */
  name: string;
  values: readonly string[];
  /** The active choice, or null when a stored state matches none of them. */
  value: string | null;
  onChange: (value: string) => void;
}) {
  const captionId = useId();
  return (
    <div className="editor-field editor-span">
      <span className="field-label" id={captionId}>Reinforcement</span>
      <div className="segmented" role="group" aria-label={name}>
        {values.map((choice) => (
          <button
            type="button"
            key={choice}
            className={value === choice ? "active" : ""}
            aria-pressed={value === choice}
            onClick={() => onChange(choice)}
          >
            {reinforcementLabel(choice)}
          </button>
        ))}
      </div>
    </div>
  );
}

/** A finished "Find lowest-level starting class": the class it chose and the level it reached. */
export interface ClassResult {
  className: string;
  level: number;
}

export function ClassEditor({ catalog, request, fixedStats, applyClass, onOptimize, onReset, result }: {
  catalog: CatalogDto | null;
  request: OptimizeRequestDto;
  fixedStats: boolean;
  applyClass: (className: string) => void;
  onOptimize: () => void;
  onReset: () => void;
  /** Shown while the query still has the class and level the action chose. */
  result: ClassResult | null;
}) {
  // A profile with class budgets lets Custom stats switch to a class, or the action pick one.
  const noClasses = catalog?.dataManifest.capabilities.classBudget === false;
  const noteId = useId();
  return (
    <div className="editor-body">
      <SearchableSelect
        label="Starting class"
        disabled={noClasses}
        value={request.className}
        options={classOptions(catalog).map((entry) => ({ value: entry.name, label: classLabel(catalog, entry.name) }))}
        onChange={(value) => value && applyClass(value)}
      />
      <div className="editor-actions stacked">
        <button
          type="button"
          onClick={onOptimize}
          disabled={noClasses}
          aria-describedby={noClasses ? noteId : undefined}
          title="Pick the starting class that reaches all eight entered stats at the lowest level"
        >
          <Sparkles size={14} aria-hidden="true" />
          Find lowest-level starting class
        </button>
        <button
          type="button"
          onClick={onReset}
          title={fixedStats ? "Reset all eight stats to 1" : "Reset all eight stats to this class's base values"}
        >
          <RotateCcw size={14} aria-hidden="true" />
          Reset stats
        </button>
      </div>
      <p className="editor-note" id={noteId}>
        {noClasses
          ? "This profile uses the entered stats exactly, so there is no starting class."
          : fixedStats
            ? "Custom stats uses the entered stats exactly. Choose a class to plan by Rune Level."
            : "Changing class keeps your entered stats, raising any below its base values. Reset stats sets all eight to the base values."}
      </p>
      {/* Mounted while empty, so the result is announced when it appears. */}
      <div className="class-result" role="status">
        {result ? (
          <div className="editor-readout">
            <span>Lowest level for these stats</span>
            <strong>{classLabel(catalog, result.className)}, level {result.level}</strong>
          </div>
        ) : null}
      </div>
    </div>
  );
}

export function HandednessEditor({ twoHanding, patchRequest, close }: {
  twoHanding: boolean;
  patchRequest: Patch;
  close: () => void;
}) {
  const noteId = useId();
  return (
    <div className="editor-body">
      <div className="segmented" role="group" aria-label="Handedness" aria-describedby={noteId}>
        {([false, true] as const).map((option) => (
          <button
            key={String(option)}
            type="button"
            className={twoHanding === option ? "active" : ""}
            aria-pressed={twoHanding === option}
            onClick={() => {
              patchRequest({ twoHanding: option });
              close();
            }}
          >
            {handednessLabel(option)}
          </button>
        ))}
      </div>
      <p className="editor-note" id={noteId}>
        Two-handing counts Strength as 1.5x for weapon requirements and scaling, where the weapon allows it.
      </p>
    </div>
  );
}

export function handednessLabel(twoHanding: boolean): string {
  return twoHanding ? "Two-handed" : "One-handed";
}

export function ObjectiveEditor({ objectives, objective, patchRequest, close, onMaxArWithBleed }: {
  objectives: ObjectiveId[];
  objective: ObjectiveId;
  patchRequest: Patch;
  close: () => void;
  /** Ranks by Max AR and opens the minimum bleed field; absent where the profile has no bleed data. */
  onMaxArWithBleed?: () => void;
}) {
  const shortcutHintId = useId();
  const offerShortcut = onMaxArWithBleed && objectives.includes(MIN_AR_OBJECTIVE) && objectives.includes("max_ar_plus_bleed");
  return (
    <div className="editor-body">
      <div className="segmented editor-choices" role="group" aria-label="Ranking objective">
        {objectives.map((option) => (
          <button
            key={option}
            className={objective === option ? "active" : ""}
            type="button"
            aria-pressed={objective === option}
            aria-describedby={`objective-hint-${option}`}
            onClick={() => {
              patchRequest({ objective: option });
              close();
            }}
          >
            {objectiveLabel(option)}
            <small id={`objective-hint-${option}`} aria-hidden="true">{objectiveHint(option)}</small>
          </button>
        ))}
      </div>
      {offerShortcut ? (
        <div className="editor-shortcut">
          <button type="button" className="secondary-button" aria-describedby={shortcutHintId} onClick={onMaxArWithBleed}>
            Max AR with minimum bleed
          </button>
          <small className="editor-note" id={shortcutHintId}>Ranks by AR among builds that reach a bleed buildup you set.</small>
        </div>
      ) : null}
    </div>
  );
}

/** The fields of the Build requirements editor that other controls can focus. */
export const REQUIREMENT_FIELD_IDS = { minBleed: "requirement-min-bleed" } as const;

export function RequirementsEditor({ request, patchRequest, statusBuildup }: {
  request: OptimizeRequestDto;
  patchRequest: Patch;
  /** Whether the profile models bleed buildup. */
  statusBuildup: boolean;
}) {
  const requirements = request.requirements ?? NO_REQUIREMENTS;
  const arAvailable = request.objective === MIN_AR_OBJECTIVE;
  const error = requirementsError(request);
  // The move a stance minimum would use, kept while no minimum is set.
  const [move, setMove] = useState<StanceMoveChoice>(DEFAULT_STANCE_MOVE);
  const stanceMove = requirements.stance ?? move;
  const bleedNoteId = useId();
  const arNoteId = useId();
  const stanceNoteId = useId();
  const errorId = useId();
  const patch = (next: Partial<SearchRequirementsDto>) => patchRequest(requirementsPatch(request, next));
  return (
    <div className="editor-body requirements-editor">
      <p className="editor-note">Search ranks only builds that meet every requirement. 0 means none.</p>
      <label id={REQUIREMENT_FIELD_IDS.minBleed}>
        Minimum bleed buildup
        <DraftNumberInput
          min={0}
          max={MAX_MIN_BLEED_BUILDUP}
          value={requirements.minBleedBuildup ?? 0}
          disabled={!statusBuildup && requirements.minBleedBuildup === null}
          describedBy={bleedNoteId}
          onCommit={(value) => patch({ minBleedBuildup: value || null })}
        />
      </label>
      <small className="editor-note" id={bleedNoteId}>
        {statusBuildup ? "Bleed buildup per hit, as Build detail lists it." : "Unavailable: this profile has no status buildup data."}
      </small>
      <label>
        Minimum AR
        <DraftNumberInput
          min={0}
          max={MAX_MIN_AR}
          value={requirements.minAr ?? 0}
          // A minimum set before the objective changed stays editable, so it can be removed.
          disabled={!arAvailable && requirements.minAr === null}
          describedBy={[arNoteId, error ? errorId : null].filter(Boolean).join(" ")}
          onCommit={(value) => patch({ minAr: value || null })}
        />
      </label>
      <small className="editor-note" id={arNoteId}>
        {arAvailable ? "Total attack rating." : `Available with ${objectiveLabel(MIN_AR_OBJECTIVE)}, where AR is the ranking score.`}
      </small>
      {error ? <p className="editor-error" id={errorId} role="alert">{error}. Set it to 0 or rank by {objectiveLabel(MIN_AR_OBJECTIVE)}.</p> : null}
      <div className="editor-pair">
        <label>
          Stance move
          <select
            value={stanceMoveKey(stanceMove)}
            onChange={(event) => {
              const next = stanceMoveFromKey(event.target.value);
              if (!next) return;
              setMove(next);
              if (requirements.stance) patch({ stance: { ...next, min: requirements.stance.min } });
            }}
          >
            {STANCE_MOVE_OPTIONS.map((option) => <option key={stanceMoveKey(option)} value={stanceMoveKey(option)}>{option.label}</option>)}
          </select>
        </label>
        <label>
          Minimum stance
          <DraftNumberInput
            min={0}
            max={MAX_MIN_STANCE}
            value={requirements.stance?.min ?? 0}
            // Some moves list fractional stance damage, such as 10.175.
            decimals={3}
            describedBy={stanceNoteId}
            onCommit={(value) => patch({ stance: value ? { stanceMove: stanceMove.stanceMove, twoHanded: stanceMove.twoHanded, min: value } : null })}
          />
        </label>
      </div>
      <small className="editor-note" id={stanceNoteId}>Listed stance damage of the move with every hit landing. Weapons that list none are left out.</small>
      <button
        type="button"
        className="editor-reset"
        disabled={requirementsAreEmpty(request.requirements)}
        onClick={() => patchRequest(requirementsPatch(request, null))}
      >
        <RotateCcw size={14} aria-hidden="true" />
        Clear all requirements
      </button>
    </div>
  );
}

export function LoadoutEditor({ catalog, request, patchRequest, runner, loadoutSelectionRevision, separateUpgradeCaps }: {
  catalog: CatalogDto | null;
  request: OptimizeRequestDto;
  patchRequest: Patch;
  runner: SearchRunner;
  loadoutSelectionRevision: number;
  separateUpgradeCaps: boolean;
}) {
  const typeDimension = catalog?.filterDimensions.find((dimension) => dimension.id === "weapon_type");
  const affinityDimension = catalog?.filterDimensions.find((dimension) => dimension.id === "affinity");
  const legacyTypeLabel = catalog?.weaponTypeOptions.find((entry) => entry.key === request.weaponTypeKey)?.label
    ?? request.weaponTypeKey;
  const selectedTypeIds = selectedFilterIds(typeDimension, request.filters.entries, legacyTypeLabel);
  const selectedAffinityIds = selectedFilterIds(affinityDimension, request.filters.entries, request.affinity);
  const excludedTypeIds = selectedFilterIds(typeDimension, request.filters.entries, null, "exclude");
  const excludedAffinityIds = selectedFilterIds(affinityDimension, request.filters.entries, null, "exclude");
  const selectedAffinityNames = affinityDimension?.options
    .filter((option) => selectedAffinityIds.includes(option.id))
    .map((option) => option.label) ?? [];
  const aowAffinity = selectedAffinityNames.length === 1 ? selectedAffinityNames[0] : request.affinity;
  const filtersActive = weaponFiltersActive(request);
  const typeOptions = typeDimension?.options.map((option) => ({ value: option.id, label: option.label, count: option.count })) ?? [];
  const typeLabels = (ids: string[]) => typeOptions.filter((option) => ids.includes(option.value)).map((option) => option.label);
  // Ranked rows are the only place the browser learns a weapon's type.
  const knownWeaponType = useDesktopStore((state) => request.weaponName
    ? state.rows.find((row) => row.weaponName === request.weaponName)?.weaponTypeName
      ?? (state.selected?.weaponName === request.weaponName ? state.selected.weaponTypeName : undefined)
    : undefined);
  const typeConflict = request.weaponName
    ? weaponTypeConflict(knownWeaponType, typeOptions.map((option) => option.label), typeLabels(selectedTypeIds), typeLabels(excludedTypeIds))
    : null;
  const conflictId = useId();
  return (
    <PickerViews
      className="editor-body editor-grid"
      pickers={[
        {
          key: "type",
          label: "Weapon type",
          emptyLabel: "Any weapon type",
          values: selectedTypeIds,
          excludedValues: excludedTypeIds,
          options: typeOptions,
          // The chosen weapon and skill stay; a type filter that leaves the weapon out says so below.
          onChange: (values, excludedValues) => patchRequest({
            weaponTypeKey: null,
            filters: { version: 1, entries: replaceFilterEntries(request.filters.entries, "weapon_type", values, excludedValues) },
          }),
        },
        {
          key: "affinity",
          label: "Affinity",
          emptyLabel: "Any affinity",
          values: selectedAffinityIds,
          excludedValues: excludedAffinityIds,
          options: affinityDimension?.options.map((option) => ({ value: option.id, label: option.label, count: option.count })) ?? [],
          onChange: (values, excludedValues) => patchRequest({
            affinity: null,
            aowName: null,
            filters: { version: 1, entries: replaceFilterEntries(request.filters.entries, "affinity", values, excludedValues) },
          }),
        },
      ]}
    >
      {(field) => <>
        <SearchableSelect
          label="Weapon"
          value={request.weaponName}
          placeholder="Any weapon"
          options={[openOption(), ...(catalog?.weaponNames ?? []).map((name) => ({ value: name, label: name }))]}
          onChange={(weaponName) => {
            patchRequest(weaponPatch(request, weaponName));
            runner.markManualWeapon();
          }}
        />
        {field("type")}
        {field("affinity")}
        <AowSelect
          label="Ash of War"
          profileId={request.profileId}
          weaponName={request.weaponName}
          affinity={aowAffinity}
          catalogNames={catalog?.aowNames}
          value={request.aowName}
          onChange={(aowName) => patchRequest({ aowName })}
          defaultNativeSkill={loadoutSelectionRevision === runner.manualWeaponPickRevision}
          onWeaponResolved={runner.clearManualWeapon}
        />
        {typeConflict ? (
          <div className="editor-span loadout-conflict" role="status">
            <p className="editor-note" id={conflictId}>
              {typeConflict === "conflict"
                ? `${request.weaponName} is a ${knownWeaponType}, which the weapon type filter leaves out, so Search will find nothing.`
                : `${request.weaponName} stays chosen. If the weapon type filter leaves its type out, Search will find nothing.`}
            </p>
            <button
              type="button"
              className="secondary-button"
              aria-describedby={conflictId}
              onClick={() => patchRequest({ weaponName: null, aowName: null })}
            >
              Clear weapon and skill
            </button>
          </div>
        ) : null}
        {separateUpgradeCaps ? (
          <ReinforcementChoices
            name="Reinforcement"
            values={catalog?.somberFilters ?? REINFORCEMENT_VALUES}
            value={request.somberFilter}
            onChange={(somberFilter) => patchRequest({ somberFilter })}
          />
        ) : null}
        <button
          type="button"
          className="editor-reset"
          disabled={!filtersActive}
          onClick={() => patchRequest(resetWeaponFiltersPatch(request))}
        >
          <RotateCcw size={14} aria-hidden="true" />
          Reset weapon filters
        </button>
      </>}
    </PickerViews>
  );
}

/**
 * Whether a chosen weapon survives the weapon type filter: "conflict" when its known type is
 * left out, "unknown" when a filter is set but the type is not known (or not a catalog label).
 */
export function weaponTypeConflict(
  weaponType: string | undefined,
  catalogTypes: readonly string[],
  included: readonly string[],
  excluded: readonly string[],
): "conflict" | "unknown" | null {
  if (!included.length && !excluded.length) return null;
  if (!weaponType || !catalogTypes.includes(weaponType)) return "unknown";
  const leftOut = excluded.includes(weaponType) || (included.length > 0 && !included.includes(weaponType));
  return leftOut ? "conflict" : null;
}

export function UpgradeEditor({ request, patchRequest, separateUpgradeCaps, standardUpgradeLimit, somberUpgradeLimit, weaponProfile }: {
  request: OptimizeRequestDto;
  patchRequest: Patch;
  separateUpgradeCaps: boolean;
  standardUpgradeLimit: number;
  somberUpgradeLimit: number;
  weaponProfile: WeaponProfileDto | null;
}) {
  const unifiedNoteId = useId();
  return (
    <div className="editor-body">
      {separateUpgradeCaps ? (
        <div className="editor-pair">
          <label>
            Standard upgrade
            <DraftNumberInput
              min={0}
              max={standardUpgradeLimit}
              value={request.standardMaxUpgrade}
              onCommit={(standardMaxUpgrade) => patchRequest({ standardMaxUpgrade })}
            />
          </label>
          <label>
            Somber upgrade
            <DraftNumberInput
              min={0}
              max={somberUpgradeLimit}
              value={request.somberMaxUpgrade}
              onCommit={(somberMaxUpgrade) => patchRequest({ somberMaxUpgrade })}
            />
          </label>
        </div>
      ) : (
        <>
          <label>
            Weapon upgrade
            <DraftNumberInput
              min={0}
              max={standardUpgradeLimit}
              value={request.standardMaxUpgrade}
              describedBy={unifiedNoteId}
              onCommit={(upgrade) => patchRequest(upgradeCapPatch(separateUpgradeCaps, false, upgrade))}
            />
          </label>
          <small className="editor-note" id={unifiedNoteId}>Convergence uses one +0 to +{standardUpgradeLimit} reinforcement path for every weapon.</small>
        </>
      )}
      <div className="segmented" role="group" aria-label="Upgrade search policy">
        <button
          type="button"
          className={request.exactUpgrade ? "active" : ""}
          aria-pressed={request.exactUpgrade}
          onClick={() => patchRequest({ exactUpgrade: true })}
        >
          Use exact levels
        </button>
        <button
          type="button"
          className={!request.exactUpgrade ? "active" : ""}
          aria-pressed={!request.exactUpgrade}
          onClick={() => patchRequest({ exactUpgrade: false })}
        >
          Explore up to caps
        </button>
      </div>
      <div className="editor-readout">
        <span>
          {separateUpgradeCaps
            ? weaponProfile ? weaponProfile.isSomber ? "Selected Somber cap" : "Selected Standard cap" : "Profile upgrade limits"
            : "Selected Convergence cap"}
        </span>
        {/* With no weapon chosen, both paths apply: neither limit alone describes the search. */}
        <strong>
          {request.weaponName && !weaponProfile ? "Unavailable"
            : weaponProfile ? `+${weaponProfile.maxUpgrade}`
            : separateUpgradeCaps ? `+${standardUpgradeLimit} standard / +${somberUpgradeLimit} somber`
            : `+${standardUpgradeLimit}`}
        </strong>
      </div>
      <p className="editor-note">
        {request.exactUpgrade
          ? "Only the entered reinforcement levels are ranked."
          : "Every reinforcement level from zero to each cap is eligible."}
      </p>
    </div>
  );
}

export function ScalingEditor({ request, patchRequest, attackMultipliers }: {
  request: OptimizeRequestDto;
  patchRequest: Patch;
  /** The profile's per-level table from the native rules. */
  attackMultipliers: readonly number[];
}) {
  const attack = attackMultipliers[request.scadutreeLevel];
  return (
    <div className="editor-body">
      <label className="toggle-line" title="Apply Shadow of the Erdtree Scadutree Blessing attack scaling">
        <input
          type="checkbox"
          checked={request.dlcScaling}
          onChange={(event) => patchRequest({ dlcScaling: event.target.checked })}
        />
        DLC scaling
      </label>
      {/* The level only exists while DLC scaling is on, so nothing looks editable that is not. */}
      {request.dlcScaling ? (
        <label>
          Scadutree Blessing level
          <DraftNumberInput
            min={0}
            max={attackMultipliers.length - 1}
            value={request.scadutreeLevel}
            onCommit={(scadutreeLevel) => patchRequest({ scadutreeLevel })}
          />
        </label>
      ) : (
        <div className="editor-readout">
          <span>Scadutree Blessing</span>
          <strong>Off</strong>
          <small>Turn on DLC scaling to set the blessing level.</small>
        </div>
      )}
      {request.dlcScaling && attack !== undefined ? (
        <div className="editor-readout" title="Outgoing damage multiplier and equivalent incoming damage reduction from the selected blessing level">
          <span>Shadow Realm</span>
          <strong>Deal {attack.toFixed(2)}x damage, take {(1 / attack).toFixed(3)}x</strong>
          <small>{((1 - 1 / attack) * 100).toFixed(1)}% less damage taken</small>
        </div>
      ) : null}
    </div>
  );
}

export function ResultsEditor({ request, patchRequest }: {
  request: OptimizeRequestDto;
  patchRequest: Patch;
}) {
  const noteId = useId();
  return (
    <div className="editor-body">
      <label>
        Top results
        <DraftNumberInput
          min={1}
          max={50}
          value={request.topK}
          onCommit={(topK) => patchRequest({ topK })}
        />
      </label>
      <div className="segmented" role="group" aria-label="Result grouping" aria-describedby={noteId}>
        {(["automatic", "weapon", "loadout"] as const).map((grouping) => (
          <button
            type="button"
            key={grouping}
            className={request.resultGrouping === grouping ? "active" : ""}
            aria-pressed={request.resultGrouping === grouping}
            onClick={() => patchRequest({ resultGrouping: grouping })}
          >
            {groupingLabel(grouping)}
          </button>
        ))}
      </div>
      <p className="editor-note" id={noteId}>
        {request.resultGrouping === "automatic"
          ? "Auto keeps one row per weapon; switches to per loadout once a weapon is chosen."
          : request.resultGrouping === "weapon"
            ? "Keeps only the single highest-scoring setup for each weapon."
            : "Ranks every legal weapon, affinity, skill, and upgrade setup."}
      </p>
    </div>
  );
}

export function LimitsEditor({ request, patchRequest, fixedStats, lockedStatMode, exactLocksActive, onClearLocks }: {
  request: OptimizeRequestDto;
  patchRequest: Patch;
  fixedStats: boolean;
  lockedStatMode: boolean;
  exactLocksActive: boolean;
  onClearLocks: () => void;
}) {
  const setLockedStatMode = useDesktopStore((state) => state.setLockedStatMode);
  const savedCoverageFilters = request.filters.entries.filter((entry) => entry.dimension === "coverage");
  const minimumsId = useId();
  const exactId = useId();
  const exactNoteId = useId();
  const pinned = COMBAT_STATS.filter((stat) => request[stat.lock] !== null);
  const locksExist = !fixedStats && hasCombatStatLocks(request);
  // With nothing pinned the toggle would search exactly as without it, so it waits for a pin.
  const toggleDisabled = fixedStats || (!locksExist && !lockedStatMode);
  return (
    <div className="editor-body">
      <section className="limits-group" aria-labelledby={minimumsId}>
        <h3 id={minimumsId}>Minimum stats</h3>
        <p className="editor-note">
          {fixedStats
            ? "Fixed-stat mode uses your entered combat stats directly."
            : "Floors for STR–ARC optimization. 0 means no minimum."}
        </p>
        <div className="editor-floors">
          {COMBAT_STATS.map(({ label, minimum: key }) => (
            <label key={key}>
              <span><span className="sr-only">Minimum </span>{label}</span>
              <DraftNumberInput
                min={0}
                max={99}
                value={request[key]}
                onCommit={(value) => patchRequest({ [key]: value })}
              />
            </label>
          ))}
        </div>
      </section>
      <section className="limits-group" aria-labelledby={exactId}>
        <h3 id={exactId}>Exact stats</h3>
        <p className="editor-note" id={exactNoteId}>
          {fixedStats
            ? "Search uses the entered combat stats exactly."
            : "Keep pinned combat stats fixed with no respec."}
        </p>
        {fixedStats ? null : (
          <button
            type="button"
            className="secondary-button"
            title="Rank weapons for the STR, DEX, INT, FAI and ARC you entered, with no respec"
            onClick={() => {
              patchRequest(statLocksAt(request));
              setLockedStatMode(true);
            }}
          >
            Lock entered stats
          </button>
        )}
        <label className="toggle-line" title="Search with the pinned stats">
          <input
            type="checkbox"
            checked={fixedStats || lockedStatMode}
            disabled={toggleDisabled}
            aria-describedby={exactNoteId}
            onChange={(event) => setLockedStatMode(event.target.checked)}
          />
          {fixedStats ? "Use entered combat stats exactly" : "Use exact stats"}
        </label>
        {fixedStats ? (
          <div className="editor-readout">
            <span>Entered stats</span>
            <strong>{statLine(request, " ")}</strong>
          </div>
        ) : pinned.length ? (
          <>
            <ul className="pinned-stats" aria-label="Pinned stats">
              {pinned.map((stat) => (
                <li key={stat.key}><span>{stat.label}</span> <strong>{request[stat.lock]}</strong></li>
              ))}
            </ul>
            <p className="editor-note">
              {exactLocksActive
                ? "Changing class or loadout keeps these exact stats and may leave no legal build."
                : "Pinned but not used until Use exact stats is on."}
            </p>
          </>
        ) : (
          <p className="editor-note pinned-empty">No stats are pinned.</p>
        )}
        {locksExist ? (
          <button className="secondary-button" type="button" onClick={onClearLocks}>
            Clear exact stats
          </button>
        ) : null}
      </section>
      {savedCoverageFilters.length > 0 ? (
        <section className="editor-section" aria-label="Saved profile filters">
          <strong>Saved profile filters</strong>
          <p className="editor-note">
            These saved filters apply to the whole profile, not individual weapons or skills.
            Excluding a supported capability excludes every result.
          </p>
          <ul>
            {savedCoverageFilters.map((entry) => (
              <li key={`${entry.mode}:${entry.id}`}>
                {entry.mode === "exclude" ? "Exclude" : "Include"} {entry.id.replace("coverage:", "").replaceAll("-", " ")}
              </li>
            ))}
          </ul>
          <button type="button" onClick={() => patchRequest({
            filters: { version: 1, entries: request.filters.entries.filter((entry) => entry.dimension !== "coverage") },
          })}>
            Remove saved profile filters
          </button>
        </section>
      ) : null}
    </div>
  );
}

// One readable line for the Loadout token: what is searched, then any narrowing.
export function loadoutSummary(catalog: CatalogDto | null, request: OptimizeRequestDto): string {
  const labels = (dimensionId: string, mode: "include" | "exclude") => {
    const dimension = catalog?.filterDimensions.find((entry) => entry.id === dimensionId);
    const ids = new Set(request.filters.entries
      .filter((entry) => entry.dimension === dimensionId && entry.mode === mode)
      .map((entry) => entry.id));
    return dimension?.options.filter((option) => ids.has(option.id)).map((option) => option.label) ?? [];
  };
  const types = labels("weapon_type", "include");
  const affinities = labels("affinity", "include");
  const excluded = labels("weapon_type", "exclude").length + labels("affinity", "exclude").length;
  const legacyType = catalog?.weaponTypeOptions.find((entry) => entry.key === request.weaponTypeKey)?.label ?? request.weaponTypeKey;
  const parts = [
    request.weaponName ?? (types.length ? types.join(" + ") : legacyType ?? "Any weapon"),
    request.affinity ?? (affinities.length === 1 ? affinities[0] : affinities.length ? `${affinities.length} affinities` : null),
    request.aowName,
    request.somberFilter !== "all" ? reinforcementLabel(request.somberFilter) : null,
    excluded ? `${excluded} excluded` : null,
  ];
  return parts.filter(Boolean).join(", ");
}

export function groupingLabel(grouping: OptimizeRequestDto["resultGrouping"]): string {
  return grouping === "automatic" ? "Auto" : grouping === "weapon" ? "Per weapon" : "Per loadout";
}

function weaponFiltersActive(request: OptimizeRequestDto): boolean {
  return Boolean(
    request.weaponTypeKey
    || request.weaponName
    || request.affinity
    || request.aowName
    || request.somberFilter !== "all"
    || request.filters.entries.some((entry) => entry.dimension !== "coverage"),
  );
}

// Choosing a weapon clears type and affinity filters that could exclude it.
export function weaponPatch(request: OptimizeRequestDto, weaponName: string | null): Partial<OptimizeRequestDto> {
  return {
    weaponName,
    weaponTypeKey: null,
    affinity: null,
    aowName: null,
    filters: { version: 1, entries: clearTypeAndAffinityFilters(request.filters.entries) },
  };
}

export function resetWeaponFiltersPatch(request: OptimizeRequestDto): Partial<OptimizeRequestDto> {
  return {
    weaponTypeKey: null,
    weaponName: null,
    affinity: null,
    aowName: null,
    somberFilter: "all",
    filters: {
      version: 1,
      entries: request.filters.entries.filter((entry) => entry.dimension === "coverage"),
    },
  };
}
