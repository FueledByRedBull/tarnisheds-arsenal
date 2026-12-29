import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { AowEffectDto, AowHitDto, AowRouteDto, DamageBreakdownDto, OptimizeRequestDto, SolvedBuildDto, StatusBuildupDto } from "../../lib/types";
import { AowRouteDetails, ArSplit, dedupeHitWarnings, MetricGrid, MobileSheetBar, StatGrid, StatusAndStancePair } from "./Inspector";

const zeroDamage: DamageBreakdownDto = { physical: 200, magic: 0, fire: 0, lightning: 0, holy: 0, total: 200 };
const zeroStatus: StatusBuildupDto = { bleed: 0, frost: 0, poison: 0, scarletRot: 0, sleep: 0, madness: 0, death: 0 };

function effect(overrides: Partial<AowEffectDto> & Pick<AowEffectDto, "effectId" | "effectName">): AowEffectDto {
  return {
    role: "unsupported",
    activationTiming: "on_hit",
    isSupported: false,
    reason: "Applies a non-numeric status effect",
    attackPower: zeroDamage,
    statusBuildup: zeroStatus,
    ...overrides,
  };
}

function hit(overrides: Partial<AowHitDto> = {}): AowHitDto {
  return {
    sheetRow: 101,
    hitOrder: 1,
    rawName: "Opening Slash",
    damage: zeroDamage,
    poiseDamage: 12,
    statusBuildup: zeroStatus,
    physicalAttackAttribute: "slash",
    buffActive: false,
    effects: [],
    warnings: [],
    ...overrides,
  };
}

describe("AoW hit warning deduplication", () => {
  it("drops hit.warnings entries that repeat an unsupported hit effect while keeping distinct persistent warnings", () => {
    const unsupported = effect({
      effectId: 9001,
      effectName: "Frost Mist",
      reason: "Creates a lingering hazard cloud",
    });
    const unnamedUnsupported = effect({
      effectId: 9003,
      effectName: "",
      reason: "Triggers a custom script",
    });
    const perHitStatus = effect({
      effectId: 9002,
      effectName: "Blood Blade",
      role: "per_hit_status",
      isSupported: true,
      reason: "Applies bleed per hit",
    });
    const persistentWarning = "Canonical persistent buff effect is not modeled";
    const sample = hit({
      effects: [unsupported, unnamedUnsupported, perHitStatus, unsupported],
      warnings: [
        persistentWarning,
        persistentWarning,
        "effect 9001 (Frost Mist) is not modeled: Creates a lingering hazard cloud",
        "Frost Mist: Creates a lingering hazard cloud",
        "effect 9003 is not modeled: Triggers a custom script",
        "Effect 9003: Triggers a custom script",
      ],
    });

    const deduped = dedupeHitWarnings(sample);

    expect(deduped.effects).toEqual([unsupported, unnamedUnsupported, perHitStatus]);
    expect(deduped.warnings).toEqual([persistentWarning]);
  });

  it("renders each unsupported effect once alongside distinct persistent warnings in AowRouteDetails", () => {
    const unsupported = effect({
      effectId: 9001,
      effectName: "Frost Mist",
      reason: "Creates a lingering hazard cloud",
    });
    const persistentWarning = "Canonical persistent buff effect is not modeled";
    const route: AowRouteDto = {
      routeId: "activation",
      routeLabel: "Skill",
      routePriority: 0,
      buffActivationActionId: null,
      firstHitDamage: 200,
      totalDamage: zeroDamage,
      totalPoiseDamage: 12,
      totalStatusBuildup: zeroStatus,
      totalStaminaCost: 18,
      actions: [{
        actionId: "activation",
        actionOrder: 1,
        staminaCost: 18,
        hits: [hit({
          effects: [unsupported],
          warnings: [
            persistentWarning,
            "effect 9001 (Frost Mist) is not modeled: Creates a lingering hazard cloud",
          ],
        })],
      }],
    };

    const markup = renderToStaticMarkup(createElement(AowRouteDetails, { route }));

    expect(markup.match(/Creates a lingering hazard cloud/g)).toHaveLength(1);
    expect(markup).toContain("Frost Mist: Creates a lingering hazard cloud");
    expect(markup).not.toContain("effect 9001 (Frost Mist) is not modeled");
    expect(markup).toContain(persistentWarning);
  });

  it("collapses distinct effect IDs sharing label and reason while covering all raw warnings and trims whitespace-only names", () => {
    const first = effect({
      effectId: 1621,
      effectName: "[Weapon] Poison Moth Flight",
      reason: "effect delegates through a conditional SpEffect chain",
    });
    const second = effect({
      effectId: 1622,
      effectName: "[Weapon] Poison Moth Flight",
      reason: "effect delegates through a conditional SpEffect chain",
    });
    const whitespaceNamed = effect({
      effectId: 501,
      effectName: "   \t ",
      reason: "triggers a custom event",
    });
    const route: AowRouteDto = {
      routeId: "slots_00",
      routeLabel: "Activation",
      routePriority: 0,
      buffActivationActionId: null,
      firstHitDamage: 200,
      totalDamage: zeroDamage,
      totalPoiseDamage: 12,
      totalStatusBuildup: zeroStatus,
      totalStaminaCost: 18,
      actions: [{
        actionId: "slot_00",
        actionOrder: 1,
        staminaCost: 18,
        hits: [hit({
          effects: [first, second, whitespaceNamed],
          warnings: [
            "effect 1621 ([Weapon] Poison Moth Flight) is not modeled: effect delegates through a conditional SpEffect chain",
            "effect 1622 ([Weapon] Poison Moth Flight) is not modeled: effect delegates through a conditional SpEffect chain",
            "effect 501 is not modeled: triggers a custom event",
          ],
        })],
      }],
    };

    const deduped = dedupeHitWarnings(route.actions[0].hits[0]);
    expect(deduped.effects).toEqual([first, whitespaceNamed]);
    expect(deduped.warnings).toEqual([]);

    const markup = renderToStaticMarkup(createElement(AowRouteDetails, { route }));
    expect(markup.match(/\[Weapon\] Poison Moth Flight: effect delegates through a conditional SpEffect chain/g)).toHaveLength(1);
    expect(markup).toContain("Effect 501: triggers a custom event");
    expect(markup).not.toContain("effect 1621");
    expect(markup).not.toContain("effect 1622");
    expect(markup).not.toContain("effect 501 is not modeled");
  });
});

describe("Inspector compact summary helpers", () => {
  it("renders a segmented AR split bar only when multiple damage types are positive", () => {
    const pureMarkup = renderToStaticMarkup(createElement(ArSplit, { ar: zeroDamage }));
    expect(pureMarkup).not.toContain("ar-split-bar");
    expect(pureMarkup).toContain("Physical");

    const splitDamage: DamageBreakdownDto = { physical: 250, magic: 0, fire: 450, lightning: 0, holy: 0, total: 700 };
    const splitMarkup = renderToStaticMarkup(createElement(ArSplit, { ar: splitDamage }));
    expect(splitMarkup).toContain("ar-split-bar");
    expect(splitMarkup).toContain("ar-seg-physical");
    expect(splitMarkup).toContain("ar-seg-fire");
    expect(splitMarkup).not.toContain("ar-seg-magic");
    expect(splitMarkup).toContain("ar-split-legend");
    expect(splitMarkup).toContain('class="ar-split-swatch ar-seg-physical" data-type="physical" aria-hidden="true"');
    expect(splitMarkup).toContain('class="ar-split-swatch ar-seg-fire" data-type="fire" aria-hidden="true"');
    expect(splitMarkup).not.toContain('data-type="magic"');
    expect(pureMarkup).toContain('class="ar-split-swatch ar-seg-physical" data-type="physical" aria-hidden="true"');
  });

  it("applies three-column KPI layout modifier and primary highlight on AoW Sequence metrics", () => {
    const aowMarkup = renderToStaticMarkup(createElement(MetricGrid, {
      objective: "aow_full_sequence",
      selectedMetric: 7842.1,
      arTotal: 684.6,
      aowTile: true,
      aowAvailable: true,
      aowFirstHitDamage: 1234.5,
      aowFullSequenceDamage: 7842.1,
    }));
    expect(aowMarkup).toContain("metric-grid metric-grid--three");
    expect(aowMarkup).toContain("metric-tile metric-tile--primary");
    expect(aowMarkup).toContain("7,842.1");
    expect(aowMarkup).toContain("684.6");
    expect(aowMarkup).toContain("1,234.5");

    const maxArMarkup = renderToStaticMarkup(createElement(MetricGrid, {
      objective: "max_ar",
      selectedMetric: 700,
      arTotal: 700,
      aowTile: true,
      aowAvailable: true,
      aowFirstHitDamage: 300,
      aowFullSequenceDamage: 650,
    }));
    expect(maxArMarkup).not.toContain("metric-grid--three");
    expect(maxArMarkup).toContain("metric-tile metric-tile--primary");
    expect(maxArMarkup).toContain("Raw AoW");
  });

  it("renders a single unambiguous back dismissal button and centering spacer in MobileSheetBar", () => {
    const markup = renderToStaticMarkup(createElement(MobileSheetBar, { onClose: () => {} }));
    expect(markup.match(/<button\b/g)).toHaveLength(1);
    expect(markup).toContain("mobile-sheet-back");
    expect(markup).not.toContain("mobile-sheet-close");
    expect(markup).toContain("Rankings");
    expect(markup).toContain("Build detail");
    expect(markup).toContain('class="mobile-sheet-spacer" aria-hidden="true"');
  });

  it("renders structured sequence metrics inside AowRouteDetails summary", () => {
    const route: AowRouteDto = {
      routeId: "full",
      routeLabel: "Full sequence",
      routePriority: 0,
      buffActivationActionId: null,
      firstHitDamage: 200,
      totalDamage: { ...zeroDamage, total: 1369.1 },
      totalPoiseDamage: 37,
      totalStatusBuildup: zeroStatus,
      totalStaminaCost: 60.9,
      actions: [],
    };
    const markup = renderToStaticMarkup(createElement(AowRouteDetails, { route }));
    expect(markup).toContain('class="sequence-metrics"');
    expect(markup.match(/class="sequence-metric-item"/g)).toHaveLength(3);
    expect(markup).toContain("<strong>1,369.1</strong><span>dmg</span>");
    expect(markup).toContain("<strong>37</strong><span>poise</span>");
    expect(markup).toContain("<strong>60.9</strong><span>stamina</span>");
  });

  it("marks empty status buildup and clarifies the default 2H stance benchmark when searching 1H", () => {
    const baseRow = {
      bleedBuildup: 0,
      frostBuildup: 0,
      poisonBuildup: 0,
      scarletRotBuildup: 0,
      sleepBuildup: 0,
      madnessBuildup: 0,
      deathBuildup: 0,
      stance: {
        oneHanded: { light: 7, heavy: 14, chargedHeavy: 21, jumpingLight: 10, jumpingHeavy: 18 },
        twoHanded: { light: 9, heavy: 18, chargedHeavy: 24, jumpingLight: 12, jumpingHeavy: 22 },
      },
    } as unknown as SolvedBuildDto;

    const emptyOneHanded = renderToStaticMarkup(createElement(StatusAndStancePair, { row: baseRow, twoHanding: false }));
    expect(emptyOneHanded).toContain('class="detail-compact-pair is-empty-status"');
    expect(emptyOneHanded).toContain('class="detail-block build-token-detail is-empty-status"');
    expect(emptyOneHanded).toContain("No status buildup");
    expect(emptyOneHanded).toContain("Stance damage · 2H charged heavy");
    expect(emptyOneHanded).toContain('<small class="stance-benchmark-note">Standard 2H R2 reference</small>');

    const statusTwoHanded = renderToStaticMarkup(createElement(StatusAndStancePair, {
      row: { ...baseRow, bleedBuildup: 55 },
      twoHanding: true,
    }));
    expect(statusTwoHanded).not.toContain("is-empty-status");
    expect(statusTwoHanded).not.toContain("stance-benchmark-note");
  });

  it("omits redundant dash deltas when stats match entered values and shows deltas when changed", () => {
    const baseStats = { vig: 12, mnd: 11, end: 13, strStat: 12, dex: 15, intStat: 9, fai: 8, arc: 8 };
    const row = { stats: baseStats } as unknown as SolvedBuildDto;
    const matched = { ...baseStats } as OptimizeRequestDto;
    const matchedMarkup = renderToStaticMarkup(createElement(StatGrid, { row, entered: matched }));
    expect(matchedMarkup).toContain("Matches entered stats");
    expect(matchedMarkup).not.toContain("stat-change");

    const changed = { ...baseStats, strStat: 10, dex: 17 } as OptimizeRequestDto;
    const changedMarkup = renderToStaticMarkup(createElement(StatGrid, { row, entered: changed }));
    expect(changedMarkup).toContain("Change from the stats you entered");
    expect(changedMarkup).toContain("+2");
    expect(changedMarkup).toContain("−2");
  });
});
