import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { AowEffectDto, AowHitDto, AowRouteDto, DamageBreakdownDto, StatusBuildupDto } from "../../lib/types";
import { AowRouteDetails, dedupeHitWarnings } from "./Inspector";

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
