import { expect, test, type Page } from "@playwright/test";
import { chooseClass, openEditor, type EditorName } from "./editors";

async function ready(page: Page) {
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Search", exact: true })).toBeEnabled();
}

async function palette(page: Page, query: string) {
  await page.keyboard.press("Control+k");
  const dialog = page.getByRole("dialog", { name: "Edit anything", exact: true });
  await expect(dialog).toBeVisible();
  const input = dialog.getByRole("combobox", { name: "Command" });
  await expect(input).toBeFocused();
  await input.fill(query);
  return { dialog, input };
}

const state = (page: Page) => page.evaluate(async () => {
  const { useDesktopStore } = await import("/src/lib/state.ts");
  const { request, lockedStatMode, activeWorkspace } = useDesktopStore.getState();
  return { request, lockedStatMode, workspace: activeWorkspace };
});

test("strip tokens summarise the query and their editors apply edits in place", async ({ page }) => {
  await ready(page);
  const token = (name: string) => page.getByRole("button", { name: new RegExp(`^${name}: `) });
  await expect(token("Starting class")).toHaveAccessibleName("Starting class: Samurai");
  await expect(token("Objective")).toHaveAccessibleName("Objective: Max AR");
  await expect(token("Loadout")).toHaveAccessibleName("Loadout: Any weapon");
  await expect(token("Handedness")).toHaveAccessibleName("Handedness: One-handed");
  await expect(token("More options")).toHaveAccessibleName("More options: Base game, Top 25, No minimum or exact stats");
  await expect(token("More options")).toHaveText("More options");

  const classPanel = await openEditor(page, "Class");
  await classPanel.getByRole("combobox", { name: "Starting class" }).fill("Vagabond");
  await page.keyboard.press("Enter");
  await expect(token("Starting class")).toHaveAccessibleName("Starting class: Vagabond");
  await expect(page.getByRole("spinbutton", { name: "VIG", exact: true })).toHaveValue("15");
  await page.keyboard.press("Escape");
  await expect(classPanel).toBeHidden();
  await expect(token("Starting class")).toBeFocused();

  const objective = await openEditor(page, "Objective");
  await objective.getByRole("button", { name: "Max bleed buildup", exact: true }).click();
  await expect(objective).toBeHidden();
  await expect(token("Objective")).toHaveAccessibleName("Objective: Max bleed buildup");

  const loadout = await openEditor(page, "Loadout");
  await loadout.getByRole("combobox", { name: "Weapon", exact: true }).fill("Uchigatana");
  await page.keyboard.press("Enter");
  await expect(token("Loadout")).toHaveAccessibleName(/^Loadout: Uchigatana/);

  const results = await openEditor(page, "Results");
  await expect(loadout).toBeHidden();
  await results.getByRole("spinbutton", { name: "Top results" }).fill("10");
  await results.getByRole("spinbutton", { name: "Top results" }).press("Enter");
  await expect(token("More options")).toHaveAccessibleName(/^More options: Base game, Top 10,/);
  // Only settings that differ from the defaults are spelled out on the token.
  await expect(token("More options")).toHaveText("Top 10");

  // Handedness applies on pick and closes its editor.
  const handedness = await openEditor(page, "Handedness");
  await expect(handedness.getByRole("button", { name: "One-handed", exact: true })).toHaveAttribute("aria-pressed", "true");
  await handedness.getByRole("button", { name: "Two-handed", exact: true }).click();
  await expect(handedness).toBeHidden();
  await expect(token("Handedness")).toHaveAccessibleName("Handedness: Two-handed");
  expect((await state(page)).request).toMatchObject({ className: "Vagabond", objective: "max_ar_plus_bleed",
    weaponName: "Uchigatana", topK: 10, twoHanding: true });
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText(/\d+ ranked rows?/)).toBeVisible();
});

test("an editor reopened during its fade-out is shown and takes input", async ({ page }) => {
  await ready(page);
  const panel = page.getByRole("dialog", { name: "Starting class", exact: true });
  const input = panel.getByRole("combobox", { name: "Starting class" });
  await openEditor(page, "Class");
  // Reopen at points across the 120 ms fade, including just after its discrete end, where
  // Chromium once left a reshown popover unable to take focus.
  for (const delay of [0, 40, 110, 120, 130, 160]) {
    const closing = await page.evaluate(async (delay) => {
      const element = document.querySelector<HTMLElement>('.popover-panel[aria-label="Starting class"]')!;
      element.hidePopover();
      const pointerEvents = getComputedStyle(element).pointerEvents;
      await new Promise((resolve) => setTimeout(resolve, delay));
      element.showPopover();
      return pointerEvents;
    }, delay);
    expect(closing, `pointer input on a closing panel (${delay} ms)`).toBe("none");
    await expect(panel, `reopened after ${delay} ms`).toBeVisible();
    await input.click();
    await expect(input).toBeFocused();
  }
});

test("ribbon stats edit directly with the class base as the floor", async ({ page }) => {
  await ready(page);
  // The starting class sits in the ribbon beside the level and stats it sets.
  await expect(page.locator(".strip-ribbon").getByRole("button", { name: "Starting class: Samurai" })).toBeVisible();
  const str = page.getByRole("spinbutton", { name: "STR", exact: true });
  await str.fill("40");
  await str.press("Enter");
  await expect(str).toHaveValue("40");
  await expect(page.getByRole("spinbutton", { name: "Level", exact: true })).toHaveValue("37");
  await str.fill("3");
  await str.press("Enter");
  await expect(str).toHaveValue("12");
  await str.press("ArrowUp");
  await expect(str).toHaveValue("13");
});

test("Level is editable: new levels go to the lowest combat stats, and the class base is the floor", async ({ page }) => {
  await ready(page);
  const level = page.getByRole("spinbutton", { name: "Level", exact: true });
  const stat = (name: string) => page.getByRole("spinbutton", { name, exact: true });
  // Samurai starts at level 9 with FAI and ARC at 8, its lowest combat stats.
  await level.fill("14");
  await level.press("Enter");
  await expect(level).toHaveValue("14");
  await expect(stat("INT")).toHaveValue("10");
  await expect(stat("FAI")).toHaveValue("10");
  await expect(stat("ARC")).toHaveValue("10");
  await expect(stat("VIG")).toHaveValue("12");
  await expect(page.getByRole("button", { name: /^Undo / })).toBeEnabled();
  await level.fill("1");
  await level.press("Enter");
  await expect(level).toHaveValue("9");
  await expect(stat("FAI")).toHaveValue("8");
  await expect(stat("ARC")).toHaveValue("8");
});

test("Ctrl+K applies typed edits, actions and navigation", async ({ page }) => {
  await ready(page);
  let { dialog, input } = await palette(page, "str 40");
  await expect(dialog.getByRole("option").first()).toHaveText(/Set STR to 40/);
  await expect(dialog.getByRole("option").first()).toHaveAttribute("aria-selected", "true");
  await input.press("Enter");
  await expect(dialog).toBeHidden();
  await expect(page.getByRole("spinbutton", { name: "STR", exact: true })).toHaveValue("40");

  ({ dialog, input } = await palette(page, "lock dex 30"));
  await input.press("Enter");
  expect((await state(page))).toMatchObject({ lockedStatMode: true, request: { lockDex: 30 } });
  await expect(page.locator(".active-lock-warning")).toContainText("DEX 30");

  ({ dialog, input } = await palette(page, "clear locks"));
  await input.press("Enter");
  expect((await state(page))).toMatchObject({ lockedStatMode: false, request: { lockDex: null } });

  ({ dialog, input } = await palette(page, "uchi"));
  await expect(dialog.getByRole("option").first()).toHaveText(/Weapon: Uchigatana/);
  await input.press("Enter");
  await expect(page.getByRole("button", { name: /^Loadout: Uchigatana/ })).toBeVisible();

  ({ dialog, input } = await palette(page, "bleed"));
  await dialog.getByRole("option", { name: /Objective: Max bleed buildup/ }).click();
  await expect(dialog).toBeHidden();
  await expect(page.getByRole("button", { name: "Objective: Max bleed buildup" })).toBeVisible();

  ({ dialog, input } = await palette(page, "top 5"));
  await input.press("Enter");
  await expect(page.getByRole("button", { name: /^More options: .*Top 5,/ })).toBeVisible();

  ({ dialog, input } = await palette(page, "search"));
  await input.press("Enter");
  await expect(page.getByText(/\d+ ranked rows?/)).toBeVisible();

  ({ dialog, input } = await palette(page, "compare"));
  await expect(dialog.getByRole("option", { name: /Go to Compare/ })).toBeVisible();
  await input.press("ArrowDown");
  await input.press("ArrowUp");
  await input.press("Enter");
  expect((await state(page)).workspace).toBe("compare");
});

test("the palette explains empty results and closes without side effects", async ({ page }) => {
  await ready(page);
  const before = await state(page);
  const { dialog, input } = await palette(page, "zzzz qqqq");
  await expect(dialog.getByRole("option")).toHaveCount(0);
  await expect(dialog.getByRole("status")).toHaveText(/No command matches/);
  await input.press("Enter");
  await expect(dialog).toBeVisible();
  await input.press("Escape");
  await expect(dialog).toBeHidden();
  expect(await state(page)).toEqual(before);

  await page.getByRole("button", { name: "Edit anything", exact: true }).click();
  await expect(dialog).toBeVisible();
  // A dismissed query comes back selected, so typing replaces it.
  await expect(input).toHaveValue("zzzz qqqq");
  expect(await input.evaluate((node: HTMLInputElement) => node.selectionStart === 0 && node.selectionEnd === node.value.length)).toBe(true);
  await page.mouse.click(4, 4);
  await expect(dialog).toBeHidden();
  await page.keyboard.press("Control+k");
  await expect(dialog).toBeVisible();
  await page.keyboard.press("Control+k");
  await expect(dialog).toBeHidden();
});

for (const [width, height] of [[1200, 720], [1650, 950]]) {
  test(`every strip editor opens inside the window at ${width}x${height}`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    await ready(page);
    for (const editor of ["Class", "Objective", "Loadout", "Upgrades", "Handedness", "Limits"] satisfies EditorName[]) {
      const panel = await openEditor(page, editor);
      await expect.poll(() => panel.evaluate((node) => {
        const box = node.getBoundingClientRect();
        return box.width > 200 && box.left >= 0 && box.top >= 0 && box.right <= window.innerWidth && box.bottom <= window.innerHeight
          && node.scrollWidth <= node.clientWidth + 1;
      })).toBe(true);
      await page.keyboard.press("Escape");
      await expect(panel).toBeHidden();
    }
  });
}

test("Convergence offers its own classes and keeps Custom stats exact", async ({ page }) => {
  await ready(page);
  await page.getByRole("radiogroup", { name: "Game profile" }).getByRole("radio", { name: /Convergence/ }).click();
  await expect(page.getByRole("button", { name: "Starting class: Retainer" })).toBeVisible();
  await expect(page.getByRole("button", { name: /^Upgrades: / })).toHaveAccessibleName(/\+15/);
  await expect(page.getByRole("button", { name: /^More options: / })).not.toHaveAccessibleName(/No Scadutree/);
  {
    const { dialog, input } = await palette(page, "class samurai");
    await expect(dialog.getByRole("option", { name: /Samurai/ })).toHaveCount(0);
    await input.fill("blessing 5");
    await expect(dialog.getByRole("option", { name: /Scadutree Blessing 5/ })).toBeVisible();
    await page.keyboard.press("Escape");
  }

  // The exact-stat entry stays available and keeps its fixed-stat commands.
  await chooseClass(page, "Custom stats");
  await expect(page.getByRole("button", { name: "Starting class: Custom stats" })).toBeVisible();
  const { dialog, input } = await palette(page, "str 40");
  await expect(dialog.getByRole("option")).toHaveCount(1);
  await input.fill("class custom");
  await expect(dialog.getByRole("option", { name: /Custom stats/ })).toHaveCount(0);
});
