import { expect, test, type Page } from "@playwright/test";
import { openEditor, openSection } from "./editors";

async function search(page: Page, rows: number) {
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText(`${rows} ranked ${rows === 1 ? "row" : "rows"}`, { exact: true })).toBeVisible();
}

test("Build requirements set a minimum bleed, AR and stance, say why AR is off, and undo as one step each", async ({ page }) => {
  await page.goto("/");
  const token = page.getByRole("button", { name: /^Build requirements: / });
  await expect(token).toHaveAccessibleName("Build requirements: No requirements");
  const panel = await openEditor(page, "Build requirements");
  // Minimum AR needs Max AR; the default objective is Max AR, so it is open.
  const minAr = panel.getByRole("spinbutton", { name: "Minimum AR", exact: true });
  await expect(minAr).toBeEnabled();
  // Every field fits inside the editor.
  const overflow = await panel.evaluate((node) => {
    const right = node.getBoundingClientRect().right;
    return [...node.querySelectorAll("input, select, button")].filter((field) => field.getBoundingClientRect().right > right).length;
  });
  expect(overflow).toBe(0);

  const minBleed = panel.getByRole("spinbutton", { name: "Minimum bleed buildup", exact: true });
  await minBleed.fill("60");
  await minBleed.press("Enter");
  await expect(token).toHaveAccessibleName("Build requirements: Bleed ≥ 60");
  await page.keyboard.press("Escape");
  await search(page, 2);
  await expect(page.locator(".result-row")).toContainText(["Blood", "Occult"]);

  // A stance minimum for the chosen move drops weapons that list no stance for it.
  await openEditor(page, "Build requirements");
  await panel.getByRole("combobox", { name: "Stance move", exact: true }).selectOption({ label: "2H jumping light" });
  const minStance = panel.getByRole("spinbutton", { name: "Minimum stance", exact: true });
  await minStance.fill("12");
  await minStance.press("Enter");
  await expect(token).toHaveAccessibleName("Build requirements: Bleed ≥ 60, 2H jumping light stance ≥ 12");

  // Under another objective, Minimum AR is off and says why.
  await page.evaluate(async () => (await import("/src/lib/state.ts")).useDesktopStore.getState().patchRequest({ objective: "max_ar_plus_bleed" }));
  await expect(minAr).toBeDisabled();
  await expect(panel).toContainText("Available with Max AR, where AR is the ranking score.");

  await panel.getByRole("button", { name: "Clear all requirements", exact: true }).click();
  await expect(token).toHaveAccessibleName("Build requirements: No requirements");
  await page.keyboard.press("Escape");
  await page.keyboard.press("Control+z");
  await expect(token).toHaveAccessibleName("Build requirements: Bleed ≥ 60, 2H jumping light stance ≥ 12");
});

test("Max bleed buildup is named plainly, and Max AR with minimum bleed opens the bleed minimum", async ({ page }) => {
  await page.goto("/");
  const objective = await openEditor(page, "Objective");
  await expect(objective.getByRole("button", { name: "Max bleed buildup", exact: true })).toBeVisible();
  await expect(objective).toContainText("Most bleed buildup; AR breaks ties");
  await objective.getByRole("button", { name: "Max bleed buildup", exact: true }).click();
  await openEditor(page, "Objective");
  await objective.getByRole("button", { name: "Max AR with minimum bleed", exact: true }).click();
  await expect(page.getByRole("button", { name: /^Objective: Max AR$/ })).toBeVisible();
  const requirements = page.getByRole("dialog", { name: "Build requirements", exact: true });
  await expect(requirements).toBeVisible();
  await expect(requirements.getByRole("spinbutton", { name: "Minimum bleed buildup", exact: true })).toBeFocused();
});

test("Rankings shows a sortable stance column for a chosen move, and Build detail lists it", async ({ page }) => {
  await page.goto("/");
  await search(page, 4);
  // #2 hits harder, and a build saved before stance existed lists none.
  await page.evaluate(async () => {
    const { useDesktopStore } = await import("/src/lib/state.ts");
    const [first, second, third, fourth] = useDesktopStore.getState().rows;
    const harder = { ...second.stance!, twoHanded: { ...second.stance!.twoHanded, chargedHeavy: 30 } };
    useDesktopStore.getState().setRows([first, { ...second, stance: harder }, third, { ...fourth, stance: undefined }], 4);
  });
  const picker = page.getByRole("combobox", { name: "Stance column" });
  await expect(picker).toHaveValue("");
  await expect(page.getByRole("columnheader", { name: /^Stance/ })).toHaveCount(0);
  await picker.selectOption({ label: "2H charged heavy" });
  const header = page.getByRole("columnheader", { name: /^Stance/ });
  await expect(header.getByRole("button")).toHaveAccessibleName("Stance 2H charged heavy");
  const cells = page.locator(".result-row .stance-cell");
  await expect(cells).toHaveText(["24", "30", "24", "–None listed"]);
  const visibleOrder = () => page.locator(".result-row").evaluateAll((rows) =>
    [...rows].sort((a, b) => Number(getComputedStyle(a).order) - Number(getComputedStyle(b).order))
      .map((row) => row.querySelector(".rank-cell")?.textContent?.trim()));
  await header.getByRole("button").click();
  await expect(header).toHaveAttribute("aria-sort", "descending");
  await expect.poll(visibleOrder).toEqual(["2", "1", "3", "4"]);
  await header.getByRole("button").click();
  await expect(header).toHaveAttribute("aria-sort", "ascending");
  // Ties keep rank order, and the weapon without a value stays last in either direction.
  await expect.poll(visibleOrder).toEqual(["1", "3", "2", "4"]);

  await page.locator(".result-row").first().click();
  await expect(page.locator(".inspector .stance-detail")).toContainText("Stance damage · 2H charged heavy");
  await expect(page.locator(".inspector .stance-detail")).toContainText("24");
  await picker.selectOption({ label: "1H light" });
  await expect(page.locator(".inspector .stance-detail")).toContainText("Stance damage · 1H light");
  await expect(page.locator(".inspector .stance-detail")).toContainText("7");
  await picker.selectOption({ label: "Hidden" });
  await expect(page.getByRole("columnheader", { name: /^Stance/ })).toHaveCount(0);
  await expect(page.locator(".result-row .stance-cell")).toHaveCount(0);
});

test("Lock stats pins only the stats, and Clear exact stats beside them undoes it", async ({ page }) => {
  await page.goto("/");
  await search(page, 4);
  await page.locator(".result-row").first().getByRole("button", { name: /^Lock stats to / }).click();
  const ribbon = page.locator(".active-lock-warning");
  await expect(ribbon).toContainText("Exact stats: STR 13 / DEX 22 / INT 9 / FAI 8 / ARC 60");
  await expect(page.getByRole("button", { name: /^Loadout: Any weapon/ })).toBeVisible();
  await expect(page.getByRole("button", { name: /^Upgrades: Up to \+25 \/ \+10/ })).toBeVisible();
  const notice = page.locator(".notice-strip", { hasText: "Exact stats set to Uchigatana's" });
  await expect(notice).toContainText("Use Clear exact stats beside the stats to search freely again.");
  // Respec points count the exact stats as spent.
  await expect(page.locator(".strip-ribbon")).toContainText(/Respec points\s*0/);
  // The notice can be dismissed on its own.
  await notice.getByRole("button", { name: "Dismiss notice" }).click();
  await expect(notice).toHaveCount(0);
  await expect(ribbon).toBeVisible();
  await ribbon.getByRole("button", { name: "Clear exact stats", exact: true }).click();
  await expect(ribbon).toHaveCount(0);
});

test("Lock entered stats pins the entered STR to ARC, and Use exact stats needs a lock", async ({ page }) => {
  await page.goto("/");
  const limits = await openEditor(page, "Limits");
  const useExact = limits.getByRole("checkbox", { name: "Use exact stats" });
  await expect(useExact).toBeDisabled();
  await limits.getByRole("button", { name: "Lock entered stats", exact: true }).click();
  await expect(useExact).toBeEnabled();
  await expect(useExact).toBeChecked();
  await expect(page.locator(".active-lock-warning")).toContainText("Exact stats: STR 12 / DEX 15 / INT 9 / FAI 8 / ARC 8");
});

test("a loaded build's notice clears once a search runs", async ({ page }) => {
  await page.goto("/");
  await search(page, 4);
  await page.locator(".result-row").first().click();
  await openSection(page, "Saved Builds");
  await page.getByRole("button", { name: "Save new", exact: true }).click();
  // New saves are named as the game names the weapon.
  await expect(page.locator(".inspector")).toContainText("Blood Uchigatana +25");
  await page.getByRole("button", { name: "Load", exact: true }).click();
  const loaded = page.locator(".notice-strip", { hasText: /Loaded Blood Uchigatana \+25/ });
  await expect(loaded).toBeVisible();
  await search(page, 4);
  await expect(loaded).toHaveCount(0);
});

test("Paths says the plan starts from the build's stats, a respec from the entered ones", async ({ page }) => {
  await page.goto("/");
  await search(page, 4);
  await page.getByRole("navigation").getByRole("button", { name: "Paths", exact: true }).click();
  await page.getByRole("button", { name: "Plan levels", exact: true }).click();
  await expect(page.locator(".plan-summary")).toContainText(
    "Starts from this build's stats (a respec from your entered stats: STR 12 → 13, DEX 15 → 22, ARC 8 → 60)");
});

test("Results explains what Auto grouping does", async ({ page }) => {
  await page.goto("/");
  const results = await openEditor(page, "Results");
  await expect(results.getByRole("group", { name: /grouping/i })).toHaveAccessibleDescription(/Auto keeps one row per weapon/);
});
