import { ArrowLeft, ChevronRight } from "lucide-react";
import { ReactNode, useEffect, useId, useMemo, useRef, useState } from "react";

export interface SelectOption {
  value: string | null;
  label: string;
}

export interface MultiSelectOption {
  value: string;
  label: string;
  count?: number;
}

export function SearchableSelect({
  label,
  value,
  options,
  onChange,
  disabled,
  placeholder = "Open",
}: {
  label: string;
  value: string | null;
  options: SelectOption[];
  onChange: (value: string | null) => void;
  disabled?: boolean;
  placeholder?: string;
}) {
  const id = useId();
  const [query, setQuery] = useState("");
  const [open, setOpen] = useState(false);
  const activeOptionRef = useRef<HTMLButtonElement | null>(null);
  // Opened with nothing typed, the list rests on the current value (or on none when it is past
  // the shown options), so Enter alone keeps that value.
  const restingIndex = options.slice(0, 80).findIndex((option) => option.value === value);
  const [activeIndex, setActiveIndex] = useState(restingIndex);
  const selectedLabel =
    options.find((option) => option.value === value)?.label ?? (value ?? "");
  const shownValue = open && !disabled ? query : selectedLabel;
  const matching = useMemo(() => {
    const needle = query.trim().toLocaleLowerCase();
    if (!needle) {
      return options;
    }
    return options
      .filter((option) => option.label.toLocaleLowerCase().includes(needle));
  }, [options, query]);
  const filtered = matching.slice(0, 80);
  const resultStatus = matching.length === 0
    ? "No matches"
    : matching.length > filtered.length
      ? `Showing ${filtered.length} of ${matching.length} matches. Type to narrow the list.`
      : `${matching.length} ${matching.length === 1 ? "match" : "matches"}`;

  const active = activeIndex < 0 ? undefined : filtered[Math.min(activeIndex, filtered.length - 1)];

  useEffect(() => {
    if (open) activeOptionRef.current?.scrollIntoView({ block: "nearest" });
  }, [activeIndex, open, query]);

  // Disabling closes the list and forgets the typed query, during render rather than after it.
  const [wasDisabled, setWasDisabled] = useState(disabled);
  if (wasDisabled !== disabled) {
    setWasDisabled(disabled);
    if (disabled) {
      setOpen(false);
      setQuery("");
      setActiveIndex(0);
    }
  }

  function choose(option: SelectOption | undefined) {
    if (!option) {
      return;
    }
    if (option.value !== value) onChange(option.value);
    setOpen(false);
    setQuery("");
    setActiveIndex(0);
  }

  function commitTypedValue() {
    const typed = query.trim();
    if (!typed) {
      return;
    }
    const exact = options.find(
      (option) => option.label.toLocaleLowerCase() === typed.toLocaleLowerCase(),
    );
    if (exact) {
      choose(exact);
    }
  }

  return (
    <div className="searchable-select">
      <label htmlFor={`${id}-input`}>{label}</label>
      <input
        id={`${id}-input`}
        role="combobox"
        aria-autocomplete="list"
        aria-expanded={open && !disabled}
        aria-controls={open && !disabled ? `${id}-listbox` : undefined}
        aria-describedby={`${id}-status`}
        aria-activedescendant={open && !disabled && active ? `${id}-option-${Math.min(activeIndex, filtered.length - 1)}` : undefined}
        disabled={disabled}
        value={shownValue}
        placeholder={placeholder}
        onBlur={() => {
          if (open) commitTypedValue();
          setOpen(false);
          setQuery("");
          setActiveIndex(0);
        }}
        onChange={(event) => {
          setQuery(event.target.value);
          setOpen(true);
          setActiveIndex(0);
        }}
        onFocus={() => {
          setOpen(true);
          setQuery("");
          setActiveIndex(restingIndex);
        }}
        onKeyDown={(event) => {
          // A closed list lets Escape reach the surrounding editor so it can dismiss.
          if (event.key === "Escape" && open) {
            event.preventDefault();
            setOpen(false);
            setQuery("");
            setActiveIndex(0);
            return;
          }
          if (event.key === "ArrowDown" || event.key === "ArrowUp") {
            event.preventDefault();
            setOpen(true);
            const direction = event.key === "ArrowDown" ? 1 : -1;
            setActiveIndex((current) => {
              const count = Math.max(filtered.length, 1);
              return current < 0 && direction < 0 ? count - 1 : (current + direction + count) % count;
            });
            return;
          }
          if (event.key === "Enter") {
            event.preventDefault();
            if (!open) return;
            const exact = filtered.find(
              (option) => option.label.toLocaleLowerCase() === query.trim().toLocaleLowerCase(),
            );
            const typed = query.trim() ? filtered.find((option) => option.value !== null) ?? filtered[0] : undefined;
            const chosen = exact ?? active ?? typed;
            if (chosen) choose(chosen);
            else setOpen(false);
            return;
          }
          if (event.key === "Tab") {
            commitTypedValue();
            setOpen(false);
            setQuery("");
            setActiveIndex(0);
          }
        }}
      />
      {open && !disabled ? (
        <div className="select-menu">
          <div id={`${id}-listbox`} role="listbox" aria-label={label}>
            {filtered.map((option, index) => (
              <button
                key={`${option.value ?? "open"}-${option.label}`}
                id={`${id}-option-${index}`}
                ref={index === Math.min(activeIndex, filtered.length - 1) ? activeOptionRef : undefined}
                role="option"
                aria-selected={option.value === value}
                className={index === activeIndex ? "active" : undefined}
                type="button"
                tabIndex={-1}
                onMouseDown={(event) => event.preventDefault()}
                onMouseEnter={() => setActiveIndex(index)}
                onClick={() => {
                  choose(option);
                }}
              >
                {option.label}
              </button>
            ))}
          </div>
          {/* Shown in the menu; screen readers hear the status outside the listbox instead. */}
          {filtered.length === 0 ? <span aria-hidden="true">No matches</span> : null}
          <small className="select-status" aria-hidden="true">{resultStatus}</small>
        </div>
      ) : null}
      <span id={`${id}-status`} className="sr-only" role="status">{open && !disabled ? resultStatus : `${options.length} options`}</span>
    </div>
  );
}

export function openOption(label = "Any weapon"): SelectOption {
  return { value: null, label };
}

/** One include/exclude filter that opens as its own view inside an editor. */
export interface MultiSelectSpec {
  key: string;
  label: string;
  /** Shown when nothing is included or excluded, saying what the search does then. */
  emptyLabel: string;
  values: string[];
  excludedValues: string[];
  options: MultiSelectOption[];
  onChange: (values: string[], excludedValues: string[]) => void;
}

export type FilterMode = "include" | "exclude" | null;

/** Pressing a row's active choice again clears it; pressing the other choice switches to it. */
export function nextFilterSelection(
  options: readonly MultiSelectOption[],
  values: readonly string[],
  excludedValues: readonly string[],
  value: string,
  pressed: "include" | "exclude",
): [string[], string[]] {
  const included = new Set(values);
  const excluded = new Set(excludedValues);
  const current: FilterMode = included.has(value) ? "include" : excluded.has(value) ? "exclude" : null;
  included.delete(value);
  excluded.delete(value);
  if (current !== pressed) (pressed === "include" ? included : excluded).add(value);
  return [
    options.filter((option) => included.has(option.value)).map((option) => option.value),
    options.filter((option) => excluded.has(option.value)).map((option) => option.value),
  ];
}

/** "Katana, Great Katana" and "Excluding Colossal Sword", or the empty label when neither applies. */
export function filterSelectionSummary(spec: Pick<MultiSelectSpec, "emptyLabel" | "values" | "excludedValues" | "options">): {
  included: string | null;
  excluded: string | null;
  empty: string | null;
} {
  const names = (ids: readonly string[]) => spec.options
    .filter((option) => ids.includes(option.value))
    .map((option) => option.label)
    .join(", ");
  const included = names(spec.values) || null;
  const excluded = names(spec.excludedValues);
  return {
    included,
    excluded: excluded ? `Excluding ${excluded}` : null,
    empty: included || excluded ? null : spec.emptyLabel,
  };
}

function SelectionSummary({ spec }: { spec: MultiSelectSpec }) {
  const summary = filterSelectionSummary(spec);
  return (
    <>
      {summary.empty ? <span>{summary.empty}</span> : null}
      {summary.included ? <span>{summary.included}</span> : null}
      {summary.excluded ? <span className="multi-select-excluded">{summary.excluded}</span> : null}
    </>
  );
}

// An editor whose include/exclude filters each open as a full view in place of the editor's
// fields, with Back (or Escape) returning to the field that opened it.
export function PickerViews({ className, pickers, children }: {
  className: string;
  pickers: MultiSelectSpec[];
  children: (field: (key: string) => ReactNode) => ReactNode;
}) {
  const id = useId();
  const host = useRef<HTMLDivElement>(null);
  const [openKey, setOpenKey] = useState<string | null>(null);
  const returnFocusTo = useRef<string | null>(null);
  const open = pickers.find((picker) => picker.key === openKey) ?? null;
  const triggerId = (key: string) => `${id}-${key}-trigger`;

  // Closing the surrounding editor also leaves the picker, so it reopens on its fields.
  useEffect(() => {
    const popover = host.current?.closest("[popover]");
    if (!popover) return;
    const onToggle = (event: Event) => {
      if ((event as ToggleEvent).newState !== "closed") return;
      returnFocusTo.current = null;
      setOpenKey(null);
    };
    popover.addEventListener("toggle", onToggle);
    return () => popover.removeEventListener("toggle", onToggle);
  }, []);

  useEffect(() => {
    if (openKey !== null || returnFocusTo.current === null) return;
    document.getElementById(triggerId(returnFocusTo.current))?.focus();
    returnFocusTo.current = null;
  });

  function field(key: string) {
    const spec = pickers.find((picker) => picker.key === key);
    if (!spec) return null;
    return (
      <div className="multi-select-field" key={key}>
        <span className="field-label" id={`${id}-${key}-label`}>{spec.label}</span>
        <button
          type="button"
          className="multi-select-trigger"
          id={triggerId(key)}
          aria-labelledby={`${id}-${key}-label ${triggerId(key)}`}
          onClick={() => setOpenKey(key)}
        >
          <span className="multi-select-summary"><SelectionSummary spec={spec} /></span>
          <ChevronRight size={15} aria-hidden="true" />
        </button>
      </div>
    );
  }

  return (
    <div ref={host} className="picker-host">
      <div className={className} hidden={open !== null}>{children(field)}</div>
      {open ? (
        <MultiSelectPicker
          key={open.key}
          spec={open}
          onBack={() => {
            returnFocusTo.current = open.key;
            setOpenKey(null);
          }}
        />
      ) : null}
    </div>
  );
}

function MultiSelectPicker({ spec, onBack }: { spec: MultiSelectSpec; onBack: () => void }) {
  const id = useId();
  const search = useRef<HTMLInputElement>(null);
  const [query, setQuery] = useState("");
  const { label, options, values, excludedValues, onChange } = spec;
  const matching = useMemo(() => {
    const needle = query.trim().toLocaleLowerCase();
    return options.filter((option) => !needle || option.label.toLocaleLowerCase().includes(needle));
  }, [options, query]);
  const hasSelection = values.length > 0 || excludedValues.length > 0;

  useEffect(() => {
    search.current?.focus();
  }, []);

  function choose(value: string, pressed: "include" | "exclude") {
    onChange(...nextFilterSelection(options, values, excludedValues, value, pressed));
  }

  return (
    <div
      className="picker-view"
      role="group"
      aria-labelledby={`${id}-title`}
      // A click on a row name keeps focus here, so Escape still returns to the editor.
      tabIndex={-1}
      onKeyDown={(event) => {
        // Escape leaves the picker for the editor instead of closing the editor.
        if (event.key !== "Escape") return;
        event.preventDefault();
        event.stopPropagation();
        onBack();
      }}
    >
      <div className="picker-head">
        <button type="button" className="secondary-button picker-back" onClick={onBack}>
          <ArrowLeft size={14} aria-hidden="true" />
          Back
        </button>
        <h3 id={`${id}-title`}>{label}</h3>
      </div>
      <p className="picker-summary" aria-live="polite"><SelectionSummary spec={spec} /></p>
      <input
        ref={search}
        type="search"
        aria-label={`Search ${label.toLocaleLowerCase()}`}
        aria-describedby={`${id}-count`}
        value={query}
        placeholder={`Search ${label.toLocaleLowerCase()}`}
        onChange={(event) => setQuery(event.target.value)}
      />
      <ul className="picker-options" aria-label={label}>
        {matching.map((option) => {
          const mode: FilterMode = values.includes(option.value) ? "include" : excludedValues.includes(option.value) ? "exclude" : null;
          return (
            // The whole row includes or clears on click; its two buttons are the keyboard path.
            <li
              key={option.value}
              data-mode={mode ?? "none"}
              onClick={(event) => {
                if (!(event.target as Element).closest("button")) choose(option.value, mode === "exclude" ? "exclude" : "include");
              }}
            >
              <span className="picker-option-name">
                {option.label}
                {mode === "exclude" ? <span className="picker-option-state">Excluded</span> : null}
              </span>
              {option.count === undefined ? null : <small className="picker-option-count">{option.count.toLocaleString()}</small>}
              <span className="picker-option-actions" role="group" aria-label={option.label}>
                <button
                  type="button"
                  className="picker-include"
                  aria-label={`Include ${option.label}`}
                  aria-pressed={mode === "include"}
                  onClick={() => choose(option.value, "include")}
                >
                  Include
                </button>
                <button
                  type="button"
                  className="picker-exclude"
                  aria-label={`Exclude ${option.label}`}
                  aria-pressed={mode === "exclude"}
                  onClick={() => choose(option.value, "exclude")}
                >
                  Exclude
                </button>
              </span>
            </li>
          );
        })}
      </ul>
      {matching.length === 0 ? <p className="editor-note">No matches</p> : null}
      <div className="picker-footer">
        <small id={`${id}-count`}>{matching.length} {matching.length === 1 ? "match" : "matches"}</small>
        {hasSelection ? (
          <button type="button" className="secondary-button" onClick={() => onChange([], [])}>Clear selections</button>
        ) : null}
      </div>
    </div>
  );
}
