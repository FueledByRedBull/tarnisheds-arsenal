// One formatter: constructing it per call cost ~5 ms per 50 rendered rows.
const wholeNumber = new Intl.NumberFormat(undefined, { maximumFractionDigits: 0 });
const groupedDecimal = new Intl.NumberFormat("en-US", { maximumFractionDigits: 1 });
const groupedDecimal1 = new Intl.NumberFormat("en-US", { minimumFractionDigits: 1, maximumFractionDigits: 1 });

export function compactNumber(value: number | null | undefined): string {
  if (value === null || value === undefined || Number.isNaN(value)) {
    return "-";
  }
  return wholeNumber.format(value);
}

/**
 * Grouped number with up to one decimal place: "7,842.1", "6,968", "684.6", "700", "665".
 * Rounds to the tenth first so values like -0.04 read as unsigned "0".
 */
export function metricNumber(value: number | null | undefined): string {
  if (value === null || value === undefined || Number.isNaN(value)) {
    return "-";
  }
  const rounded = Number(value.toFixed(1));
  if (rounded === 0) return "0";
  return groupedDecimal.format(rounded);
}

/**
 * Grouped number with exactly one decimal place: "7,842.1", "6,968.0", "7,079.9".
 * Rounds to the tenth first so values like -0.01 read as unsigned "0.0".
 */
export function metricDecimal1(value: number | null | undefined): string {
  if (value === null || value === undefined || Number.isNaN(value)) {
    return "-";
  }
  const rounded = Number(value.toFixed(1));
  if (rounded === 0) return "0.0";
  return groupedDecimal1.format(rounded);
}

/**
 * One decimal place, kept only when it is a real fraction: 700 and 699.96 read "700", 84.5
 * reads "84.5". The tenth is enough to tell close ranks and gains apart; callers that need
 * finer precision say so in words (as "less than 0.05").
 */
export function fixed1(value: number | null | undefined): string {
  if (value === null || value === undefined || Number.isNaN(value)) {
    return "-";
  }
  const rounded = Number(value.toFixed(1));
  // -0.04 rounds to -0; a value that rounds to zero carries no sign.
  if (rounded === 0) return "0";
  return Number.isInteger(rounded) ? String(rounded) : rounded.toFixed(1);
}

/**
 * A change with its sign, as fixed1 rounds it: "+12.5", "−110" (a true minus sign), and "+0" for
 * anything that rounds to zero. The sign is never doubled, as "+-110" would be. A missing value
 * reads "-", as in fixed1.
 */
export function signed1(value: number | null | undefined): string {
  if (value === null || value === undefined || Number.isNaN(value)) return "-";
  const magnitude = fixed1(Math.abs(value));
  return `${value < 0 && magnitude !== "0" ? "−" : "+"}${magnitude}`;
}

export function errorMessage(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === "object" && error !== null && "message" in error && typeof error.message === "string") {
    return error.message;
  }
  return String(error);
}
