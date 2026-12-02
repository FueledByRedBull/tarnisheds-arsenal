import { CircleAlert, RotateCw } from "lucide-react";
import { analysisStatus, analysisStatusLabel } from "../../lib/analysis-status";

// The live region names the state only; the changing count beside it is not announced on
// every poll.
export function AnalysisProgress({ checked, total, status, running, completed }: {
  checked: number;
  total: number;
  status: ReturnType<typeof analysisStatus>;
  running: string;
  completed: string;
}) {
  const displayChecked = status === "completed" ? total : checked;
  const pct = Math.min(100, Math.max(0, (displayChecked / Math.max(total, 1)) * 100));
  return (
    <div className={`workspace-progress analysis-progress status-${status}`} data-analysis-status={status}>
      <span>
        <span role="status">{status === "running" ? running : status === "completed" ? completed : analysisStatusLabel(status)}</span>
        {status === "running" ? <span aria-hidden="true"> {checked}/{total}</span> : null}
      </span>
      <div className="forge-bar">
        <i style={{ transform: `translateX(${pct - 100}%)` }} />
        <b className="forge-sheen" style={{ width: `${pct}%` }} />
        <i className="forge-edge" style={{ transform: `translateX(${pct - 100}%)` }} />
      </div>
    </div>
  );
}

/** A failed run's reason, shown under the run control it came from, with a way to run again. */
export function AnalysisFailure({ title, reason, onRetry }: { title: string; reason: string; onRetry: () => void }) {
  return (
    <div className="analysis-failure" role="alert">
      <CircleAlert size={15} aria-hidden="true" />
      <span><strong>{title}</strong> {reason}</span>
      <button type="button" onClick={onRetry}><RotateCw size={14} aria-hidden="true" />Retry</button>
    </div>
  );
}

const PREVIOUS_REASON: Partial<Record<ReturnType<typeof analysisStatus>, string>> = {
  running: "a new run is in progress",
  stale: "the inputs have changed since",
  failed: "the latest run failed",
  cancelled: "the latest run was stopped",
};

/**
 * Labels a result that does not answer the latest run: one is running, failed or was stopped,
 * or the inputs changed. Returns nothing while the result is current.
 */
export function PreviousRunLabel({ status, range }: { status: ReturnType<typeof analysisStatus>; range: string }) {
  const reason = PREVIOUS_REASON[status];
  if (!reason) return null;
  return <p className="previous-run-label"><strong>Previous run · {range}</strong> <span>Shown until replaced: {reason}.</span></p>;
}
