import { expect, test, type Page } from "@playwright/test";
import { closeEditors, openEditor } from "./editors";

async function search(page: Page) {
  await page.goto("/");
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("4 ranked rows")).toBeVisible();
}

const activeIn = (page: Page, selector: string) =>
  page.evaluate((selector) => Boolean(document.activeElement?.closest(selector)), selector);

test("the command palette keeps Tab inside and hides the app from assistive tech", async ({ page }) => {
  await page.goto("/");
  const app = page.locator(".desktop-shell");
  await page.getByRole("button", { name: "Edit anything", exact: true }).click();
  const field = page.getByRole("combobox", { name: "Command", exact: true });
  await expect(field).toBeFocused();
  await expect(app).toHaveAttribute("aria-hidden", "true");
  for (const key of ["Tab", "Tab", "Shift+Tab", "Shift+Tab"]) {
    await page.keyboard.press(key);
    await expect(field).toBeFocused();
  }
  await page.keyboard.press("Escape");
  await expect(page.locator(".command-palette")).toBeHidden();
  await expect(app).not.toHaveAttribute("aria-hidden");
  await expect(page.getByRole("button", { name: "Edit anything", exact: true })).toBeFocused();
});

test("the shortcut list fits a short window and scrolls inside its frame", async ({ page }) => {
  for (const size of [{ width: 1200, height: 720 }, { width: 1200, height: 480 }]) {
    await page.setViewportSize(size);
    await page.goto("/");
    await page.locator("body").press("?");
    const dialog = page.getByRole("dialog", { name: "Keyboard shortcuts", exact: true });
    await expect(dialog).toBeVisible();
    const box = (await dialog.boundingBox())!;
    expect(box.y).toBeGreaterThanOrEqual(16);
    expect(box.y + box.height).toBeLessThanOrEqual(size.height - 16);
    const list = dialog.getByRole("region", { name: "Shortcut list", exact: true });
    // Every shortcut stays reachable: the list scrolls when the window is too short for it.
    const scroll = await list.evaluate((node) => ({ overflow: node.scrollHeight - node.clientHeight, style: getComputedStyle(node).overflowY }));
    expect(scroll.style).toBe("auto");
    if (size.height === 480) expect(scroll.overflow).toBeGreaterThan(0);
    // Tab cycles between the close button and the scrollable list, never the page behind.
    const close = dialog.getByRole("button", { name: "Close keyboard shortcuts", exact: true });
    await expect(close).toBeFocused();
    await page.keyboard.press("Tab");
    await expect(list).toBeFocused();
    await page.keyboard.press("Tab");
    await expect(close).toBeFocused();
    await page.keyboard.press("Shift+Tab");
    await expect(list).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(dialog).toBeHidden();
  }
});

test("Tab wraps inside an open query editor", async ({ page }) => {
  await page.goto("/");
  const panel = await openEditor(page, "Handedness");
  await panel.getByRole("button", { name: "Two-handed", exact: true }).focus();
  for (let press = 0; press < 6; press += 1) {
    await page.keyboard.press(press % 2 ? "Shift+Tab" : "Tab");
    expect(await activeIn(page, ".popover-panel:popover-open")).toBe(true);
  }
  await closeEditors(page);
});

test("export choices sit in a grid of whole, separate buttons", async ({ page }) => {
  for (const size of [{ width: 1200, height: 720 }, { width: 1440, height: 900 }]) {
    await page.setViewportSize(size);
    await search(page);
    await page.getByRole("button", { name: "Export CSV", exact: true }).click();
    const choices = page.getByRole("group", { name: "Rows to export" }).getByRole("button");
    await expect(choices.first()).toBeVisible();
    const boxes = await choices.evaluateAll((buttons) => buttons.map((button) => {
      const rect = button.getBoundingClientRect();
      return { left: rect.left, top: rect.top, right: rect.right, bottom: rect.bottom, clipped: button.scrollWidth > button.clientWidth };
    }));
    expect(boxes.length).toBeGreaterThan(1);
    for (const [index, box] of boxes.entries()) {
      expect(box.clipped).toBe(false);
      expect(box.bottom - box.top).toBeGreaterThanOrEqual(32);
      expect(box.right).toBeLessThanOrEqual(size.width);
      for (const other of boxes.slice(index + 1)) {
        const overlap = box.left < other.right && other.left < box.right && box.top < other.bottom && other.top < box.bottom;
        expect(overlap).toBe(false);
      }
    }
    // Two columns: the first two choices share a row.
    expect(Math.abs(boxes[0].top - boxes[1].top)).toBeLessThan(1);
    await page.keyboard.press("Escape");
  }
});

test("an empty result caused by weapon filters offers to reset them", async ({ page }) => {
  await page.goto("/");
  await page.evaluate(async () => {
    const { useDesktopStore } = await import("/src/lib/state.ts");
    // Only somber weapons, and only the Uchigatana: the preview data has no such loadout.
    useDesktopStore.getState().patchRequest({ weaponName: "Uchigatana", affinity: null, somberFilter: "somber_only" });
  });
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("No legal setup fits this query", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Reset weapon filters and search", exact: true }).click();
  await expect(page.getByText("4 ranked rows")).toBeVisible();
  const request = await page.evaluate(async () => (await import("/src/lib/state.ts")).useDesktopStore.getState().request);
  expect(request).toMatchObject({ weaponName: null, affinity: null, somberFilter: "all" });
});

async function stubAffinityWatch(page: Page) {
  await page.evaluate(async () => {
    const { api } = await import("/src/lib/api.ts");
    api.startAffinityWatch = async () => ({ jobId: "browser-ux-affinity" });
    api.affinityWatchStatus = async (jobId) => ({
      progress: null,
      finished: {
        jobId,
        cancelled: false,
        error: null,
        payload: {
          lines: [
            { affinity: "Blood", points: [{ level: 10, metric: 600 }, { level: 11, metric: 610 }, { level: 12, metric: 615 }], startMetric: 600, endMetric: 615, finalBuild: null },
            { affinity: "Keen", points: [{ level: 10, metric: 590 }, { level: 11, metric: 612 }, { level: 12, metric: 640 }], startMetric: 590, endMetric: 640, finalBuild: null },
          ],
          breakpoints: [{ level: 11, outgoingAffinity: "Blood", incomingAffinity: "Keen", outgoingMetric: 722, incomingMetric: 612, lead: -110, leadPercent: -15.2, quality: "clear" }],
        },
      },
    });
  });
}

test("Affinity Watch inspects a level by slider with a per-affinity readout and signed leads", async ({ page }) => {
  await search(page);
  await stubAffinityWatch(page);
  await page.getByRole("navigation").getByRole("button", { name: "Affinity Watch", exact: true }).click();
  await page.getByRole("button", { name: "Watch affinities", exact: true }).click();
  await expect(page.locator(".analysis-progress:visible")).toHaveAttribute("data-analysis-status", "completed");
  const slider = page.getByRole("slider", { name: "Inspect affinity level", exact: true });
  const summary = page.locator(".affinity-point-summary");
  await expect(summary).toContainText("Level 10");
  await expect(summary).toContainText("Blood 600 AR");
  await slider.focus();
  await page.keyboard.press("End");
  await expect(summary).toContainText("Level 12");
  await expect(summary).toContainText("Keen 640 AR");
  await expect(summary.locator("span", { hasText: "Keen" })).toContainText("Best at this level");
  await expect(slider).toHaveAttribute("aria-valuetext", "Level 12; Blood 615 AR; Keen 640 AR");
  const cursorX = () => page.locator(".affinity-cursor").getAttribute("x1");
  expect(await cursorX()).toBe("988");
  await page.keyboard.press("ArrowLeft");
  expect(await cursorX()).toBe("500");
  // A negative lead carries one true minus sign, never "+-".
  const breakpoints = page.getByRole("table", { name: "Affinity watch breakpoints" });
  await expect(breakpoints).toContainText("−110 AR");
  await expect(breakpoints).not.toContainText("+-");
});

test("a weapon with one fixed affinity explains why there is nothing to watch", async ({ page }) => {
  await search(page);
  await page.locator(".result-row", { hasText: "Ancient Meteoric Ore Greatsword" }).click();
  await page.getByRole("navigation").getByRole("button", { name: "Affinity Watch", exact: true }).click();
  const note = page.getByRole("note");
  await expect(note).toContainText("Ancient Meteoric Ore Greatsword keeps its Unique affinity");
  const watch = page.getByRole("button", { name: "Watch affinities", exact: true });
  await expect(watch).toBeDisabled();
  await expect(watch).toHaveAccessibleDescription(/cannot take another affinity/);
  await expect(page.locator(".affinity-chart")).toHaveCount(0);
});

test("trade-offs are replaced by a sentence when bleed cannot grow with Arcane", async ({ page }) => {
  await search(page);
  // The Keen Uchigatana's mock row has no Arcane scaling.
  await page.evaluate(async () => {
    const { useDesktopStore } = await import("/src/lib/state.ts");
    const state = useDesktopStore.getState();
    const keen = state.rows.find((row) => row.affinity === "Keen")!;
    const rows = state.rows.map((row) => row === keen ? { ...row, bleedBuildup: 40, effectiveScaling: { ...row.effectiveScaling!, arc: 0 } } : row);
    state.setRows(rows, 100);
    state.selectRow(rows.find((row) => row.affinity === "Keen")!);
  });
  await expect(page.getByRole("button", { name: "Explore AR and bleed trade-offs", exact: true })).toHaveCount(0);
  await page.getByRole("navigation").getByRole("button", { name: "Compare", exact: true }).click();
  await expect(page.getByText(/^Uchigatana \(Keen\) has no Arcane scaling/)).toBeVisible();
  await expect(page.getByRole("heading", { name: "AR and bleed trade-offs" })).toHaveCount(0);
});
