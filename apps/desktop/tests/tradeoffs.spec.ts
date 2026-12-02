import { expect, test } from "@playwright/test";
import { openCompare, openSection } from "./editors";

async function searchAndCompare(page: import("@playwright/test").Page) {
  await page.goto("/");
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("4 ranked rows")).toBeVisible();
  await openCompare(page);
}

test("tradeoff views select exact threshold choices and persist an exact apply", async ({ page }) => {
  await searchAndCompare(page);
  await page.evaluate(async () => {
    const { api } = await import("/src/lib/api.ts");
    const original = api.arBleedFrontier;
    (window as any).frontierCalls = 0;
    api.arBleedFrontier = async (...args) => {
      (window as any).frontierCalls++;
      const points = await original(...args);
      // Rounded AR looks eligible at 1%; the exact threshold says otherwise.
      points[1].minimumArLossBps = 101;
      return points;
    };
  });
  const section = page.getByRole("region", { name: "AR and bleed trade-offs" });
  await section.getByRole("button", { name: "Compute trade-offs", exact: true }).click();
  await expect(section.getByRole("status")).toContainText("4 exact trade-off points");
  const shortlist = section.locator(".tradeoff-shortlist");
  await expect(shortlist.locator("tbody tr")).toHaveCount(3);
  await expect(shortlist.getByRole("button", { name: /^Most AR/ })).toContainText("Within 1%");
  const input = section.getByRole("spinbutton", { name: "AR you're willing to lose" });
  await expect(section.locator("#tradeoff-sacrifice-help")).toContainText("this fixed loadout's maximum AR");
  await input.fill("1");
  await expect(section.locator("#tradeoff-sacrifice-points")).toHaveText("up to 7 AR");
  await expect(section.locator(".tradeoff-inspection")).toContainText("Gain 0 bleed buildup");
  await input.fill("1.01");
  await expect(section.locator(".tradeoff-inspection")).toContainText("Gain 5 bleed buildup");
  await input.fill("1.001");
  await expect(section.getByRole("alert")).toContainText("steps of 0.01%");
  await section.getByText("Explore all trade-offs (4)", { exact: true }).click();
  await expect(section.locator(".tradeoff-all tbody tr")).toHaveCount(4);
  const point = section.getByRole("button", { name: /^Point 4:/ });
  await point.press("Enter");
  await expect(point).toHaveAttribute("aria-pressed", "true");
  await expect(section.locator(".tradeoff-inspection")).toContainText("Gain 15 bleed buildup");
  await expect(section.locator(".tradeoff-inspection")).toContainText("VIG 12 / MND 11 / END 13");
  const chosenPointRow = section.locator(".tradeoff-all tbody tr.selected");
  await expect(chosenPointRow).toHaveCount(1);
  const chosenPointAr = await chosenPointRow.locator("td").nth(0).innerText();
  const chosenPointBleed = await chosenPointRow.locator("td").nth(1).innerText();
  expect(chosenPointAr).toBe("665");
  expect(chosenPointBleed).toBe("99");
  expect(await page.evaluate(() => (window as any).frontierCalls)).toBe(1);
  await expect(page.locator(".selected-build")).toContainText("Blood / Seppuku / +25");
  await page.evaluate(async ({ chosenAr, chosenBleed }) => {
    const [{ api }, { useDesktopStore }] = await Promise.all([
      import("/src/lib/api.ts"),
      import("/src/lib/state.ts"),
    ]);
    const selected = useDesktopStore.getState().selected;
    if (!selected) throw new Error("Exact apply fixture requires a selected build.");
    let appliedResult = selected;
    api.startSearch = async request => {
      (window as any).appliedTradeoffRequest = request;
      // Browser preview rows ignore stat locks; this controlled reply exercises the apply/persist path with a lock-compliant result.
      appliedResult = {
        ...selected,
        weaponName: request.weaponName ?? selected.weaponName,
        affinity: request.affinity ?? selected.affinity,
        aowName: request.aowName ?? selected.aowName,
        upgrade: selected.isSomber ? request.somberMaxUpgrade : request.standardMaxUpgrade,
        stats: {
          ...selected.stats,
          strStat: request.lockStr ?? selected.stats.strStat,
          dex: request.lockDex ?? selected.stats.dex,
          intStat: request.lockInt ?? selected.stats.intStat,
          fai: request.lockFai ?? selected.stats.fai,
          arc: request.lockArc ?? selected.stats.arc,
        },
        ar: { ...selected.ar, physical: chosenAr, total: chosenAr },
        bleedBuildup: chosenBleed,
        score: chosenAr,
      };
      (window as any).appliedTradeoffResult = appliedResult;
      return { jobId: "browser-tradeoff-apply" };
    };
    api.searchStatus = async jobId => ({
      progress: null,
      finished: { jobId, cancelled: false, rows: [appliedResult], error: null, setups: 1 },
    });
  }, { chosenAr: Number(chosenPointAr), chosenBleed: Number(chosenPointBleed) });
  await section.getByRole("button", { name: "Use exact allocation", exact: true }).click();
  await expect(page.locator(".result-row")).toHaveCount(1);
  const applied = await page.evaluate(() => (window as any).appliedTradeoffRequest);
  expect(applied).toMatchObject({
    weaponName: "Uchigatana", affinity: "Blood", aowName: "Seppuku",
    objective: "max_ar", exactUpgrade: true, standardMaxUpgrade: 25,
    lockStr: 13, lockDex: 19, lockInt: 9, lockFai: 8, lockArc: 63,
  });
  const appliedRow = page.locator(".result-row").first();
  await expect(appliedRow.locator(".weapon-cell strong")).toHaveText("Uchigatana");
  await expect(appliedRow.locator(".loadout-affinity")).toHaveText("Blood");
  await expect(appliedRow.locator(".loadout-skill")).toHaveText("Seppuku");
  await expect(appliedRow.locator(".loadout-upgrade")).toHaveText("+25");
  expect(await combatStats(appliedRow)).toEqual(["Strength 13", "Dexterity 19", "Intelligence 9", "Faith 8", "Arcane 63"]);
  await expect(appliedRow.locator(".ar-cell strong")).toHaveText("665");
  await expect(page.locator('[aria-label="Bleed buildup: 99"]:visible')).toBeVisible();
  const returnedResult = await page.evaluate(() => (window as any).appliedTradeoffResult);
  expect(returnedResult).toMatchObject({
    weaponName: "Uchigatana", affinity: "Blood", aowName: "Seppuku", upgrade: 25,
    stats: { strStat: 13, dex: 19, intStat: 9, fai: 8, arc: 63 },
    ar: { total: 665 }, bleedBuildup: 99,
  });

  const presetName = `Tradeoff exact apply ${Date.now()}`;
  await openSection(page, "Saved Builds");
  await page.getByRole("textbox", { name: "Name", exact: true }).fill(presetName);
  await page.getByRole("button", { name: "Save new", exact: true }).click();
  await page.getByText(`Saved ${presetName}.`, { exact: true }).waitFor();
  await page.reload();
  await expect(page.getByText("Snapshot loaded", { exact: true })).toBeVisible();
  await page.evaluate(async expected => {
    const { api } = await import("/src/lib/api.ts");
    const solve = api.solveBuild;
    (window as any).reloadedTradeoffSolves = [];
    // Loading now recomputes saved results; keep the controlled, lock-compliant
    // native reply across reload instead of relying on the stat-agnostic preview.
    api.solveBuild = async (base, weaponName, affinity, aowName, signal) => {
      (window as any).reloadedTradeoffSolves.push({ base, weaponName, affinity, aowName });
      if (weaponName === expected.weaponName && affinity === expected.affinity && aowName === expected.aowName
        && base.lockStr === expected.stats.strStat && base.lockDex === expected.stats.dex
        && base.lockInt === expected.stats.intStat && base.lockFai === expected.stats.fai && base.lockArc === expected.stats.arc) {
        return expected;
      }
      return solve(base, weaponName, affinity, aowName, signal);
    };
  }, returnedResult);
  await openSection(page, "Saved Builds");
  await page.getByRole("combobox", { name: "Saved", exact: true }).selectOption({ label: `${presetName} (Vanilla)` });
  await page.getByRole("button", { name: "Load", exact: true }).click();
  await page.getByText(`Loaded ${presetName}; saved results verified on current data.`, { exact: true }).waitFor();
  expect(await page.evaluate(() => (window as any).reloadedTradeoffSolves)).toEqual(expect.arrayContaining([
    expect.objectContaining({
      weaponName: "Uchigatana", affinity: "Blood", aowName: "Seppuku",
      base: expect.objectContaining({ exactUpgrade: true, standardMaxUpgrade: 25,
        lockStr: 13, lockDex: 19, lockInt: 9, lockFai: 8, lockArc: 63 }),
    }),
  ]));
  await expect(page.locator(".result-row")).toHaveCount(1);
  const reloadedRow = page.locator(".result-row").first();
  await expect(reloadedRow.locator(".weapon-cell strong")).toHaveText("Uchigatana");
  await expect(reloadedRow.locator(".loadout-affinity")).toHaveText("Blood");
  await expect(reloadedRow.locator(".loadout-skill")).toHaveText("Seppuku");
  await expect(reloadedRow.locator(".loadout-upgrade")).toHaveText("+25");
  expect(await combatStats(reloadedRow)).toEqual(["Strength 13", "Dexterity 19", "Intelligence 9", "Faith 8", "Arcane 63"]);
  await expect(reloadedRow.locator(".ar-cell strong")).toHaveText("665");
  await expect(page.locator('[aria-label="Bleed buildup: 99"]:visible')).toBeVisible();
  await expect(page.locator(".selected-build")).toContainText("Blood / Seppuku / +25");
  expect((await combatStats(page.locator(".inspector"))).map(stat => stat?.split(",")[0]))
    .toEqual(["Strength 13", "Dexterity 19", "Intelligence 9", "Faith 8", "Arcane 63"]);
  const reloadedState = await page.evaluate(async () => {
    const { useDesktopStore } = await import("/src/lib/state.ts");
    const state = useDesktopStore.getState();
    return { selected: state.selected, request: state.request };
  });
  expect(reloadedState.selected).toEqual(returnedResult);
  expect(reloadedState.request).toMatchObject({
    lockStr: 13, lockDex: 19, lockInt: 9, lockFai: 8, lockArc: 63,
    weaponName: "Uchigatana", affinity: "Blood", aowName: "Seppuku", exactUpgrade: true,
  });
  await page.getByRole("navigation").getByRole("button", { name: "Compare", exact: true }).click();
  await page.getByText("Comparison current", { exact: true }).waitFor();
  await expect(page.getByRole("region", { name: "AR and bleed trade-offs" })).toContainText("All five combat locks are active, so there is no stat allocation left to vary.");
});

test("Build Detail opens and calculates the selected build's AR and bleed trade-offs", async ({ page }) => {
  await page.goto("/");
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("4 ranked rows")).toBeVisible();
  await page.locator(".inspector").getByRole("button", { name: "Explore AR and bleed trade-offs", exact: true }).click();
  await expect(page.getByRole("navigation").getByRole("button", { name: "Compare", exact: true })).toHaveAttribute("aria-current", "page");
  const section = page.getByRole("region", { name: "AR and bleed trade-offs" });
  await expect(section).toBeFocused();
  await expect(section.getByRole("status")).toHaveText("4 exact trade-off points ready.");
  await expect(section.getByRole("spinbutton", { name: "AR you're willing to lose" })).toHaveValue("5");
  await expect(section.locator("#tradeoff-sacrifice-points")).toHaveText("up to 35 AR");
});

test("singleton frontier explains tied allocations", async ({ page }) => {
  await searchAndCompare(page);
  await page.evaluate(async () => {
    const { api } = await import("/src/lib/api.ts");
    const original = api.arBleedFrontier;
    api.arBleedFrontier = async (...args) => [(await original(...args))[0]];
  });
  const section = page.getByRole("region", { name: "AR and bleed trade-offs" });
  await expect(section).not.toContainText("Only one non-dominated AR / bleed outcome exists under these constraints; other allocations may tie.");
  await section.getByRole("button", { name: "Compute trade-offs", exact: true }).click();
  await expect(section.getByRole("status")).toHaveText("1 exact trade-off point ready.");
  await expect(section).toContainText("Only one non-dominated AR / bleed outcome exists under these constraints; other allocations may tie.");
  await expect(section.locator(".tradeoff-header")).toContainText("Only one non-dominated");
});

async function holdFrontier(page: import("@playwright/test").Page) {
  await page.evaluate(async () => {
    const { api } = await import("/src/lib/api.ts");
    const original = api.arBleedFrontier;
    const probe = { aborted: false, finish: () => undefined as void };
    // The frontier waits for the test, so tab switches and edits happen while it runs.
    api.arBleedFrontier = (base, selected, signal) => new Promise((resolve, reject) => {
      probe.finish = () => { void original(base, selected).then(resolve, reject); };
      signal?.addEventListener("abort", () => {
        probe.aborted = true;
        reject(new DOMException("Calculation stopped.", "AbortError"));
      });
    });
    Object.assign(window, { frontierProbe: probe });
  });
}

test("a pending frontier keeps running while Compare is hidden and lands on return", async ({ page }) => {
  await searchAndCompare(page);
  await holdFrontier(page);
  await page.getByRole("button", { name: "Compute trade-offs", exact: true }).click();
  await expect(page.locator(".loadout-tradeoffs").getByRole("status")).toContainText("Calculating");
  await page.getByRole("navigation").getByRole("button", { name: "Rankings", exact: true }).click();
  await page.evaluate(() => (window as any).frontierProbe.finish());
  await page.getByRole("navigation").getByRole("button", { name: "Compare", exact: true }).click();
  await expect(page.locator(".loadout-tradeoffs").getByRole("status")).toContainText("4 exact trade-off points ready");
  expect(await page.evaluate(() => (window as any).frontierProbe.aborted)).toBe(false);
});

test("a finished frontier and its chosen point survive leaving Compare", async ({ page }) => {
  await searchAndCompare(page);
  await page.evaluate(async () => {
    const { api } = await import("/src/lib/api.ts");
    const original = api.arBleedFrontier;
    (window as any).frontierCalls = 0;
    api.arBleedFrontier = async (...args) => { (window as any).frontierCalls++; return original(...args); };
  });
  const section = page.getByRole("region", { name: "AR and bleed trade-offs" });
  await section.getByRole("button", { name: "Compute trade-offs", exact: true }).click();
  await expect(section.getByRole("status")).toContainText("4 exact trade-off points ready");
  await section.getByText("Explore all trade-offs (4)", { exact: true }).click();
  await section.getByRole("button", { name: /^Point 4:/ }).click();
  await expect(section.getByRole("button", { name: /^Point 4:/ })).toHaveAttribute("aria-pressed", "true");

  await page.keyboard.press("Control+1");
  await expect(page.getByRole("navigation").getByRole("button", { name: "Rankings", exact: true })).toHaveAttribute("aria-current", "page");
  await page.keyboard.press("Control+2");
  await expect(section.getByRole("status")).toContainText("4 exact trade-off points ready");
  await expect(section.getByRole("button", { name: /^Point 4:/ })).toHaveAttribute("aria-pressed", "true");
  await expect(section.locator(".tradeoff-inspection")).toContainText("Gain 15 bleed buildup");
  expect(await page.evaluate(() => (window as any).frontierCalls)).toBe(1);
});

test("an input change while Compare is hidden cancels a pending frontier", async ({ page }) => {
  await searchAndCompare(page);
  await holdFrontier(page);
  await page.getByRole("button", { name: "Compute trade-offs", exact: true }).click();
  await expect(page.locator(".loadout-tradeoffs").getByRole("status")).toContainText("Calculating");
  await page.getByRole("navigation").getByRole("button", { name: "Rankings", exact: true }).click();
  await page.getByRole("checkbox", { name: "Two-handing", exact: true }).check();
  await expect.poll(() => page.evaluate(() => (window as any).frontierProbe.aborted)).toBe(true);
});

test("a frontier cancelled while Compare is hidden is ready again when its context returns", async ({ page }) => {
  await searchAndCompare(page);
  await holdFrontier(page);
  const section = page.getByRole("region", { name: "AR and bleed trade-offs" });
  await section.getByRole("button", { name: "Compute trade-offs", exact: true }).click();
  await expect(section.getByRole("status")).toContainText("Calculating");
  await page.keyboard.press("Control+1");
  await page.locator(".result-row").nth(1).click();
  await expect.poll(() => page.evaluate(() => (window as any).frontierProbe.aborted)).toBe(true);
  await page.locator(".result-row").nth(0).click();
  await page.keyboard.press("Control+2");
  await expect(section.getByRole("status")).toHaveText("");
  await expect(section.getByRole("button", { name: "Compute trade-offs", exact: true })).toBeEnabled();
});

async function combatStats(row: import("@playwright/test").Locator) {
  return row.getByRole("list", { name: "Combat stats" }).getByRole("listitem")
    .evaluateAll(items => items.map(item => item.getAttribute("aria-label")));
}
