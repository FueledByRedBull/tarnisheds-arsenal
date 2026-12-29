import { ReactNode, useCallback, useEffect, useId, useRef } from "react";
import { wrapTabFocus } from "../../lib/keyboard";
import { flashChanged } from "../../lib/motion";

const GAP = 6;
const EDGE = 8;

// A native popover anchored under its trigger. The browser supplies light dismiss, Escape,
// top-layer rendering and focus return; this only places the panel and keeps it on screen.
// Closed panels stay mounted (display: none), so effects inside them keep running.
export function Popover({
  label,
  trigger,
  triggerLabel,
  triggerClassName,
  triggerTitle,
  triggerDescribedBy,
  disabled = false,
  panelClassName,
  changeKey,
  onOpenChange,
  children,
}: {
  label: string;
  trigger: ReactNode;
  triggerLabel?: string;
  triggerClassName?: string;
  triggerTitle?: string;
  /** Id of visible text that says why the trigger is unavailable (or what it does). */
  triggerDescribedBy?: string;
  disabled?: boolean;
  panelClassName?: string;
  /** The trigger flashes when this changes while its editor is closed (undo, palette, …). */
  changeKey?: string;
  onOpenChange?: (open: boolean) => void;
  children: ReactNode | ((close: () => void) => ReactNode);
}) {
  const id = useId();
  const button = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const onOpenChangeRef = useRef(onOpenChange);
  useEffect(() => {
    onOpenChangeRef.current = onOpenChange;
  }, [onOpenChange]);
  // Finds the panel by id, so passing close to children during render reads no ref.
  const close = useCallback(() => {
    const element = document.getElementById(id);
    if (element?.matches(":popover-open")) element.hidePopover();
  }, [id]);

  useEffect(() => {
    const element = panel.current;
    if (!element) return;
    let frame = 0;
    const anchorTopForPanel = (anchor: DOMRect) => anchor.bottom + GAP;
    const computeLeft = (anchor: DOMRect, panelWidth: number) => {
      const maxLeft = Math.max(EDGE, window.innerWidth - EDGE - panelWidth);
      let left = anchor.left;
      if (left + panelWidth > window.innerWidth - EDGE) {
        if (window.innerWidth >= 1200) {
          const rightAligned = anchor.right - panelWidth;
          left = rightAligned >= EDGE && rightAligned + panelWidth <= window.innerWidth - EDGE
            ? rightAligned
            : maxLeft;
        } else {
          left = maxLeft;
        }
      }
      return Math.min(Math.max(EDGE, left), maxLeft);
    };
    const setTransformOrigin = (anchor: DOMRect, panelLeft: number, panelWidth: number, flippedAbove: boolean) => {
      const minOriginX = Math.min(16, panelWidth / 2);
      const maxOriginX = Math.max(minOriginX, panelWidth - 16);
      const triggerCenterX = anchor.left + anchor.width / 2;
      const originX = Math.min(Math.max(triggerCenterX - panelLeft, minOriginX), maxOriginX);
      element.style.transformOrigin = `${originX}px ${flippedAbove ? "100%" : "0px"}`;
    };
    // Anchor before the panel paints, then keep it inside the window once its size is known.
    const anchorBelow = () => {
      const anchor = button.current?.getBoundingClientRect();
      if (!anchor) return null;
      const computed = getComputedStyle(element);
      const cssWidth = parseFloat(computed.width);
      const cssMaxWidth = parseFloat(computed.maxWidth);
      const cssMinWidth = parseFloat(computed.minWidth);
      const fallbackWidth = Number.isFinite(cssMinWidth) ? cssMinWidth : 240;
      const estimatedWidth = Number.isFinite(cssWidth)
        ? (Number.isFinite(cssMaxWidth) ? Math.min(cssWidth, cssMaxWidth) : cssWidth)
        : (Number.isFinite(cssMaxWidth) ? cssMaxWidth : fallbackWidth);
      const left = computeLeft(anchor, estimatedWidth);
      element.style.left = `${left}px`;
      element.style.top = `${anchorTopForPanel(anchor)}px`;
      setTransformOrigin(anchor, left, estimatedWidth, false);
      return anchor;
    };
    const place = () => {
      const anchor = anchorBelow();
      if (!anchor) return;
      // Layout size, not the painted box: the entrance scale would under-measure the panel.
      const width = element.offsetWidth;
      const height = element.offsetHeight;
      const left = computeLeft(anchor, width);
      element.style.left = `${left}px`;
      const belowTop = anchorTopForPanel(anchor);
      let top = belowTop;
      let flippedAbove = false;
      if (belowTop + height > window.innerHeight - EDGE) {
        if (anchor.top - GAP - height >= EDGE) {
          top = anchor.top - GAP - height;
          flippedAbove = true;
        } else {
          top = Math.max(EDGE, window.innerHeight - EDGE - height);
          flippedAbove = top + height <= anchor.top;
        }
      }
      element.style.top = `${top}px`;
      setTransformOrigin(anchor, left, width, flippedAbove);
    };
    const onBeforeToggle = (event: Event) => {
      if ((event as ToggleEvent).newState !== "open") {
        cancelAnimationFrame(frame);
        frame = 0;
        return;
      }
      onOpenChangeRef.current?.(true);
      anchorBelow();
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        frame = 0;
        if (element.matches(":popover-open")) place();
      });
    };
    const onToggle = (event: Event) => {
      if ((event as ToggleEvent).newState !== "open") {
        onOpenChangeRef.current?.(false);
        return;
      }
      place();
      if (!element.contains(document.activeElement)) element.focus({ preventScroll: true });
    };
    const onResize = () => {
      if (element.matches(":popover-open")) place();
    };
    element.addEventListener("beforetoggle", onBeforeToggle);
    element.addEventListener("toggle", onToggle);
    window.addEventListener("resize", onResize);
    return () => {
      cancelAnimationFrame(frame);
      element.removeEventListener("beforetoggle", onBeforeToggle);
      element.removeEventListener("toggle", onToggle);
      window.removeEventListener("resize", onResize);
    };
  }, []);

  useEffect(() => {
    if (disabled) close();
  }, [close, disabled]);

  const shownKey = useRef(changeKey);
  useEffect(() => {
    if (shownKey.current === changeKey) return;
    shownKey.current = changeKey;
    if (!panel.current?.matches(":popover-open")) flashChanged(button.current);
  }, [changeKey]);

  return (
    <>
      <button
        ref={button}
        type="button"
        className={triggerClassName}
        popoverTarget={id}
        aria-haspopup="dialog"
        aria-label={triggerLabel}
        title={triggerTitle}
        aria-describedby={triggerDescribedBy}
        disabled={disabled}
      >
        {trigger}
      </button>
      <div
        ref={panel}
        id={id}
        popover="auto"
        role="dialog"
        aria-label={label}
        tabIndex={-1}
        className={`popover-panel${panelClassName ? ` ${panelClassName}` : ""}`}
        // Tab cycles through the open editor; Escape or a click outside closes it.
        onKeyDown={(event) => wrapTabFocus(event, event.currentTarget)}
      >
        {typeof children === "function" ? children(close) : children}
      </div>
    </>
  );
}
