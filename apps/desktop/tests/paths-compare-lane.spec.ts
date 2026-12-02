import { expect, test } from "@playwright/test";
import { openSection } from "./editors";

test("Paths shows a loaded build's comparison target without Compare ever opening", async ({ page }) => {
  await page.goto("/");
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("4 ranked rows", { exact: true })).toBeVisible();
  const savedTarget = await page.evaluate(async () => {
    const { useDesktopStore } = await import("/src/lib/state.ts");
    const target = useDesktopStore.getState().rows[2];
    useDesktopStore.setState({ compareTarget: target });
    return { weaponName: target.weaponName, affinity: target.affinity };
  });
  await openSection(page, "Saved Builds");
  await page.getByRole("button", { name: "Save new", exact: true }).click();
  await page.reload();
  await page.getByText("Snapshot loaded", { exact: true }).waitFor();
  await openSection(page, "Saved Builds");
  await page.getByRole("button", { name: "Load", exact: true }).click();
  await page.getByRole("navigation").getByRole("button", { name: "Paths", exact: true }).click();
  await expect(page.locator(".path-lane").nth(1)).toContainText(`${savedTarget.weaponName} / ${savedTarget.affinity}`);
  await page.getByRole("button", { name: "Plan levels", exact: true }).click();
  await expect(page.locator(".path-lane").nth(1)).toContainText("steps, final");
  await expect(page.locator(".path-lane").nth(1)).toContainText(`${savedTarget.weaponName} / ${savedTarget.affinity}`);
  // The plan switches to the comparison's own lane.
  await page.getByRole("group", { name: "Plan for" }).getByRole("button", { name: "Compare", exact: true }).click();
  await expect(page.locator(".level-plan")).toHaveAttribute("data-lane", "compare");
  expect(await page.evaluate(async () => {
    const { useDesktopStore } = await import("/src/lib/state.ts");
    const compare = useDesktopStore.getState().paths.find((path) => path.title === "compare");
    return compare && { weaponName: compare.solved.weaponName, affinity: compare.solved.affinity };
  })).toEqual(savedTarget);
});

test("Paths compares with the #2 ranked build when nothing is pinned or chosen", async ({ page }) => {
  await page.goto("/");
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("4 ranked rows", { exact: true })).toBeVisible();
  const rival = await page.evaluate(async () => {
    const row = (await import("/src/lib/state.ts")).useDesktopStore.getState().rows[1];
    return `${row.weaponName} / ${row.affinity}`;
  });
  await page.getByRole("navigation").getByRole("button", { name: "Paths", exact: true }).click();
  const lanes = page.locator(".path-lane");
  await expect(lanes.nth(1)).toContainText(rival);
  await expect(lanes.nth(1)).toContainText("#2 in Rankings · Ready to plan");
  await page.getByRole("button", { name: "Plan levels", exact: true }).click();
  await expect(page.getByRole("list", { name: "Level-up steps", exact: true })).toBeVisible();
  await expect(page.getByRole("group", { name: "Plan for" })).toBeVisible();
  await expect(page.locator(".path-chart .path-series-group")).toHaveCount(2);
});

test("Paths keeps a missing comparison to one quiet line that says where to choose one", async ({ page }) => {
  await page.goto("/");
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("4 ranked rows", { exact: true })).toBeVisible();
  // Only the selected build is ranked, so there is no rival to fall back to.
  await page.evaluate(async () => {
    const { useDesktopStore } = await import("/src/lib/state.ts");
    const [first] = useDesktopStore.getState().rows;
    useDesktopStore.setState({ rows: [first], selected: first });
  });
  await page.getByRole("navigation").getByRole("button", { name: "Paths", exact: true }).click();
  const lanes = page.locator(".path-lane");
  await expect(lanes.nth(1)).toContainText("No other build to compare. Choose one in Compare.");
  const [selected, compare] = await Promise.all([lanes.nth(0).boundingBox(), lanes.nth(1).boundingBox()]);
  expect(compare!.height).toBeLessThanOrEqual(selected!.height + 1);
  await page.getByRole("button", { name: "Plan levels", exact: true }).click();
  await expect(page.getByRole("list", { name: "Level-up steps", exact: true })).toBeVisible();
  await expect(page.getByRole("group", { name: "Plan for" })).toHaveCount(0);
  await expect(page.locator(".path-chart .path-series-group")).toHaveCount(1);
});
