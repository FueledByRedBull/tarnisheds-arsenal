// Motion that explains state: values that changed elsewhere flash, active pills glide on a
// damped spring, and a ranking re-forges in place. Everything runs on the Web Animations API and
// animates only transform, opacity, filter or colour, so it never blocks input or adds layout work.

export const EASE_OUT = "cubic-bezier(0.23, 1, 0.32, 1)";
export const EASE_IN_OUT = "cubic-bezier(0.77, 0, 0.175, 1)";
export const EASE_DRAWER = "cubic-bezier(0.32, 0.72, 0, 1)";
export const SPRING_PILL = "linear(0, 0.008, 0.031 2.2%, 0.123 4.8%, 0.391 10.6%, 0.659 16.5%, 0.858 22.8%, 0.975 29.4%, 1.031 36.6%, 1.042 43.2%, 1.028 52.8%, 1.008 66%, 0.999 80%, 1)";
export const SPRING_CRISP = "linear(0, 0.011, 0.044 2.4%, 0.168 5.2%, 0.486 11.4%, 0.761 17.8%, 0.928 24.8%, 0.995 32.8%, 1.011 41.2%, 1.006 54%, 1.001 72%, 1)";

export const reducedMotion = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches;

// Apple WWDC 2018 fluid gesture helpers: soft resistance past a boundary and momentum projection.
export function rubberband(overshoot: number, dimension: number, constant = 0.55): number {
  if (dimension <= 0) return 0;
  return (overshoot * dimension * constant) / (dimension + constant * Math.abs(overshoot));
}

export function projectMomentum(velocityPxPerSec: number, decelerationRate = 0.995): number {
  return ((velocityPxPerSec / 1000) * decelerationRate) / (1 - decelerationRate);
}

// Moves a single shared glass pill to the active control using transform-only spring physics.
// Reading the live rect before cancelling lets mid-flight retargets continue seamlessly.
export function glidePill(
  container: HTMLElement,
  pill: HTMLElement,
  activeSelector: string,
  state: { placed: boolean },
  animateMove: boolean,
): void {
  const active = container.querySelector<HTMLElement>(activeSelector);
  if (!active) {
    pill.style.opacity = "0";
    return;
  }
  pill.style.opacity = "1";
  const from = pill.getBoundingClientRect();
  const cRect = container.getBoundingClientRect();
  const fromLeft = from.left - cRect.left - container.clientLeft;
  pill.getAnimations().forEach((animation) => animation.cancel());
  pill.style.transformOrigin = "left center";
  pill.style.width = `${active.offsetWidth}px`;
  pill.style.transform = `translate3d(${active.offsetLeft}px, 0, 0)`;
  const moved = Math.abs(fromLeft - active.offsetLeft) > 0.5 || Math.abs(from.width - active.offsetWidth) > 0.5;
  if (animateMove && state.placed && moved && from.width > 0 && active.offsetWidth > 0 && !reducedMotion()) {
    pill.animate(
      [
        { transform: `translate3d(${fromLeft}px, 0, 0) scaleX(${from.width / active.offsetWidth}) scaleY(1)` },
        {
          transform: `translate3d(${(fromLeft + active.offsetLeft) / 2}px, 0, 0) scaleX(${Math.max(1, (from.width + active.offsetWidth) / (2 * active.offsetWidth))}) scaleY(0.92)`,
          offset: 0.32,
        },
        { transform: `translate3d(${active.offsetLeft}px, 0, 0) scaleX(1) scaleY(1)` },
      ],
      { duration: 340, easing: SPRING_PILL },
    );
  }
  state.placed = true;
}

// A subtle warm glass wash on a control whose value changed from somewhere else (the palette,
// undo, a class change). Background colour only, so it stays under reduced motion without a halo.
export function flashChanged(element: Element | null): void {
  element?.animate(
    [
      { backgroundColor: "color-mix(in srgb, var(--accent) 24%, transparent)" },
      { backgroundColor: "transparent" },
    ],
    { duration: 560, easing: EASE_OUT },
  );
}

const GLASS_SHEEN_SELECTOR =
  ".strip-token, .search-button, .empty-run-search, .empty-hero-card, .metric-tile--primary, .selected-build, .workspace-tabs button, .profile-switch button, .affinity-legend-toggle";

// Tracks the hovered glass control's pointer X as a local --sheen-pos percentage so specular
// highlights glide across the surface without mutating parent containers or triggering layout.
export function bindGlassSheen(root: HTMLElement | null): () => void {
  if (
    !root
    || typeof window === "undefined"
    || !window.matchMedia("(hover: hover) and (pointer: fine)").matches
    || reducedMotion()
  ) {
    return () => {};
  }

  let active: HTMLElement | null = null;
  let pendingTarget: Element | null = null;
  let pendingX = 0;
  let raf = 0;

  const clearSheen = (element: HTMLElement | null) => {
    if (!element) return;
    element.removeAttribute("data-sheen");
    element.style.removeProperty("--sheen-pos");
  };

  const apply = () => {
    raf = 0;
    const matched = pendingTarget?.closest<HTMLElement>(GLASS_SHEEN_SELECTOR) ?? null;
    const next = matched && root.contains(matched) ? matched : null;
    if (active && active !== next) clearSheen(active);
    if (next) {
      const rect = next.getBoundingClientRect();
      if (rect.width > 0) {
        const pct = Math.max(0, Math.min(100, ((pendingX - rect.left) / rect.width) * 100));
        next.style.setProperty("--sheen-pos", `${pct.toFixed(2)}%`);
        next.setAttribute("data-sheen", "1");
      } else {
        clearSheen(next);
      }
    }
    active = next;
  };

  const onPointerMove = (event: PointerEvent) => {
    pendingTarget = event.target instanceof Element ? event.target : null;
    pendingX = event.clientX;
    if (!raf) raf = requestAnimationFrame(apply);
  };

  const onPointerLeave = () => {
    if (raf) {
      cancelAnimationFrame(raf);
      raf = 0;
    }
    clearSheen(active);
    active = null;
    pendingTarget = null;
  };

  root.addEventListener("pointermove", onPointerMove, { passive: true });
  root.addEventListener("pointerleave", onPointerLeave, { passive: true });
  return () => {
    root.removeEventListener("pointermove", onPointerMove);
    root.removeEventListener("pointerleave", onPointerLeave);
    if (raf) cancelAnimationFrame(raf);
    clearSheen(active);
    active = null;
    pendingTarget = null;
  };
}

// Re-forges a ranking as one layer: the rows group fades after a sort and subtly lifts with fresh
// results, then visible rows cascade and movement markers spring in strictly before the 340ms
// progress-strip exit completes.
export function settleRanking(container: HTMLElement, freshResults: boolean, board: HTMLElement | null): void {
  const still = reducedMotion();
  if (still && !freshResults) return;
  container.animate(
    still ? [{ opacity: 0.55 }, { opacity: 1 }]
      : freshResults ? [{ opacity: 0.7 }, { opacity: 1 }]
      : [{ opacity: 0.45 }, { opacity: 1 }],
    { duration: still ? 150 : freshResults ? 200 : 180, easing: still ? "linear" : freshResults ? SPRING_CRISP : EASE_OUT },
  );
  if (still || !freshResults) return;
  // Which rows are in the board's view is asked of an IntersectionObserver, which reports from
  // the frame's own layout. Reading row rectangles here, even in the next frame, forced a layout
  // of every new row inside a script task. Rows may be shifted by a sort; the observer reports
  // where they are drawn.
  requestAnimationFrame(() => {
    const rows = [...container.querySelectorAll<HTMLElement>(".result-row")];
    if (!rows.length) return;
    const observer = new IntersectionObserver((entries) => {
      observer.disconnect();
      const inViewRows = entries
        .filter((entry) => entry.isIntersecting)
        .map((entry) => entry.target as HTMLElement)
        .sort((a, b) => (Number(a.style.order) || 0) - (Number(b.style.order) || 0));
      inViewRows.slice(0, 11).forEach((row, idx) => row.animate(
        [
          { opacity: 0.25, transform: "translate3d(0, 9px, 0) scale(0.992)" },
          { opacity: 1, transform: "none" },
        ],
        { duration: 190, delay: Math.min(idx, 10) * 11, easing: SPRING_CRISP, fill: "backwards" },
      ));
      const markers = inViewRows.flatMap((row) => [...row.querySelectorAll<HTMLElement>(".rank-move, .metric-delta")]);
      markers.forEach((marker, idx) => marker.animate(
        [
          { opacity: 0, transform: "translate3d(0, 4px, 0) scale(0.84)" },
          { opacity: 1, transform: "none" },
        ],
        { duration: 150, delay: 80 + Math.min(idx, 8) * 12, easing: SPRING_PILL, fill: "backwards" },
      ));
    }, { root: board });
    rows.forEach((row) => observer.observe(row));
  });
}
