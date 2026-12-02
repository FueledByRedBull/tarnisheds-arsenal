import { KeyboardEvent, useEffect, useId, useRef, useState } from "react";
import { announce } from "../../lib/announce";
import { flashChanged } from "../../lib/motion";
import { clamp } from "../../lib/session";

// Commits on Enter, blur, or after a short idle pause, so typing "40" never searches with "4".
export function DraftNumberInput({
  value,
  min,
  max,
  onCommit,
  description,
  describedBy,
  disabled,
  decimals = 0,
}: {
  value: number;
  min: number;
  max: number;
  onCommit: (value: number) => void;
  /** Read by screen readers after the name, e.g. a shortfall shown only as colour and a tooltip. */
  description?: string;
  /** Ids of visible elements that explain this input, read after its range. */
  describedBy?: string;
  disabled?: boolean;
  /** Decimal places a value may have; whole numbers only by default. */
  decimals?: number;
}) {
  const [draft, setDraft] = useState(String(value));
  const [syncedValue, setSyncedValue] = useState(value);
  if (syncedValue !== value) {
    setSyncedValue(value);
    setDraft(String(value));
  }
  const idleCommit = useRef<number | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const shownValue = useRef(value);
  const descriptionId = useId();
  const rangeId = useId();
  const rangeText = `Allowed ${min} to ${max}`;
  // A draft outside the range is marked until it is committed (limited) or replaced.
  const typed = parseDraft(draft, decimals);
  const outOfRange = draft.trim() !== "" && (Number.isNaN(typed) || typed < min || typed > max);

  function clearIdleCommit() {
    if (idleCommit.current !== null) {
      window.clearTimeout(idleCommit.current);
      idleCommit.current = null;
    }
  }

  useEffect(() => {
    clearIdleCommit();
    // A value changed from elsewhere (class, palette, undo) flashes; typing here does not.
    if (shownValue.current !== value && document.activeElement !== input.current) flashChanged(input.current);
    shownValue.current = value;
  }, [value]);

  useEffect(() => () => clearIdleCommit(), []);

  function commit(raw: string) {
    clearIdleCommit();
    const parsed = parseDraft(raw, decimals);
    if (Number.isNaN(parsed)) {
      setDraft(String(value));
      const kind = decimals ? `a number with at most ${decimals} decimal places` : "a whole number";
      announce(`Not ${kind} between ${min} and ${max}; kept ${value}`);
      return;
    }
    const next = clamp(parsed, min, max);
    setDraft(String(next));
    if (next !== parsed) announce(`Limited to ${next} (allowed ${min}-${max})`);
    if (next !== value) {
      // Already on screen: committing (and the blur after Enter) must not flash it as news.
      shownValue.current = next;
      onCommit(next);
    }
  }

  function handleKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (event.key === "Enter") {
      commit(event.currentTarget.value);
      event.currentTarget.blur();
    }
  }

  return (
    <>
    <input
      ref={input}
      type="number"
      aria-describedby={[description ? descriptionId : null, rangeId, describedBy].filter(Boolean).join(" ")}
      aria-invalid={outOfRange || undefined}
      disabled={disabled}
      min={min}
      max={max}
      step={decimals ? 10 ** -decimals : undefined}
      value={draft}
      onBlur={(event) => commit(event.target.value)}
      onChange={(event) => {
        const next = event.target.value;
        clearIdleCommit();
        setDraft(next);
        const parsed = parseDraft(next, decimals);
        if (!Number.isNaN(parsed) && parsed >= min && parsed <= max && parsed !== value) {
          idleCommit.current = window.setTimeout(() => commit(next), 700);
        }
      }}
      onKeyDown={handleKeyDown}
    />
    <span id={rangeId} hidden>{rangeText}</span>
    {description ? <span id={descriptionId} hidden>{description}</span> : null}
    </>
  );
}

/** A typed whole number, or one with up to `decimals` decimal places; NaN for anything else. */
export function parseDraft(value: string, decimals: number): number {
  const pattern = decimals ? new RegExp(`^\\d+(?:\\.\\d{1,${decimals}})?$`) : /^\d+$/;
  if (!pattern.test(value.trim())) {
    return Number.NaN;
  }
  return Number(value);
}
