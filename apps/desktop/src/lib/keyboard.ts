// Text entry keeps its own undo and typing; buttons, checkboxes and the page do not.
export function isTextEntry(target: EventTarget | null): boolean {
  return target instanceof HTMLElement && (target.isContentEditable
    || target.matches("textarea, select, input:not([type=checkbox]):not([type=radio]):not([type=button]):not([type=submit])"));
}

// The palette and shortcut list own the keyboard while they are open.
export function keyboardOwnedByOverlay(): boolean {
  return document.querySelector(".command-palette:popover-open, .shortcuts-dialog:popover-open") !== null;
}

// While the palette or shortcut list is open, the app behind it is hidden from screen readers.
// WebView2 kept exposing the page with aria-hidden on the React root, so it goes on the app's own
// outer element. One overlay can open as another closes, so the app returns only when no other
// overlay than `closing` is open; `closing` may still count as open while it closes.
export function hideAppBehindOverlay(hidden: boolean, closing?: Element) {
  const app = document.querySelector(".desktop-shell");
  if (hidden) {
    app?.setAttribute("aria-hidden", "true");
    return;
  }
  const others = [...document.querySelectorAll(".command-palette:popover-open, .shortcuts-dialog:popover-open")]
    .filter((overlay) => overlay !== closing);
  if (!others.length) app?.removeAttribute("aria-hidden");
}

const TABBABLE = "a[href], button:not([disabled]), input:not([disabled]):not([type=hidden]), select:not([disabled]), textarea:not([disabled]), [tabindex]";

// A modal overlay keeps Tab and Shift+Tab inside itself, wrapping at either end, so focus never
// reaches the page it covers. Returns whether it handled the key.
export function wrapTabFocus(event: { key: string; shiftKey: boolean; preventDefault: () => void }, container: HTMLElement): boolean {
  if (event.key !== "Tab") return false;
  const stops = [...container.querySelectorAll<HTMLElement>(TABBABLE)]
    .filter((element) => element.tabIndex >= 0 && element.checkVisibility());
  const active = document.activeElement;
  const first = stops[0];
  const last = stops.at(-1);
  if (!first || !last) {
    event.preventDefault();
    return true;
  }
  const outside = !(active instanceof HTMLElement) || !container.contains(active) || active === container;
  if (event.shiftKey ? outside || active === first : outside || active === last) {
    event.preventDefault();
    (event.shiftKey ? last : first).focus();
    return true;
  }
  return false;
}

// WebView2 keeps browser reload and print keys; in the app they would discard the unsaved session.
// The physical key code also catches non-Latin layouts, whose key value is the typed letter.
export function blockBrowserReload(event: Pick<KeyboardEvent, "key" | "code" | "ctrlKey" | "metaKey" | "preventDefault">) {
  const key = event.key.toLowerCase();
  const reloadOrPrint = key === "r" || key === "p" || event.code === "KeyR" || event.code === "KeyP";
  if (key === "f5" || ((event.ctrlKey || event.metaKey) && reloadOrPrint)) event.preventDefault();
}
