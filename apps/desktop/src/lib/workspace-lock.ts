/** Id of the visible sentence, beside Rankings, that says why the analysis tabs are locked. */
export const WORKSPACE_LOCK_REASON_ID = "tab-lock-reason";

/**
 * Why Compare, Paths and Affinity Watch are unavailable, or null when they are not. The tab
 * bar marks them locked; Rankings prints this sentence, which the locked tabs point to.
 */
export function workspaceLockReason({ classBudget, customStats, hasSelection, resultsStale }: {
  classBudget: boolean;
  customStats: boolean;
  hasSelection: boolean;
  resultsStale: boolean;
}): string | null {
  if (!classBudget) return "Compare, Paths and Affinity Watch need verified class budgets, which this profile does not have.";
  if (customStats) return "Compare, Paths and Affinity Watch need a starting class. Choose a class to unlock them.";
  if (resultsStale && hasSelection) return "Compare, Paths and Affinity Watch unlock again when you update the results.";
  if (!hasSelection) return "Compare, Paths and Affinity Watch unlock when you search and select a build.";
  return null;
}
