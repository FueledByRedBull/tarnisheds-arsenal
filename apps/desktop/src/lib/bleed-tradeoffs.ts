import { SolvedBuildDto } from "./types";

// Why the AR and bleed trade-offs have nothing to show for a build, or null when they apply.
// The trade-off moves stat points into Arcane; bleed buildup grows with Arcane only when the
// loadout inflicts bleed, the profile lets buildup scale, and the loadout scales with Arcane at all.
export function bleedTradeoffUnavailableReason({ selected, fixedStats, statusBuildup, statusBuildupScales }: {
  selected: Pick<SolvedBuildDto, "weaponName" | "affinity" | "bleedBuildup" | "effectiveScaling">;
  fixedStats: boolean;
  statusBuildup: boolean;
  statusBuildupScales: boolean;
}): string | null {
  if (fixedStats || !statusBuildup) return "AR and bleed trade-offs need class budgets and status modeling.";
  if (!statusBuildupScales) {
    return "Bleed buildup doesn't change with stats in this profile, so there is no AR and bleed trade-off to explore.";
  }
  const loadout = `${selected.weaponName} (${selected.affinity})`;
  if (selected.bleedBuildup <= 0) return `${loadout} inflicts no bleed, so there is no AR and bleed trade-off to explore.`;
  if (selected.effectiveScaling && selected.effectiveScaling.arc <= 0) {
    return `${loadout} has no Arcane scaling, so its bleed buildup stays the same at any stats and there is no trade-off to explore.`;
  }
  return null;
}
