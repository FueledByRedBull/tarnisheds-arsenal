import { expect, test } from "@playwright/test";
import { chooseClass, filterTrigger, leavePicker, openCompare, openEditor, openEditorFor, openSection, pickFilter } from "./editors";

test("profile radios use one tab stop; arrows move focus and Enter switches", async ({ page }) => {
  await page.goto("/");
  const vanilla = page.getByRole("radio", { name: /Vanilla/ });
  const convergence = page.getByRole("radio", { name: /Convergence/ });
  await expect(vanilla).toHaveAttribute("tabindex", "0");
  await expect(convergence).toHaveAttribute("tabindex", "-1");
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("4 ranked rows")).toBeVisible();
  await vanilla.focus();
  await page.keyboard.press("ArrowRight");
  await expect(convergence).toBeFocused();
  // Moving focus alone keeps the profile and its results.
  await expect(vanilla).toHaveAttribute("aria-checked", "true");
  await expect(page.getByText("4 ranked rows")).toBeVisible();
  await page.keyboard.press("Enter");
  await expect(convergence).toHaveAttribute("aria-checked", "true");
  await expect(vanilla).toHaveAttribute("tabindex", "-1");
  await expect(vanilla).toBeEnabled();
  await vanilla.focus();
  await page.keyboard.press("ArrowDown");
  await expect(convergence).toBeFocused();
  await page.keyboard.press("ArrowUp");
  await expect(vanilla).toBeFocused();
  await page.keyboard.press(" ");
  await expect(vanilla).toHaveAttribute("aria-checked", "true");
});

test("long Paths curves retain all points, mark only respecs and support keyboard inspection", async ({ page }) => {
  await page.goto("/");
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("4 ranked rows")).toBeVisible();
  await page.getByRole("navigation").getByRole("button", { name: "Compare", exact: true }).click();
  await expect(page.getByText("Comparison current", { exact: true })).toBeVisible();
  await page.getByRole("navigation").getByRole("button", { name: "Paths", exact: true }).click();
  await page.getByRole("button", { name: "Plan levels", exact: true }).click();
  await expect(page.locator(".analysis-progress:visible")).toHaveAttribute("data-analysis-status", "completed");
  // Lanes are matched by stable ids; the labels are display text.
  expect(await page.evaluate(async () => {
    const { useDesktopStore } = await import("/src/lib/state.ts");
    return useDesktopStore.getState().paths.map((path) => path.title);
  })).toEqual(["selected", "compare"]);
  await expect(page.locator(".path-lane").nth(1)).toContainText(/steps, final/);
  await page.evaluate(async () => {
    const { useDesktopStore } = await import("/src/lib/state.ts");
    const state = useDesktopStore.getState();
    state.setPaths(state.paths.map((path: any, lane: number) => ({
      ...path,
      steps: Array.from({ length: 201 }, (_, index) => ({
        ...path.steps[0], level: 57 + index, metric: index === 2 ? null : 500 + lane * 100 + index * 2,
        addedStat: index ? (index % 2 ? "dex" : "str") : null,
      })),
    })), state.pathSignature);
  });
  const chart = page.locator(".path-chart");
  await expect(chart.locator(".path-series")).toHaveCount(4);
  expect(await chart.locator(".path-series").evaluateAll(lines => lines.reduce((count, line) => count + line.getAttribute("points")!.split(" ").length, 0))).toBe(400);
  // Every allocation change here adds one point, so nothing is marked and nothing is sampled.
  await expect(chart.locator(".path-change-marker")).toHaveCount(0);
  await expect(chart).not.toContainText(/sampled|Respec/);
  await expect(chart.locator(".path-y-axis span")).toHaveText(["1000", "800", "600"]);
  await expect(chart.locator(".path-x-axis span")).toHaveText(["57", "107", "157", "207", "257"]);
  const inspect = page.getByRole("slider", { name: "Inspect path level" });
  await inspect.focus();
  await page.keyboard.press("End");
  await expect(inspect).toHaveAttribute("aria-valuetext", /Level 257.*Selected 900 AR.*Compare 1000 AR/);
  await page.keyboard.press("Home");
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("ArrowRight");
  await expect(inspect).toHaveAttribute("aria-valuetext", /Level 59.*Selected unavailable.*Compare unavailable/);
  // The whole plan is one list: 200 alternating levels are 200 steps, none paginated away.
  await expect(page.getByRole("list", { name: "Level-up steps", exact: true }).getByRole("listitem")).toHaveCount(200);
  for (const width of [1200, 1650]) {
    await page.setViewportSize({ width, height: 950 });
    expect(await chart.evaluate(el => el.scrollWidth <= el.clientWidth + 1)).toBe(true);
  }
  await page.evaluate(async () => {
    const { useDesktopStore } = await import("/src/lib/state.ts");
    const state = useDesktopStore.getState();
    state.setPaths([{ ...state.paths[0], steps: state.paths[0].steps.slice(0, 3).map((step: any, index: number) => ({ ...step, metric: index === 1 ? null : 500 })) }], state.pathSignature);
  });
  await expect(chart.locator(".path-isolated-point")).toHaveCount(2);
  await expect(chart.locator(".path-series-group")).toHaveCount(1);
  await expect(chart.locator(".path-y-axis span")).toHaveText(["510", "505", "500", "495", "490"]);
});

test("saved profile filters stay readable and can be removed without changing weapon filters", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Search", exact: true })).toBeEnabled();
  // A healthy snapshot shows no status label; its coverage notes live in Build Detail.
  await expect(page.locator(".coverage-token")).toHaveCount(0);
  await openSection(page, "More details");
  await expect(page.locator(".model-coverage-notes")).toContainText("do not guarantee every skill is modeled");
  const affinityId = await page.evaluate(async () => {
    const statePath = "/src/lib/state.ts";
    const presetsPath = "/src/lib/presets.ts";
    const { useDesktopStore } = await import(statePath);
    const { saveBuildPreset, readBuildPreset } = await import(presetsPath);
    const state = useDesktopStore.getState();
    const affinityId = state.catalog.filterDimensions.find((dimension: any) => dimension.id === "affinity")
      .options.find((option: any) => option.label === "Blood").id;
    const stored = saveBuildPreset({
      version: 1, id: "coverage-regression", name: "Saved capability filters", profileId: "vanilla",
      request: { ...state.request, filters: { version: 1, entries: [
        { dimension: "coverage", id: "coverage:aow-damage", mode: "exclude" },
        { dimension: "affinity", id: affinityId, mode: "include" },
      ] } },
      selectedBuild: null, compareTarget: null, dataVersion: "1:dataset:model",
      createdAt: new Date().toISOString(), updatedAt: new Date().toISOString(),
    });
    state.loadBuildPreset(readBuildPreset(stored.id));
    return affinityId;
  });
  await openEditor(page, "Limits");
  const filters = page.getByRole("region", { name: "Saved profile filters" });
  await expect(filters).toContainText("Exclude aow damage");
  await expect(filters).toContainText("Excluding a supported capability excludes every result");
  await filters.getByRole("button", { name: "Remove saved profile filters" }).click();
  await expect(filters).toHaveCount(0);
  const remaining = await page.evaluate(async () => {
    const modulePath = "/src/lib/state.ts";
    const { useDesktopStore } = await import(modulePath);
    return useDesktopStore.getState().request.filters.entries;
  });
  expect(remaining).toEqual([{ dimension: "affinity", id: affinityId, mode: "include" }]);
});

test("profile switch isolates results and explains Convergence coverage", async ({ page }) => {
  await page.setViewportSize({ width: 1200, height: 749 });
  await page.goto("/");
  await page.evaluate(async () => {
    const { api } = await import("/src/lib/api.ts");
    // Every bundled profile now models AoW damage, so Convergence stands in for one that does not.
    const catalog = api.catalog;
    api.catalog = async (profileId) => {
      const value = await catalog(profileId);
      if (profileId === "convergence") {
        value.dataManifest.capabilities = { ...value.dataManifest.capabilities, aowDamage: false, aowRoutes: false };
        value.objectiveIds = value.objectiveIds.filter((id) => !id.startsWith("aow_"));
      }
      return value;
    };
    const weaponProfile = api.weaponProfile;
    api.weaponProfile = async (profileId, weaponName, affinity) => {
      const value = await weaponProfile(profileId, weaponName, affinity);
      return profileId === "convergence" ? { ...value, moveCount: 0 } : value;
    };
    const searchStatus = api.searchStatus;
    api.searchStatus = async (jobId) => {
      const status = await searchStatus(jobId);
      if (status?.finished) {
        // A present route exercises profile capability gating independently of missing-route gating.
        status.finished.rows = status.finished.rows.map(row => ({ ...row,
          aowRoute: { routeId: "profile-coverage", routeLabel: "Profile coverage fixture", routePriority: 0,
            buffActivationActionId: null, actions: [], firstHitDamage: row.aowFirstHitDamage,
            totalDamage: { physical: row.aowFullSequenceDamage, magic: 0, fire: 0, lightning: 0, holy: 0, total: row.aowFullSequenceDamage },
            totalPoiseDamage: 0, totalStaminaCost: 0,
            totalStatusBuildup: { bleed: 0, frost: 0, poison: 0, scarletRot: 0, sleep: 0, madness: 0, death: 0 } },
        }));
      }
      return status;
    };
  });
  const profiles = page.getByRole("radiogroup", { name: "Game profile" });
  await expect(profiles.getByRole("radio", { name: /Vanilla/ })).toHaveAttribute("aria-checked", "true");
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("4 ranked rows")).toBeVisible();

  await profiles.getByRole("radio", { name: /Convergence/ }).click();
  await expect(profiles.getByRole("radio", { name: /Convergence/ })).toHaveAttribute("aria-checked", "true");
  await expect(page.getByText("Experimental model", { exact: true })).toBeVisible();
  await page.locator(".coverage-token").click();
  await expect(
    page.getByText(/AoW hits, routes and attack poise come from the mod's animations/),
  ).toBeVisible();
  // The coverage note names the exact mod and game versions the bundled data models.
  await expect(page.getByText(/^The Convergence 3\.0\.3\.0 \(game 1\.17\.1\) weapon AR/)).toBeVisible();
  await expect(page.getByText("4 ranked rows")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "AoW First Hit" })).toHaveCount(0);
  await openEditor(page, "Class");
  await expect(page.getByRole("combobox", { name: "Starting class", exact: true })).toHaveValue("Retainer");
  await expect(page.getByRole("dialog", { name: "Starting class" }).getByText("4 options", { exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "Find lowest-level starting class" })).toBeEnabled();
  await expect(page.getByRole("spinbutton", { name: "Level", exact: true })).toHaveValue("9");
  // Custom stats remains the exact-stat entry, with the analysis workspaces locked.
  await chooseClass(page, "Custom stats");
  await expect(page.getByRole("textbox", { name: "Stat total", exact: true })).toBeVisible();
  await openEditor(page, "Limits");
  await expect(page.getByRole("checkbox", { name: "Use entered combat stats exactly" })).toBeChecked();
  for (const name of ["Compare", "Paths", "Affinity Watch"]) {
    await expect(page.getByRole("navigation").getByRole("button", { name, exact: true })).toBeDisabled();
  }
  // The reason sits beside Rankings, and each locked tab points at it.
  const lockReason = "Compare, Paths and Affinity Watch need a starting class. Choose a class to unlock them.";
  await expect(page.getByText(lockReason, { exact: true })).toBeVisible();
  await expect(page.getByRole("navigation").getByRole("button", { name: "Compare", exact: true })).toHaveAccessibleDescription(lockReason);
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("4 ranked rows")).toBeVisible();
  // No row has modeled skill damage, so the column is replaced by one note in the header.
  await expect(page.locator(".result-row .skill-cell")).toHaveCount(0);
  await expect(page.getByText("Skill damage isn't modeled for these results.", { exact: true })).toBeVisible();
  await page.locator(".result-row").first().click();
  await expect(page.locator(".selected-build-title > strong")).toHaveText(await page.locator(".result-row").first().locator(".weapon-cell strong").innerText());
  // The same note covers Build Detail: no skill-damage tile, never a zero.
  await expect(page.locator(".metric-tile").filter({ hasText: "AoW" })).toHaveCount(0);
  // Unmapped attack poise reads as unmapped, not as "None" for every attack.
  await expect(page.locator(".inspector .weapon-poise-detail")).toContainText("Attack poise damage isn't mapped for this weapon.");
  await expect(page.locator(".inspector .weapon-poise-detail small b")).toHaveCount(0);
  await expect(page.getByRole("navigation").getByRole("button", { name: "Compare", exact: true })).toBeDisabled();

  await expect(page.getByRole("navigation").getByRole("button", { name: "Paths", exact: true })).toBeDisabled();
  await expect.poll(() => page.evaluate(() => localStorage.getItem("tarnisheds-arsenal.gameProfile.v1"))).toBe("convergence");
  await profiles.getByRole("radio", { name: /Vanilla/ }).click();
  await openEditor(page, "Class");
  await expect(page.getByRole("combobox", { name: "Starting class", exact: true })).toHaveValue("Samurai");
  await expect(page.getByRole("button", { name: "Find lowest-level starting class" })).toBeEnabled();
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("4 ranked rows")).toBeVisible();
  const rawSkill = page.locator(".result-row").first().locator(".skill-cell");
  await expect(rawSkill).not.toContainText("Unavailable");
  await expect(rawSkill).toContainText("1st hit");
  await page.locator(".result-row").first().click();
  await expect(page.locator(".metric-tile").filter({ hasText: "Raw AoW" })).not.toContainText("Unavailable");

});

test("fixed skill controls use the same native selection in Rankings and Compare", async ({ page }) => {
  await page.goto("/");
  await chooseSearchableOption(page, "Weapon", "Ancient Meteoric Ore Greatsword");
  const rankingSkill = page.getByRole("combobox", { name: "Ash of War (fixed)", exact: true });
  await expect(rankingSkill).toHaveValue("White Light Charge");
  await expect(rankingSkill).toBeDisabled();
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("1 ranked rows")).toBeVisible();
  await expect(page.getByRole("grid", { name: "Ranked builds" })).toContainText("White Light Charge");
  await chooseSearchableOption(page, "Weapon", "Any weapon");
  await page.getByRole("button", { name: "Update results", exact: true }).click();
  await expect(page.getByText("4 ranked rows")).toBeVisible();
  await page.locator(".result-row").first().click();
  await page.getByRole("navigation").getByRole("button", { name: "Compare", exact: true }).click();
  await chooseSearchableOption(page, "Compare weapon", "Ancient Meteoric Ore Greatsword");
  const comparisonSkill = page.getByRole("combobox", { name: "Compare Ash of War (fixed)", exact: true });
  await expect(comparisonSkill).toHaveValue("White Light Charge");
  await expect(comparisonSkill).toBeDisabled();
  await page.getByRole("navigation").getByRole("button", { name: "Rankings", exact: true }).click();
  await page.getByRole("navigation").getByRole("button", { name: "Compare", exact: true }).click();
  await openEditor(page, "Comparison filters");
  await expect(comparisonSkill).toHaveValue("White Light Charge");
});

test("a chosen comparison weapon is compared even when it misses the Rankings requirements", async ({ page }) => {
  await page.goto("/");
  await page.evaluate(async () => {
    const modulePath = "/src/lib/state.ts";
    const { useDesktopStore } = await import(modulePath);
    useDesktopStore.getState().patchRequest({ requirements: { minBleedBuildup: 70, minAr: null, stance: null } });
  });
  await page.getByRole("button", { name: "Search", exact: true }).click();
  const grid = page.getByRole("grid", { name: "Ranked builds" });
  await expect(grid).toContainText("Uchigatana");
  // The requirement keeps the greatsword out of Rankings...
  await expect(grid).not.toContainText("Ancient Meteoric Ore Greatsword");
  await page.locator(".result-row").first().click();
  await openCompare(page);
  await chooseSearchableOption(page, "Compare weapon", "Ancient Meteoric Ore Greatsword");
  // ...but a rival the player picks by name is compared as it is.
  await expect(page.locator(".compare-lane").nth(1)).toContainText("Ancient Meteoric Ore Greatsword");
});

test("session-driven search, lock, compare, paths, and affinity watch", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/");

  await expect(page.getByText("Find the best weapon for this character", { exact: true })).toBeVisible();

  await expect(page.getByRole("spinbutton", { name: "Level", exact: true })).toHaveValue("9");
  await expect(page.getByText("Respec points", { exact: true })).toBeVisible();
  await openEditor(page, "Class");
  await page.getByRole("combobox", { name: "Starting class" }).click();
  await expect(page.getByRole("option", { name: "Wretch" })).toBeVisible();
  await page.keyboard.press("Escape");
  await page.getByRole("spinbutton", { name: "STR", exact: true }).fill("130");
  await expect(page.getByRole("spinbutton", { name: "STR", exact: true })).toHaveValue("130");
  await page.getByRole("spinbutton", { name: "STR", exact: true }).press("Enter");
  await expect(page.getByRole("spinbutton", { name: "STR", exact: true })).toHaveValue("99");
  await page.getByRole("combobox", { name: "Starting class" }).click();
  await page.getByRole("option", { name: "Vagabond" }).click();
  // The switch keeps entered stats and raises those below Vagabond's base; Reset stats returns to it.
  await expect(page.getByRole("spinbutton", { name: "VIG" })).toHaveValue("15");
  await expect(page.getByRole("spinbutton", { name: "STR", exact: true })).toHaveValue("99");
  await expect(page.getByRole("spinbutton", { name: "DEX", exact: true })).toHaveValue("15");
  await expect(page.getByRole("spinbutton", { name: "Level", exact: true })).toHaveValue("100");
  await page.getByRole("button", { name: "Reset stats" }).click();
  await expect(page.getByRole("spinbutton", { name: "STR", exact: true })).toHaveValue("14");
  await expect(page.getByRole("spinbutton", { name: "DEX", exact: true })).toHaveValue("13");
  await expect(page.getByRole("spinbutton", { name: "Level", exact: true })).toHaveValue("9");
  await pickFilter(page, "Weapon type", "Great Katana");
  await expect(page.getByRole("group", { name: "Weapon type", exact: true }).locator(".picker-summary")).toHaveText("Great Katana");
  await page.getByRole("button", { name: "Clear selections" }).click();
  await expect(page.getByRole("group", { name: "Weapon type", exact: true }).locator(".picker-summary")).toHaveText("Any weapon type");
  await chooseSearchableOption(page, "Weapon", "Zweihander");
  await expect(page.getByRole("combobox", { name: "Weapon", exact: true })).toHaveValue("Zweihander");
  await chooseSearchableOption(page, "Weapon", "Any weapon");
  await chooseSearchableOption(page, "Ash of War", "Bloodhound's Step");
  await expect(page.getByRole("combobox", { name: "Ash of War" })).toHaveValue("Bloodhound's Step");
  await chooseSearchableOption(page, "Ash of War", "Choose best legal skill");

  await page.getByRole("button", { name: "Search" }).click();
  await expect(page.getByText("4 ranked rows")).toBeVisible();
  const firstRankedRow = page.locator(".result-row").first();
  await expect(firstRankedRow).toContainText("Uchigatana");
  await expect(firstRankedRow.getByRole("list", { name: "Attack rating split" })).toHaveCount(0);
  await expect(firstRankedRow.locator(".ar-cell")).toHaveText("700");
  expect(await firstRankedRow.getByRole("list", { name: "Combat stats" }).getByRole("listitem")
    .evaluateAll(items => items.map(item => item.getAttribute("aria-label"))))
    .toEqual(["Strength 13", "Dexterity 22", "Intelligence 9", "Faith 8", "Arcane 60"]);
  const rowScaling = firstRankedRow.getByRole("list", { name: "Attribute scaling" });
  await expect(rowScaling.getByRole("listitem", { name: "Strength scaling: C", exact: true })).toBeVisible();
  await expect(rowScaling.getByRole("listitem", { name: "Arcane scaling: D", exact: true })).toBeVisible();
  await expect(page.getByRole("columnheader", { name: "AR", exact: true })).toBeVisible();
  await openSection(page, "More details");
  await expect(page.getByText("Attack rating is calculated before enemy defense and negation.")).toBeVisible();
  await expect(page.getByText(/Temporary buff stacking is not a universal layer/)).toBeVisible();
  await expectRankingsBoardToFit(page);
  await expect(page.getByRole("button", { name: "Show lowest rank first" })).toBeVisible();
  await page.getByRole("button", { name: "Show lowest rank first" }).click();
  // Rows keep rank order in the DOM and a sort sets their flex order, so read the top row as drawn.
  await expect.poll(() => page.locator(".result-row .rank-cell").evaluateAll((cells) => cells
    .sort((a, b) => a.getBoundingClientRect().top - b.getBoundingClientRect().top)[0]?.textContent)).toBe("4");
  await page.getByRole("button", { name: "Show best rank first" }).click();
  await expect(page.locator(".result-row").first().locator(".rank-cell")).toHaveText("1");
  await expect.poll(() => page.locator(".result-row").first().locator("[role=gridcell]").nth(1).evaluate(
    (node) => getComputedStyle(node).position,
  )).toBe("sticky");
  await page.getByRole("row", { name: "Select Uchigatana, Occult, rank 2, AR 670", exact: true }).click();
  await expect(page.locator(".selected-build")).toContainText("Occult / Seppuku / +25");
  await expect(page.locator(".inspector .weapon-poise-detail")).toContainText("Weight 7 · 5 mapped poise moves · 1H");
  await expect(page.locator(".inspector .weapon-poise-detail")).toContainText("PvE stance / poise damage");
  await expect(page.locator(".inspector .weapon-poise-detail")).toContainText("R15");
  await expect(page.locator(".inspector .weapon-poise-detail")).toContainText("Jumping R17.5");
  await expect(page.locator(".inspector .weapon-poise-detail")).toContainText("Jumping R220");

  await page.getByRole("spinbutton", { name: "STR", exact: true }).fill("15");
  await expect(page.getByText("4 ranked rows")).toBeVisible();
  await expect(page.getByText("Inputs changed")).toBeVisible();
  await page.getByRole("button", { name: "Update results" }).click();
  await expect(page.getByText("4 ranked rows")).toBeVisible();
  await expect.poll(() => page.locator(".result-row").first().evaluate(
    (node) => node.getBoundingClientRect().height,
  )).toBeLessThan(145);

  await page.locator(".result-row").first().getByRole("button", { name: /^Lock / }).click();
  await expect(page.locator(".active-lock-warning")).toContainText("Exact stats: STR 13 / DEX 22");
  await expect(page.locator(".active-lock-warning [role=status]")).toHaveAttribute("title", /Changing class, level or loadout keeps these exact stats/);
  await expect(page.locator(".active-lock-warning").getByRole("button", { name: "Clear exact stats", exact: true })).toBeVisible();
  // Locking pins stats only: the loadout stays as the query had it.
  await expect(page.getByRole("button", { name: /^Loadout: Any weapon/ })).toBeVisible();
  const limits = await openEditor(page, "Limits");
  await expect(limits.getByText(/Changing class or loadout keeps these exact stats/)).toBeVisible();
  await expect(limits.getByRole("list", { name: "Pinned stats" }).getByRole("listitem")).toHaveText(["STR 13", "DEX 22", "INT 9", "FAI 8", "ARC 60"]);
  await expect(limits.getByRole("button", { name: "Clear exact stats", exact: true })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByText("Blood / Seppuku / +25").filter({ visible: true }).first()).toBeVisible();

  await openCompare(page);
  await expect(page.locator(".compare-default")).toHaveText("Current ranked rivals");
  const selectedLane = page.locator(".compare-lane", { hasText: "Selected" });
  await expect(selectedLane).toContainText("Uchigatana");
  await expect(selectedLane).toContainText("Blood / Seppuku");
  const selectedScaling = selectedLane.getByRole("list", { name: "Attribute scaling" });
  await expect(selectedScaling.getByRole("listitem", { name: "Strength scaling: C" })).toBeVisible();
  await expect(selectedScaling.getByRole("listitem", { name: "Dexterity scaling: B" })).toBeVisible();
  await expect(selectedScaling.getByRole("listitem", { name: "Arcane scaling: D" })).toBeVisible();
  await chooseSearchableOption(page, "Compare weapon", "Uchigatana");
  await pickFilter(page, "Compare affinity", "Occult");
  const targetLane = page.locator(".compare-lane").nth(1);
  await expect(targetLane).toContainText("Occult / Seppuku");
  await expect(targetLane).toContainText("ARC 60");
  await expect(targetLane).toContainText("AR 670");
  const targetScaling = targetLane.getByRole("list", { name: "Attribute scaling" });
  await expect(targetScaling.getByRole("listitem", { name: "Strength scaling: E" })).toBeVisible();
  await expect(targetScaling.getByRole("listitem", { name: "Dexterity scaling: D" })).toBeVisible();
  await expect(targetScaling.getByRole("listitem", { name: "Arcane scaling: B" })).toBeVisible();
  await page.locator(".matrix-toolbar").getByRole("button", { name: "+25" }).click();
  await expect(page.locator(".metric-matrix").getByText("+25")).toBeVisible();
  await expect(page.getByText("+25").first()).toBeVisible();
  await expect.poll(() => page.locator(".matrix-wrap").evaluate((node) => node.scrollWidth > node.clientWidth)).toBe(true);
  await expect.poll(() => page.evaluate(() => document.body.scrollWidth <= window.innerWidth + 2)).toBe(true);

  await page.getByRole("navigation").getByRole("button", { name: "Paths" }).click();
  await page.getByRole("spinbutton", { name: "Levels ahead" }).fill("90");
  await page.getByRole("button", { name: "Plan levels" }).click();
  await expect(page.locator(".path-lanes").getByText("Selected", { exact: true })).toBeVisible();
  await expect(page.locator(".path-lanes").getByText("Compare", { exact: true })).toBeVisible();
  await expect(page.locator(".analysis-progress:visible")).toHaveAttribute("data-analysis-status", "completed");
  // No respec moves no point, so the chart marks nothing and claims no sampling.
  await expect(page.locator(".path-chart .path-change-marker")).toHaveCount(0);
  await expect(page.locator(".path-chart")).not.toContainText("sampled");
  await expect(page.locator(".plan-summary")).toContainText("Never levelled");
  await page.getByRole("button", { name: "Best per level", exact: true }).click();
  await expect(page.getByRole("button", { name: "Best per level", exact: true })).toHaveAttribute("aria-pressed", "true");
  // The no-respec plan stays, labelled as the previous run in its mode, until Plan levels replaces it.
  await expect(page.locator(".analysis-progress:visible")).toHaveAttribute("data-analysis-status", "stale");
  await expect(page.locator(".previous-run-label")).toContainText("Previous run · No respec");
  await expect(page.locator(".plan-summary")).not.toContainText("Respecs");
  await page.getByRole("button", { name: "Plan levels", exact: true }).click();
  await expect(page.locator(".analysis-progress:visible")).toHaveAttribute("data-analysis-status", "completed");
  // Every respec, and only a respec, is marked on the chart and is its own step in the plan.
  const respecs = await page.evaluate(async () => {
    const { useDesktopStore } = await import("/src/lib/state.ts");
    return useDesktopStore.getState().paths.map((path) => path.steps.filter((step) => step.addedStat === "respec").length);
  });
  expect(respecs[0]).toBeGreaterThan(0);
  await expect(page.locator(".path-chart .path-change-marker")).toHaveCount(respecs[0] + respecs[1]);
  await expect(page.locator(".path-chart .chart-legend")).toContainText("Respec");
  await expect(page.locator(".plan-step.kind-respec")).toHaveCount(respecs[0]);
  await expect.poll(() => page.locator(".path-chart").evaluate(
    (node) => node.scrollWidth <= node.clientWidth + 1,
  )).toBe(true);
  await expect.poll(() => page.evaluate(
    () => document.documentElement.scrollWidth <= document.documentElement.clientWidth + 1,
  )).toBe(true);
  await expect.poll(() => page.locator(".paths-panel").evaluate((node) => getComputedStyle(node).overflowY)).toBe("auto");

  await page.getByRole("navigation").getByRole("button", { name: "Affinity Watch" }).click();
  await page.getByRole("button", { name: "Watch affinities" }).click();
  const affinityRankings = page.getByRole("table", { name: "Affinity watch rankings" });
  await expect(affinityRankings).toContainText("Keen");
  // The preview's best affinity never changes: the verdict says so and no crossover is drawn.
  await expect(page.locator(".affinity-verdict")).toHaveText(/^Blood stays best from Lv \d+ to \d+\.$/);
  await expect(page.locator(".affinity-chart")).not.toContainText("Best-affinity crossover");
  await expect(page.getByRole("table", { name: "Affinity watch breakpoints" })).toHaveCount(0);
  await expect(page.locator(".affinity-plot svg")).toBeVisible();
  await expect(affinityRankings).toContainText("Occult");
  await expect(page.locator(".analysis-progress:visible")).toHaveAttribute("data-analysis-status", "completed");
  await page.getByRole("spinbutton", { name: "Levels ahead" }).fill("5");
  await expect(page.locator(".analysis-progress:visible")).toHaveAttribute("data-analysis-status", "ready");
});

test("somber-only exact search uses the somber upgrade cap", async ({ page }) => {
  await page.goto("/");

  await page.getByRole("spinbutton", { name: "STR", exact: true }).fill("60");
  await page.getByRole("spinbutton", { name: "STR", exact: true }).press("Enter");
  await expect(page.getByRole("spinbutton", { name: "Level", exact: true })).toHaveValue("57");
  await openEditor(page, "Upgrades");
  await expect(page.getByRole("spinbutton", { name: "Standard Upgrade" })).toHaveValue("25");
  await expect(page.getByRole("spinbutton", { name: "Somber Upgrade" })).toHaveValue("10");
  await page.getByRole("button", { name: "Use exact levels" }).click();
  await openEditor(page, "Loadout");
  await page.getByRole("group", { name: "Reinforcement", exact: true }).getByRole("button", { name: "Somber", exact: true }).click();

  await page.getByRole("button", { name: "Search" }).click();
  await expect(page.getByText("1 ranked row")).toBeVisible();
  await expect(page.getByRole("grid", { name: "Ranked builds" })).toContainText("Somber");
  await expect(page.getByRole("grid", { name: "Ranked builds" })).toContainText("Ancient Meteoric Ore Greatsword");
  await expect(page.getByRole("grid", { name: "Ranked builds" })).toContainText("+10");
});

test("original weapon type and affinity selectors support multiple checks", async ({ page }) => {
  await page.goto("/");

  await chooseSearchableOption(page, "Weapon", "Uchigatana");
  await expect(page.getByRole("combobox", { name: "Weapon", exact: true })).toHaveValue("Uchigatana");
  await expect(page.getByText(/Weapon types & affinities/)).toHaveCount(0);

  // A type filter keeps the chosen weapon and skill and says how to clear them.
  await pickFilter(page, "Weapon type", "Katana");
  // Clicking a row's name includes it, and the picker stays open for more choices.
  const typePicker = page.getByRole("group", { name: "Weapon type", exact: true });
  await typePicker.locator("li", { hasText: "Colossal Sword" }).locator(".picker-option-name").click();
  await expect(typePicker).toBeVisible();
  await expect(typePicker.getByRole("button", { name: "Include Colossal Sword", exact: true })).toHaveAttribute("aria-pressed", "true");
  await expect(typePicker.locator(".picker-summary")).toHaveText("Colossal Sword, Katana");
  // Escape leaves the picker for the editor and returns focus to the field that opened it.
  await page.keyboard.press("Escape");
  await expect(typePicker).toBeHidden();
  await expect(filterTrigger(page, "Weapon type")).toBeFocused();
  await expect(filterTrigger(page, "Weapon type")).toContainText("Colossal Sword, Katana");
  await expect(page.getByRole("dialog", { name: "Loadout", exact: true })).toBeVisible();
  await expect(page.getByRole("combobox", { name: "Weapon", exact: true })).toHaveValue("Uchigatana");
  await expect(page.locator(".loadout-conflict")).toContainText("Uchigatana stays chosen");

  await pickFilter(page, "Affinity", "Blood");
  await pickFilter(page, "Affinity", "Keen");
  await leavePicker(page, "Affinity");
  await expect(filterTrigger(page, "Affinity")).toContainText("Blood");
  await expect(filterTrigger(page, "Affinity")).toContainText("Keen");
  await expect(filterTrigger(page, "Affinity")).toBeFocused();
  await page.getByRole("button", { name: "Clear weapon and skill" }).click();
  await expect(page.getByRole("combobox", { name: "Weapon", exact: true })).toHaveValue("Any weapon");
  await expect(page.locator(".loadout-conflict")).toHaveCount(0);
  await page.getByRole("button", { name: "Reset weapon filters" }).click();
  await expect(filterTrigger(page, "Weapon type")).toContainText("Any weapon type");
  await expect(filterTrigger(page, "Affinity")).toContainText("Any affinity");
  await expect(page.getByRole("button", { name: "Reset weapon filters" })).toBeDisabled();

  await chooseSearchableOption(page, "Weapon", "Uchigatana");
  await expect(filterTrigger(page, "Weapon type")).toContainText("Any weapon type");
});

test("weapon filters include, exclude, and clear each row", async ({ page }) => {
  await page.goto("/");

  await pickFilter(page, "Weapon type", "Katana");
  const picker = page.getByRole("group", { name: "Weapon type", exact: true });
  const summary = picker.locator(".picker-summary");
  await expect(summary).toHaveText("Katana");
  await pickFilter(page, "Weapon type", "Katana", "Exclude");
  await expect(picker.getByRole("button", { name: "Include Katana", exact: true })).toHaveAttribute("aria-pressed", "false");
  await expect(picker.getByRole("button", { name: "Exclude Katana", exact: true })).toHaveAttribute("aria-pressed", "true");
  const katanaRow = picker.locator("li").filter({ has: page.getByRole("button", { name: "Exclude Katana", exact: true }) });
  await expect(katanaRow.locator(".picker-option-state")).toHaveText("Excluded");
  await expect(summary).toHaveText("Excluding Katana");
  await leavePicker(page, "Weapon type");
  await expect(filterTrigger(page, "Weapon type")).toContainText("Excluding Katana");
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("1 ranked row")).toBeVisible();

  // Pressing the active choice again clears the row.
  await pickFilter(page, "Weapon type", "Katana", "Exclude");
  await expect(summary).toHaveText("Any weapon type");
  await expect(katanaRow.locator(".picker-option-state")).toHaveCount(0);
});

test("a type filter that leaves out the searched weapon names the conflict", async ({ page }) => {
  await page.goto("/");
  await chooseSearchableOption(page, "Weapon", "Uchigatana");
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText(/^\d+ ranked rows?$/)).toBeVisible();

  await pickFilter(page, "Weapon type", "Katana", "Exclude");
  await leavePicker(page, "Weapon type");
  const conflict = page.locator(".loadout-conflict");
  await expect(conflict).toHaveAttribute("role", "status");
  await expect(conflict).toContainText("Uchigatana is a Katana, which the weapon type filter leaves out");
  await pickFilter(page, "Weapon type", "Katana", "Exclude");
  await leavePicker(page, "Weapon type");
  await expect(conflict).toHaveCount(0);
});

test("starting class optimization and stat reset keep the level budget valid", async ({ page }) => {
  await page.goto("/");

  const stats = ["VIG", "MND", "END", "STR", "DEX", "INT", "FAI", "ARC"];
  const before = await Promise.all(stats.map((stat) => page.getByRole("spinbutton", { name: stat, exact: true }).inputValue()));
  await openEditor(page, "Class");
  await page.getByRole("button", { name: "Find lowest-level starting class" }).click();
  await expect(page.getByRole("combobox", { name: "Starting class" })).toHaveValue("Samurai");
  await expect(page.getByRole("spinbutton", { name: "Level", exact: true })).toHaveValue("9");
  await expect(page.locator(".class-result")).toContainText("Samurai, level 9");
  for (const [index, stat] of stats.entries()) {
    await expect(page.getByRole("spinbutton", { name: stat, exact: true })).toHaveValue(before[index]);
  }

  await chooseSearchableOption(page, "Starting class", "Wretch");
  await page.getByRole("button", { name: "Reset stats" }).click();
  await expect(page.getByRole("spinbutton", { name: "Level", exact: true })).toHaveValue("1");
  for (const stat of ["VIG", "MND", "END", "STR", "DEX", "INT", "FAI", "ARC"]) {
    await expect(page.getByRole("spinbutton", { name: stat, exact: true })).toHaveValue("10");
  }
});

test("compare combines multiple types and affinities with Smithing and Somber toggles", async ({ page }) => {
  await page.goto("/");
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await page.locator(".result-row").first().click();
  await openCompare(page);

  await expect.poll(async () => {
    const header = await page.locator(".compare-workspace-header").boundingBox();
    const summary = await page.locator(".compare-workspace-header .selected-summary").boundingBox();
    return Boolean(header && summary && summary.y + summary.height < header.y + header.height - 3);
  }).toBe(true);
  await expect(page.getByRole("list", { name: "Active comparison filters" })).toHaveCount(0);
  await expect(page.locator(".compare-toolbar")).toContainText("Current ranked rivals");

  await pickFilter(page, "Compare weapon type", "Great Katana");
  await pickFilter(page, "Compare weapon type", "Katana");
  await pickFilter(page, "Compare affinity", "Unique");
  await pickFilter(page, "Compare affinity", "Keen");
  await leavePicker(page, "Compare affinity");
  const filtersPanel = page.getByRole("dialog", { name: "Comparison filters", exact: true });
  // Every filter control sits inside the open panel, which stays inside the window.
  await expect.poll(() => filtersPanel.evaluate((panel) => {
    const box = panel.getBoundingClientRect();
    const controls = [...panel.querySelectorAll(".searchable-select > input, .multi-select-trigger, .segmented button")];
    return controls.length === 7 && box.left >= 0 && box.right <= window.innerWidth && box.bottom <= window.innerHeight
      && controls.every((control) => {
        const bounds = control.getBoundingClientRect();
        return bounds.width > 0 && bounds.left >= box.left && bounds.right <= box.right + 1;
      });
  })).toBe(true);
  const chips = page.getByRole("list", { name: "Active comparison filters" });
  await expect(chips.getByRole("listitem")).toHaveText([/Type\s*Great Katana/, /Type\s*Katana/, /Affinity\s*Keen/, /Affinity\s*Unique/, /Skill\s*Automatic/]);
  await expect(page.getByRole("button", { name: "Comparison filters: 5 active", exact: true })).toBeVisible();
  // The chip row stays one band inside the toolbar.
  await expect.poll(() => page.locator(".compare-toolbar").evaluate((toolbar) => {
    const box = toolbar.getBoundingClientRect();
    return [...toolbar.querySelectorAll(".scope-chip, .chip-action")].every((chip) => {
      const bounds = chip.getBoundingClientRect();
      return bounds.right <= box.right + 1 && bounds.height <= 34;
    });
  })).toBe(true);
  const reinforcement = page.getByRole("group", { name: "Compare reinforcement" });
  await expect(reinforcement.getByRole("button", { name: "All", exact: true })).toHaveAttribute("aria-pressed", "true");
  await reinforcement.getByRole("button", { name: "Somber", exact: true }).click();

  const targetLane = page.locator(".compare-lane").nth(1);
  await expect(targetLane).toContainText("Ancient Meteoric Ore Greatsword");
  await expect(targetLane).toContainText("Unique");
  await expect(chips.getByRole("listitem").last()).toHaveText(/Reinforcement\s*Somber$/);

  // A comparison saved with neither reinforcement still explains itself.
  await page.evaluate(async () => {
    const { useDesktopStore } = await import("/src/lib/state.ts");
    useDesktopStore.getState().patchCompareControls({ includeSmithing: false, includeSomber: false });
  });
  await expect(targetLane).toContainText("Select Smithing, Somber, or both");
  await reinforcement.getByRole("button", { name: "Standard (Smithing)", exact: true }).click();
  await expect(targetLane).toContainText("Uchigatana");
  await expect(targetLane).toContainText("Keen");
  await expect(chips.getByRole("listitem").last()).toHaveText(/Reinforcement\s*Standard \(Smithing\)/);

  await page.keyboard.press("Escape");
  await expect(filtersPanel).toBeHidden();
  await expect(page.getByRole("button", { name: /^Comparison filters: / })).toBeFocused();
  await chips.getByRole("button", { name: "Remove Type Great Katana", exact: true }).click();
  await expect(chips.getByRole("listitem")).toHaveCount(5);
  await expect(chips.getByRole("listitem")).toHaveText([/Types*Katana/, /Affinitys*Keen/, /Affinitys*Unique/, /Skills*Automatic/, /Reinforcements*Standard \(Smithing\)/]);
  await page.getByRole("button", { name: "Use ranked rivals", exact: true }).click();
  await expect(chips).toHaveCount(0);
  await expect(page.locator(".compare-default")).toHaveText("Current ranked rivals");
});

test("comparison pins survive custom filters and navigation until explicitly cleared", async ({ page }) => {
  await page.goto("/");
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("4 ranked rows")).toBeVisible();

  const occult = page.locator(".result-row").nth(1);
  const keen = page.locator(".result-row").nth(2);
  await occult.click();
  await keen.getByRole("button", { name: /^Compare / }).click();
  await openCompare(page);
  await expect(page.locator(".compare-default")).toHaveText("1 pinned target");
  await expect(page.locator(".compare-lane", { hasText: "Pinned #1" })).toContainText("Keen");

  await page.getByRole("button", { name: "Clear 1 pinned target" }).click();
  await expect(page.locator(".compare-lane", { hasText: "Selected" })).toContainText("Occult");
  await expect(page.locator(".compare-default")).toHaveText("Current ranked rivals");

  await page.getByRole("navigation").getByRole("button", { name: "Rankings" }).click();
  await occult.getByRole("button", { name: /^Compare / }).click();
  await openCompare(page);
  await expect(page.getByText(/pinned target is already the selected baseline/i)).toBeVisible();
  const savedPins = await page.evaluate(() => localStorage.getItem("tarnisheds-arsenal.compareBench.v1.vanilla"));

  await pickFilter(page, "Compare weapon type", "Great Katana");
  await expect(page.getByRole("button", { name: "Clear 1 pinned target" })).toBeVisible();
  await leavePicker(page, "Compare weapon type");
  await expect(page.getByRole("combobox", { name: "Compare weapon" })).toHaveValue("Best Great Katana");
  const bestType = page.locator(".compare-lane", { hasText: "Best Great Katana" });
  await expect(bestType).toContainText("Ancient Meteoric Ore Greatsword");

  await pickFilter(page, "Compare weapon type", "Great Katana", "Exclude");
  await pickFilter(page, "Compare weapon type", "Katana");
  await expect(page.locator(".compare-lane", { hasText: "Best Katana" })).toContainText("Uchigatana");
  await pickFilter(page, "Compare weapon type", "Katana", "Exclude");
  await pickFilter(page, "Compare weapon type", "Great Katana", "Exclude");
  await pickFilter(page, "Compare weapon type", "Great Katana");
  await expect(bestType).toContainText("Ancient Meteoric Ore Greatsword");

  await page.getByRole("navigation").getByRole("button", { name: "Rankings" }).click();
  await openCompare(page);
  await expect(bestType).toContainText("Ancient Meteoric Ore Greatsword");
  expect(await page.evaluate(() => localStorage.getItem("tarnisheds-arsenal.compareBench.v1.vanilla"))).toBe(savedPins);
  await page.getByRole("button", { name: "Use pinned targets", exact: true }).click();
  await openEditor(page, "Comparison filters");
  await expect(filterTrigger(page, "Compare weapon type")).toContainText("Any weapon type");
  await expect(page.getByText(/pinned target is already the selected baseline/i)).toBeVisible();

  await page.getByRole("navigation").getByRole("button", { name: "Rankings" }).click();
  await keen.getByRole("button", { name: /^Compare / }).click();
  await openCompare(page);
  await openEditor(page, "Comparison filters");
  await expect(filterTrigger(page, "Compare weapon type")).toContainText("Any weapon type");
  await expect(page.locator(".compare-default")).toHaveText("2 pinned targets");
  await expect(page.locator(".compare-lane", { hasText: "Pinned #2" })).toContainText("Keen");
  await expect(page.locator(".compare-lane", { hasText: "Selected" })).toContainText("Occult");
  await page.getByRole("button", { name: "Clear 2 pinned targets", exact: true }).click();
  await expect(page.locator(".compare-default")).toHaveText("Current ranked rivals");
  await expect(page.getByRole("button", { name: /^Clear \d+ pinned target/ })).toHaveCount(0);
  await expect(page.locator(".compare-lane", { hasText: "Selected" })).toContainText("Occult");
  expect(await page.evaluate(() => JSON.parse(localStorage.getItem("tarnisheds-arsenal.compareBench.v1.vanilla")!).rows)).toEqual([]);
});

test("ranked rows select the exact build with mouse and keyboard", async ({ page }) => {
  await page.goto("/");
  await page.getByRole("button", { name: "Search" }).click();
  await expect(page.getByText("4 ranked rows")).toBeVisible();

  const fourthRow = page.locator(".result-row").nth(3);
  const weaponName = (await fourthRow.locator(".weapon-cell strong").textContent())?.trim();
  expect(weaponName).toBeTruthy();

  await fourthRow.click();
  await expect(fourthRow).toHaveAttribute("aria-selected", "true");
  await expect(page.locator(".selected-build strong")).toHaveText(weaponName ?? "");

  await page.getByRole("button", { name: "Save build", exact: true }).click();
  await openSection(page, "Saved Builds");
  await expect(page.getByRole("textbox", { name: "Name", exact: true })).toBeFocused();

  const thirdRow = page.locator(".result-row").nth(2);
  await thirdRow.focus();
  await thirdRow.press("Enter");
  await expect(thirdRow).toHaveAttribute("aria-selected", "true");
  await expect(page.locator(".selected-build")).toContainText("Keen / Seppuku / +25");
  const hoveredRow = page.locator(".result-row").nth(1);
  await hoveredRow.hover();
  await expect.poll(() => hoveredRow.evaluate((row) => {
    const background = getComputedStyle(row).backgroundColor;
    return [...row.children].slice(0, 2).every(cell => getComputedStyle(cell).backgroundColor === background);
  })).toBe(true);
  // Token-column keys live once in the header and must line up with every row's values.
  await expect.poll(() => page.evaluate(() => {
    const centers = (nodes: Iterable<Element>) => [...nodes].map((node) => {
      const box = node.getBoundingClientRect();
      return box.left + box.width / 2;
    });
    const keys = centers(document.querySelectorAll(".result-head .token-keys > span"));
    return [...document.querySelectorAll(".result-row")].every((row) => {
      const values = centers(row.querySelectorAll(".metric-token"));
      return values.length === keys.length && values.every((center, index) => Math.abs(center - keys[index]) < 1);
    });
  })).toBe(true);
});

test("saved family filters can be cleared without editing the saved build", async ({ page }) => {
  await page.goto("/");
  await openSection(page, "Saved Builds");
  await page.getByRole("button", { name: "Save new" }).click();
  await expect(page.getByText(/Saved Build Preset/)).toBeVisible();
  await page.evaluate(() => {
    const key = Object.keys(localStorage).find((key) => key.startsWith("tarnisheds-arsenal.savedBuild.v2."));
    if (!key) throw new Error("saved preset was not created");
    const preset = JSON.parse(localStorage.getItem(key) ?? "null");
    // A family the preview data has; loading drops one it does not.
    preset.request.filters.entries = [{ dimension: "weapon_family", id: "weapon:0", mode: "exclude" }];
    localStorage.setItem(key, JSON.stringify(preset));
  });
  await page.reload();
  await openSection(page, "Saved Builds");
  await page.getByRole("button", { name: "Load", exact: true }).click();
  await openEditor(page, "Loadout");
  const reset = page.getByRole("button", { name: "Reset weapon filters" });
  await expect(reset).toBeEnabled();
  await reset.click();
  await expect(reset).toBeDisabled();
  expect(await page.evaluate(() => {
    const key = Object.keys(localStorage).find((key) => key.startsWith("tarnisheds-arsenal.savedBuild.v2."));
    return JSON.parse(localStorage.getItem(key!)!).request.filters.entries;
  })).toEqual([{ dimension: "weapon_family", id: "weapon:0", mode: "exclude" }]);
});

test("stale saved builds offer explicit input-only loading or recompute migration", async ({ page }) => {
  await page.goto("/");
  await page.getByRole("button", { name: "Search" }).click();
  await expect(page.getByText("4 ranked rows")).toBeVisible();
  await openSection(page, "Saved Builds");
  await page.getByRole("button", { name: "Save new" }).click();
  // Unnamed saves take the selected build's name, as the game names weapons.
  await expect(page.getByText(/Saved Blood Uchigatana \+25/)).toBeVisible();
  await expect(page.locator(".saved-build-status")).toHaveText("Saved with the current game data");
  await expect(page.locator(".saved-build-status")).toHaveAttribute("title", /^profile vanilla · dataset vanilla-1\.17\.2-r2 · schema \d+ · model /);

  await page.evaluate(() => {
    const presetKey = Object.keys(localStorage).find((key) => key.startsWith("tarnisheds-arsenal.savedBuild.v2."));
    if (!presetKey) throw new Error("saved preset was not created");
    const preset = JSON.parse(localStorage.getItem(presetKey) ?? "null");
    preset.dataVersion = "1:old-dataset:old-model";
    localStorage.setItem(presetKey, JSON.stringify(preset));
    const indexKey = "tarnisheds-arsenal.savedBuildIndex.v1";
    const index = JSON.parse(localStorage.getItem(indexKey) ?? "null");
    index.builds[0].dataVersion = preset.dataVersion;
    localStorage.setItem(indexKey, JSON.stringify(index));
  });
  await page.reload();

  await openSection(page, "Saved Builds");
  await expect(page.getByText(/Stale.*Results are recomputed on current data when loaded/)).toBeVisible();
  await expect(page.getByRole("button", { name: "Load", exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Migrate data" }).click();
  await expect(page.getByText(/Migrated Blood Uchigatana \+25/)).toBeVisible();
  await expect(page.locator(".saved-build-status")).toHaveText("Saved with the current game data");
  await expect(page.locator(".selected-build")).toContainText("Uchigatana");
});

test("reduced-motion preference drops travel but keeps loaders alive", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto("/");

  // Entrances only fade, and editors open without travel.
  await expect(page.locator(".workspace-stage > .rankings-panel")).toHaveCSS("animation-name", "stage-enter");
  const closedEditor = page.locator(".popover-panel").first();
  await expect(closedEditor).toHaveCSS("transition-property", "opacity, display, overlay");
  // Without discrete display and overlay a closing editor would vanish instead of fading.
  await expect(closedEditor).toHaveCSS("transition-behavior", "normal, allow-discrete, allow-discrete");
  await expect(closedEditor).toHaveCSS("transform", "none");
  // A loader pulses in place instead of freezing after one frame.
  await page.evaluate(() => {
    const loader = document.createElement("span");
    loader.className = "skeleton reduced-motion-probe";
    document.body.append(loader);
  });
  const probe = page.locator(".reduced-motion-probe");
  await expect(probe).toHaveCSS("animation-name", "reduced-pulse");
  await expect(probe).toHaveCSS("animation-iteration-count", "infinite");
  expect(await page.evaluate(() => getComputedStyle(document.querySelector(".reduced-motion-probe")!, "::after").animationName)).toBe("none");
});

for (const reducedMotion of ["reduce", "no-preference"] as const) {
  test(`Compare's upgrade matrix scrolls ${reducedMotion === "reduce" ? "instantly" : "smoothly"} with ${reducedMotion} motion`, async ({ page }) => {
    await page.emulateMedia({ reducedMotion });
    await page.goto("/");
    await page.getByRole("button", { name: "Search", exact: true }).click();
    await expect(page.getByText("4 ranked rows")).toBeVisible();
    await openCompare(page);
    await page.evaluate(() => {
      const scrolls: string[] = [];
      Object.assign(window, { matrixScrolls: scrolls });
      const wrap = document.querySelector<HTMLElement>(".matrix-wrap")!;
      const scrollTo = wrap.scrollTo.bind(wrap);
      wrap.scrollTo = ((options: ScrollToOptions) => {
        scrolls.push(String(options.behavior));
        scrollTo(options);
      }) as typeof wrap.scrollTo;
    });
    await page.locator(".matrix-toolbar").getByRole("button", { name: "Scroll upgrade matrix to +0", exact: true }).click();
    expect(await page.evaluate(() => (window as any).matrixScrolls)).toEqual([reducedMotion === "reduce" ? "auto" : "smooth"]);
  });
}

test("searchable selects expose keyboard and screen-reader state", async ({ page }) => {
  await page.goto("/");
  await openEditor(page, "Class");
  const classField = page.getByRole("combobox", { name: "Starting class" });
  await expect(classField).not.toHaveAttribute("aria-controls");

  await classField.focus();
  await classField.press("ArrowDown");
  await expect(classField).toHaveAttribute("aria-expanded", "true");
  await expect(classField).toHaveAttribute("aria-activedescendant", /option-/);
  const listbox = page.getByRole("listbox", { name: "Starting class" });
  await expect(classField).toHaveAttribute("aria-controls", (await listbox.getAttribute("id"))!);
  // The popup sits outside the label, and the listbox holds only unfocusable options.
  expect(await listbox.evaluate((node) => node.closest("label") === null && node.children.length > 0
    && [...node.children].every((child) => child.getAttribute("role") === "option" && (child as HTMLElement).tabIndex === -1))).toBe(true);
  await expect(page.locator(".select-status").filter({ hasText: /matches/ }).first()).toBeVisible();
  await classField.press("Escape");
  await expect(classField).toHaveValue("Samurai");

  await classField.fill("Wre");
  await expect(page.locator(".select-status").filter({ hasText: "1 match" }).first()).toBeVisible();
  await classField.press("Enter");
  await expect(classField).toHaveValue("Wretch");

  await classField.fill("not-a-class");
  await expect(page.getByText("No matches").first()).toBeVisible();
  await classField.press("Escape");
  await expect(classField).toHaveValue("Wretch");

  await classField.fill("Vagabond");
  await classField.press("Tab");
  await expect(classField).toHaveValue("Vagabond");
});

test("1366px layout survives 125 percent text scaling and long labels", async ({ page }) => {
  await page.setViewportSize({ width: 1366, height: 768 });
  await page.goto("/");
  await page.evaluate(() => { document.documentElement.style.fontSize = "17.5px"; });
  await chooseSearchableOption(page, "Weapon", "Ancient Meteoric Ore Greatsword");

  await expect(page.getByRole("button", { name: "Search", exact: true })).toBeVisible();
  await expect(page.getByRole("navigation")).toBeVisible();
  await expect.poll(() => page.evaluate(() => document.body.scrollWidth <= window.innerWidth + 2)).toBe(true);
  await expect.poll(() => page.evaluate(() => document.body.scrollHeight <= window.innerHeight + 2)).toBe(true);
});

async function chooseSearchableOption(page: import("@playwright/test").Page, label: string, option: string) {
  await openEditorFor(page, label);
  const field = page.getByRole("combobox", { name: label, exact: true });
  await field.fill(option);
  await page.keyboard.press("Enter");
}

test("analysis controls align inputs with buttons and the level plan lists every step", async ({ page }) => {
  await page.goto("/");
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("4 ranked rows")).toBeVisible();
  const nav = page.getByRole("navigation");
  await nav.getByRole("button", { name: "Compare", exact: true }).click();
  await expect(page.getByText("Comparison current", { exact: true })).toBeVisible();
  for (const width of [1200, 1294, 1650]) {
    await page.setViewportSize({ width, height: 856 });
    for (const workspace of ["Paths", "Affinity Watch"]) {
      await nav.getByRole("button", { name: workspace, exact: true }).click();
      await expect.poll(() => page.locator(".analysis-workspace-header .header-controls:visible").evaluate((controls) => {
        const group = controls.getBoundingClientRect();
        const header = controls.parentElement!.getBoundingClientRect();
        const headerStyle = getComputedStyle(controls.parentElement!);
        const input = controls.querySelector("input")!;
        const field = input.getBoundingClientRect();
        return Math.abs(group.right - (header.right - parseFloat(headerStyle.paddingRight) - parseFloat(headerStyle.borderRightWidth))) < 1
          && [...controls.querySelectorAll("button")].every(button => {
            const bounds = button.getBoundingClientRect();
            return Math.abs(bounds.top - field.top) < 1 && Math.abs(bounds.bottom - field.bottom) < 1;
          })
          && getComputedStyle(input).textAlign === "center";
      })).toBe(true);
    }
  }
  await page.setViewportSize({ width: 1294, height: 856 });
  await nav.getByRole("button", { name: "Paths", exact: true }).click();
  await page.getByRole("button", { name: "Plan levels", exact: true }).click();
  await expect(page.locator(".analysis-progress:visible")).toHaveAttribute("data-analysis-status", "completed");
  await page.evaluate(async () => {
    const modulePath = "/src/lib/state.ts";
    const { useDesktopStore } = await import(modulePath);
    const state = useDesktopStore.getState();
    state.setPaths(state.paths.map((path: any, lane: number) => {
      let stats = { ...path.steps[0].stats };
      return {
        ...path,
        steps: Array.from({ length: 41 }, (_, index) => {
          if (index === 4) stats = { ...stats, strStat: stats.strStat - 2, dex: stats.dex + 3 };
          else if (index && index !== 2) stats = { ...stats, dex: stats.dex + 1 };
          return {
            ...path.steps[0], stats, level: 9 + index, metric: index === 2 ? null : 500 + lane * 100 + (index === 1 ? 0 : index * 2),
            addedStat: index === 4 ? "respec" : index && index !== 2 ? "dex" : null,
            requirementGap: index === 2 ? 3 : 0,
          };
        }),
      };
    }), state.pathSignature);
  });
  // One scrolling list with no pagination: runs of one stat, gaps kept apart, the respec its own step.
  await expect(page.getByRole("combobox", { name: "Path level range" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Next levels" })).toHaveCount(0);
  const summary = page.locator(".plan-summary");
  await expect(summary).toContainText("Lv 9 \u2192 49");
  await expect(summary).toContainText("500 \u2192 580 AR +80");
  await expect(summary).toContainText("Starting stats");
  await expect(summary).toContainText("Final stats");
  await expect(summary).toContainText("Never levelled");
  const steps = page.getByRole("list", { name: "Level-up steps", exact: true }).getByRole("listitem");
  await expect(steps).toHaveCount(5);
  await expect(steps.nth(0)).toContainText("Lv 10");
  await expect(steps.nth(0)).toContainText("DEX +1");
  await expect(steps.nth(0)).toContainText("+0 AR");
  await expect(steps.nth(0)).not.toContainText("\u2212");
  await expect(steps.nth(1)).toContainText("Lv 11");
  await expect(steps.nth(1)).toContainText("No stat changes");
  await expect(steps.nth(1)).toContainText("Gain unavailable");
  await expect(steps.nth(2)).toContainText("Gain unavailable");
  await expect(steps.nth(3)).toContainText(/Lv 13.*Respec: STR \d+\u2192\d+, DEX \d+\u2192\d+.*\+2 AR/);
  await expect(page.locator(".plan-steps")).not.toContainText("RESPEC");
  await expect(steps.nth(4)).toContainText(/Lv 14-49.*DEX \+36.*\+72 AR total.*\+2 per level/);
  // Each step opens to its exact levels, gaps and requirement shortfalls included.
  await steps.nth(1).getByRole("button").click();
  await expect(steps.nth(1).getByRole("button")).toHaveAttribute("aria-expanded", "true");
  await expect(steps.nth(1).getByRole("row").nth(1)).toContainText(/11.*Requirement gap 3.*Unavailable.*Gain unavailable/);
  await page.getByRole("button", { name: "Expand all", exact: true }).click();
  await expect(page.locator(".plan-levels-table tbody tr")).toHaveCount(40);
  await expect(steps.nth(4).getByRole("row").nth(1)).toContainText(/14.*510(?![\d.]).*\+2(?![\d.])/);
  await expect(page.locator(".level-plan")).not.toContainText("\uFFFD");
  // The respec is the one allocation change the chart marks, once per lane.
  await expect(page.locator(".path-chart .path-change-marker")).toHaveCount(2);
  await page.getByRole("group", { name: "Plan for" }).getByRole("button", { name: "Compare", exact: true }).click();
  await expect(summary).toContainText("600 \u2192 680 AR +80");
  await expect.poll(() => page.locator(".level-plan").evaluate(node => node.scrollWidth <= node.clientWidth + 1)).toBe(true);
  // A mode switch keeps the plan on screen, labelled with the mode it was made in, until the next run.
  await page.getByRole("button", { name: "Best per level", exact: true }).click();
  await expect(page.locator(".level-plan")).toHaveCount(1);
  await expect(page.locator(".previous-run-label")).toContainText("Previous run · No respec · Lv 9-49");
  await page.getByRole("button", { name: "Plan levels", exact: true }).click();
  await expect(page.locator(".analysis-progress:visible")).toHaveAttribute("data-analysis-status", "completed");
  await expect(page.locator(".previous-run-label")).toHaveCount(0);
});

async function expectRankingsBoardToFit(page: import("@playwright/test").Page) {
  const board = page.getByRole("grid", { name: "Ranked builds" });
  await expect.poll(() => board.evaluate((node) => node.scrollWidth <= node.clientWidth + 2)).toBe(true);
}

for (const [width, height] of [[1200, 720], [1366, 768], [1650, 950]]) {
  test(`stacked headers do not overlap with 50 rankings at ${width}x${height}`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    await page.goto("/");
    await page.getByRole("button", { name: "Search", exact: true }).click();
    await expect(page.getByText("4 ranked rows")).toBeVisible();
    await page.evaluate(async () => {
      const modulePath = "/src/lib/state.ts";
      const { useDesktopStore } = await import(modulePath);
      const rows = useDesktopStore.getState().rows;
      useDesktopStore.setState({ rows: Array.from({ length: 50 }, (_, index) => rows[index % rows.length]) });
    });
    await expect(page.getByText("50 ranked rows")).toBeVisible();
    const stripFits = () => page.evaluate(() => {
      const strip = document.querySelector(".query-strip")!;
      const box = strip.getBoundingClientRect();
      const tabs = document.querySelector(".workspace-tabs")!.getBoundingClientRect();
      const stage = document.querySelector(".workspace-stage")!.getBoundingClientRect();
      const parts = [...strip.querySelectorAll(".strip-brand, .profile-switch, .strip-token, .strip-actions > *, .ribbon-stat")];
      return box.bottom <= tabs.top + 1 && tabs.bottom <= stage.top + 1 && parts.length > 10
        && strip.scrollWidth <= strip.clientWidth + 1
        && parts.every((node) => {
          const bounds = node.getBoundingClientRect();
          return bounds.width > 0 && bounds.left >= box.left - 1 && bounds.right <= box.right + 1 && bounds.bottom <= box.bottom + 1;
        });
    });
    await expect.poll(stripFits).toBe(true);
    // Column meanings sit in one guide that opens inside the window and also describes each header.
    await expect(page.getByRole("columnheader", { name: "AR" }).getByRole("button")).toHaveAccessibleDescription(/Raw attack rating/);
    await page.getByRole("button", { name: "Column guide", exact: true }).click();
    const guide = page.getByRole("dialog", { name: "Column guide" });
    await expect.poll(() => guide.evaluate((panel) => {
      const box = panel.getBoundingClientRect();
      return box.left >= 0 && box.right <= window.innerWidth && box.bottom <= window.innerHeight && panel.scrollWidth <= panel.clientWidth + 1;
    })).toBe(true);
    await page.keyboard.press("Escape");
    await page.getByRole("navigation").getByRole("button", { name: "Compare", exact: true }).click();
    await expect(page.getByText("Comparison current", { exact: true })).toBeVisible();
    await expect.poll(stripFits).toBe(true);
  });
}

test("ranking actions stay reachable at minimum width with either column layout", async ({ page }) => {
  await page.setViewportSize({ width: 1200, height: 720 });
  await page.goto("/");
  for (const objective of ["Max AR", "Max bleed buildup"]) {
    await openEditor(page, "Objective");
    await page.getByRole("button", { name: objective, exact: true }).click();
    await page.getByRole("button", { name: /^(Search|Update results)$/ }).click();
    await expect(page.getByText("4 ranked rows")).toBeVisible();
    const board = page.locator(".result-board");
    const row = board.locator(".result-row").first();
    for (const edge of ["start", "end"]) {
      await board.evaluate((grid, edge) => { grid.scrollLeft = edge === "start" ? 0 : grid.scrollWidth; }, edge);
      await expect.poll(() => row.evaluate((row) => {
        const board = row.closest(".result-board")!.getBoundingClientRect();
        return [...row.querySelectorAll("button")].every(button => {
          const box = button.getBoundingClientRect();
          return box.left >= board.left && box.right <= board.right
            && button.contains(document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2));
        });
      })).toBe(true);
      const pin = row.getByRole("button", { name: /^(Compare|Unpin) / });
      await pin.click();
      await expect(pin).toHaveAttribute("aria-pressed", "true");
      await pin.click();
      await expect(pin).toHaveAttribute("aria-pressed", "false");
      await row.getByRole("button", { name: /^Lock / }).click({ trial: true });
    }
  }
});

for (const [width, height] of [[1200, 720], [1366, 768], [1650, 950]]) {
  test(`frontend hierarchy and controls fit at ${width}x${height}`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    await page.goto("/");
    const nav = page.getByRole("navigation");
    await expect(nav.getByRole("button", { name: "Rankings", exact: true })).toHaveAttribute("aria-current", "page");
    await openEditor(page, "Objective");
    await expect(page.getByRole("button", { name: "Max AR", exact: true })).toHaveAttribute("aria-pressed", "true");
    await openEditor(page, "Results");
    await expect(page.getByRole("button", { name: "Auto", exact: true })).toHaveAttribute("aria-pressed", "true");
    await page.keyboard.press("Escape");
    await expect.poll(() => page.locator(".strip-ribbon").evaluate((ribbon) => {
      const box = ribbon.getBoundingClientRect();
      return [...ribbon.querySelectorAll(".ribbon-stat, .ribbon-readout")].every((child) => {
        const bounds = child.getBoundingClientRect();
        return bounds.right <= box.right + 1 && child.scrollWidth <= child.clientWidth + 1;
      });
    })).toBe(true);
    await page.getByRole("button", { name: "Search", exact: true }).click();
    await expect(page.getByText("4 ranked rows")).toBeVisible();
    await expect.poll(() => page.locator(".result-row").first().evaluate((row) =>
      [...row.querySelectorAll(".row-combat-stats, .scaling-token-grid")].every(node => node.scrollWidth <= node.clientWidth + 1),
    )).toBe(true);
    await expect.poll(() => page.locator(".result-row").first().evaluate((row) => row.getBoundingClientRect().height)).toBeLessThan(145);
    await expect.poll(() => page.locator(".inspector").evaluate((inspector) => {
      const selected = inspector.querySelector(".selected-build")!;
      const details = [...inspector.querySelectorAll("summary")].find(n => n.textContent === "More details")!;
      return selected.getBoundingClientRect().top < details.getBoundingClientRect().top;
    })).toBe(true);
    await nav.getByRole("button", { name: "Compare", exact: true }).click();
    await expect(page.getByText("Comparison current", { exact: true })).toBeVisible();
    // Search keeps its place on every workspace.
    await expect(page.getByRole("button", { name: "Search", exact: true })).toBeVisible();
    await openEditor(page, "Comparison filters");
    await expect.poll(() => page.getByRole("group", { name: "Compare reinforcement", exact: true }).evaluate((group) => {
      const box = group.getBoundingClientRect();
      const choices = [...group.querySelectorAll("button")];
      return choices.length === 3 && choices.every(choice => choice.getBoundingClientRect().right <= box.right + 1 && choice.scrollWidth <= choice.clientWidth + 1);
    })).toBe(true);
    await page.keyboard.press("Escape");
    await expect.poll(() => page.locator(".compare-deltas").evaluate((table) => {
      const details = document.querySelector(".compare-build-details")!;
      return table.getBoundingClientRect().top < details.getBoundingClientRect().top;
    })).toBe(true);
    await page.getByRole("radio", { name: /Convergence/ }).click();
    await chooseClass(page, "Custom stats");
    await expect(page.getByRole("textbox", { name: "Stat total", exact: true })).toBeVisible();
    await expect(page.getByText(/\d+ free points/)).toHaveCount(0);
    await expect(page.getByText("Redistrib", { exact: true })).toHaveCount(0);
    await expect(page.getByText("Open or partial locks", { exact: true })).toHaveCount(0);
    await expect(page.getByRole("button", { name: /Try .* example/ })).toHaveCount(0);
    await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth + 1)).toBe(true);
  });
}
