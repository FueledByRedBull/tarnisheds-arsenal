import type { AffinityWatchPayloadDto } from "../../lib/types";

/**
 * One sentence on which affinity is best across the watched levels. Lines arrive ranked by
 * their final value, so with no crossover the first line is best at every level.
 */
export function affinityVerdict(payload: AffinityWatchPayloadDto, aowName: string | null): string | null {
  const levels = payload.lines.flatMap((line) => line.points.map((point) => point.level));
  if (!payload.lines.length || !levels.length) return null;
  const range = `Lv ${Math.min(...levels)} to ${Math.max(...levels)}`;
  const [leader] = payload.lines;
  if (payload.lines.length === 1) {
    return aowName
      ? `Only ${leader.affinity} qualifies: ${aowName} stays fixed, and affinities it cannot use are left out. Nothing to compare from ${range}.`
      : `Only ${leader.affinity} qualifies for this weapon, so there is nothing to compare from ${range}.`;
  }
  if (!payload.breakpoints.length) return `${leader.affinity} stays best from ${range}.`;
  const [first] = payload.breakpoints;
  const changes = payload.breakpoints.map((point) => `${point.incomingAffinity} from Lv ${point.level}`).join(", then ");
  return `${first.outgoingAffinity} is best from Lv ${Math.min(...levels)}, then ${changes}, to Lv ${Math.max(...levels)}.`;
}
