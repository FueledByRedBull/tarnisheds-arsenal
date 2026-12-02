import type { Locator, Page } from "@playwright/test";

export type EditorName =
  | "Class" | "Objective" | "Loadout" | "Upgrades" | "Handedness" | "Build requirements" | "Scaling" | "Results" | "Limits"
  | "Comparison filters";

// Scaling, Results and Limits are sections of the strip's one "More options" editor.
const OPTION_SECTIONS: readonly EditorName[] = ["Scaling", "Results", "Limits"];

// Query-strip and Compare editors are native popovers: their controls exist but are hidden
// until the token is opened, exactly as a player has to open them.
export async function openEditor(page: Page, editor: EditorName): Promise<Locator> {
  const name = OPTION_SECTIONS.includes(editor) ? "More options" : editor === "Class" ? "Starting class" : editor;
  const panel = page.getByRole("dialog", { name, exact: true });
  // A closing editor stays visible while it fades out, so ask whether it is open.
  const open = await page.evaluate((name) => [...document.querySelectorAll(".popover-panel:popover-open")]
    .some((node) => node.getAttribute("aria-label") === name), name);
  if (!open) {
    // An open editor can cover a token that wrapped onto the next line, as it would for a player.
    await closeEditors(page);
    await page.getByRole("button", { name: new RegExp(`^${name}: `) }).click();
    await panel.waitFor();
  }
  // A weapon type or affinity picker replaces the editor's fields; Back returns to them.
  const back = panel.locator(".picker-view").getByRole("button", { name: "Back", exact: true });
  if (await back.isVisible()) await back.click();
  return panel;
}

const CONTROL_EDITORS: Record<string, EditorName> = {
  "Starting class": "Class",
  Weapon: "Loadout",
  "Weapon type": "Loadout",
  Affinity: "Loadout",
  "Ash of War": "Loadout",
  "Ash of War (fixed)": "Loadout",
};

/** Choose a starting class through the Starting class editor. */
export async function chooseClass(page: Page, className: string): Promise<void> {
  const panel = await openEditor(page, "Class");
  await panel.getByRole("combobox", { name: "Starting class" }).fill(className);
  await page.keyboard.press("Enter");
  await closeEditors(page);
}

// Opens the editor that owns a labelled control; controls outside any editor are left alone.
export async function openEditorFor(page: Page, control: string): Promise<void> {
  const editor = control.startsWith("Compare ") ? "Comparison filters" : CONTROL_EDITORS[control];
  if (editor) await openEditor(page, editor);
}

/** Choose one- or two-handed through the Handedness editor, as a player does. */
export async function setTwoHanding(page: Page, twoHanding: boolean): Promise<void> {
  const panel = await openEditor(page, "Handedness");
  await panel.getByRole("button", { name: twoHanding ? "Two-handed" : "One-handed", exact: true }).click();
  await closeEditors(page);
}

/** The Handedness token, whose name says which is set: "Handedness: Two-handed". */
export function handednessToken(page: Page): Locator {
  return page.getByRole("button", { name: /^Handedness: / });
}

/**
 * Press a row's Include or Exclude in a weapon type or affinity picker (pressing the active
 * one again clears it), opening its editor and the picker view first when needed.
 */
export async function pickFilter(page: Page, label: string, option: string, choice: "Include" | "Exclude" = "Include"): Promise<void> {
  await openEditorFor(page, label);
  const picker = page.getByRole("group", { name: label, exact: true });
  if (!await picker.isVisible()) await filterTrigger(page, label).click();
  await picker.getByRole("button", { name: `${choice} ${option}`, exact: true }).click();
}

/** A weapon type or affinity field's trigger, whose name is its label and then its selection. */
export function filterTrigger(page: Page, label: string): Locator {
  return page.locator(".multi-select-trigger").and(page.getByRole("button", { name: new RegExp(`^${label}\\b`) }));
}

/** Leave an open picker for its editor, as Back does. */
export async function leavePicker(page: Page, label: string): Promise<void> {
  const picker = page.getByRole("group", { name: label, exact: true });
  await picker.getByRole("button", { name: "Back", exact: true }).click();
}

export async function closeEditors(page: Page): Promise<void> {
  await page.evaluate(() => {
    for (const panel of document.querySelectorAll<HTMLElement>(".popover-panel:popover-open")) panel.hidePopover();
  });
}

export type FoldedSection = "Saved Builds" | "Build details" | "Upgrade matrix" | "Report a problem" | "More details";

// Saved Builds, Build Detail's reference details, Compare's build cards and upgrade matrix,
// and the problem report are folded until opened, so a test opens them as a player would.
// Opening an already open section is a no-op.
export async function openSection(page: Page, section: FoldedSection): Promise<void> {
  const summary = page.locator("summary").filter({ hasText: section }).first();
  if (!await summary.evaluate((node) => (node.parentElement as HTMLDetailsElement).open)) await summary.click();
}

// Compare with its build cards and upgrade matrix unfolded, for tests that read them.
export async function openCompare(page: Page): Promise<void> {
  await page.getByRole("navigation").getByRole("button", { name: "Compare", exact: true }).click();
  await openSection(page, "Build details");
  await openSection(page, "Upgrade matrix");
}

// Absence checks wait for the app to settle instead of a fixed sleep: the store must go two
// animation frames without a change, so promise- and frame-driven late work has run.
export async function settled(page: Page): Promise<void> {
  await page.evaluate(async () => {
    const { useDesktopStore } = await import("/src/lib/state.ts");
    let changed = true;
    const stop = useDesktopStore.subscribe(() => { changed = true; });
    const frame = () => new Promise((resolve) => requestAnimationFrame(resolve));
    while (changed) {
      changed = false;
      await frame();
      await frame();
    }
    stop();
  });
}
