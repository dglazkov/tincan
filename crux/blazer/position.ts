// Anchor-relative positioning engine (crux#279, crux#295): computes placement with logical sides (`start`/`end`),
// alignment, offset, viewport collision padding, flip, shift, and `visualViewport` bounds, writes `data-side`,
// `data-align`, and available/anchor CSS custom properties, and tracks scroll, resize, `visualViewport`, and
// `ResizeObserver`.

export type Side = "top" | "bottom" | "left" | "right" | "start" | "end";
export type PhysicalSide = "top" | "bottom" | "left" | "right";
export type Align = "start" | "center" | "end";
export type CollisionPadding = number | Partial<Record<PhysicalSide, number>>;

export interface PositionOptions {
  /** Preferred side relative to the anchor (`start` and `end` resolve against writing direction). Default `"bottom"`. */
  side?: Side;
  /** Alignment along the anchor's edge. Default `"center"`. */
  align?: Align;
  /** Gap in pixels between anchor and floating element (or callback reading CSS). Default `0`. */
  sideOffset?: number | ((floating: HTMLElement) => number);
  /** Offset in pixels along the alignment axis. Default `0`. */
  alignOffset?: number;
  /** Minimum distance in pixels from the viewport edges. Default `8`. */
  collisionPadding?: CollisionPadding;
  /** Flip to the opposite side when overflowing the viewport and the opposite side has more room. Default `true`. */
  flip?: boolean;
  /** Clamp along the alignment axis to stay within viewport collision padding. Default `true`. */
  shift?: boolean;
}

export interface Placement {
  x: number;
  y: number;
  side: PhysicalSide;
  align: Align;
  availableWidth: number;
  availableHeight: number;
  anchorWidth: number;
  anchorHeight: number;
}

const OPPOSITE: Record<PhysicalSide, PhysicalSide> = {
  top: "bottom",
  bottom: "top",
  left: "right",
  right: "left",
};

function normalizePadding(padding: CollisionPadding = 8): Record<PhysicalSide, number> {
  if (typeof padding === "number") {
    return { top: padding, right: padding, bottom: padding, left: padding };
  }
  return {
    top: padding.top ?? 0,
    right: padding.right ?? 0,
    bottom: padding.bottom ?? 0,
    left: padding.left ?? 0,
  };
}

function resolveSide(side: Side, rtl: boolean): PhysicalSide {
  if (side === "start") return rtl ? "right" : "left";
  if (side === "end") return rtl ? "left" : "right";
  return side;
}

interface ViewportBounds {
  left: number;
  top: number;
  width: number;
  height: number;
}

function getViewportBounds(): ViewportBounds {
  const { clientWidth, clientHeight } = document.documentElement;
  const vv = window.visualViewport;
  if (vv) {
    return {
      left: vv.offsetLeft ?? 0,
      top: vv.offsetTop ?? 0,
      width: vv.width ?? clientWidth,
      height: vv.height ?? clientHeight,
    };
  }
  return { left: 0, top: 0, width: clientWidth, height: clientHeight };
}

function availableOnSide(
  side: PhysicalSide,
  anchor: DOMRect,
  vp: ViewportBounds,
  pad: Record<PhysicalSide, number>,
  offset: number,
): number {
  if (side === "top") return anchor.top - vp.top - pad.top - offset;
  if (side === "bottom") return vp.top + vp.height - pad.bottom - anchor.bottom - offset;
  if (side === "left") return anchor.left - vp.left - pad.left - offset;
  return vp.left + vp.width - pad.right - anchor.right - offset;
}

function alignedCoord(
  side: PhysicalSide,
  align: Align,
  anchor: DOMRect,
  floatingWidth: number,
  floatingHeight: number,
  rtl: boolean,
  alignOffset: number,
): number {
  if (side === "top" || side === "bottom") {
    if (align === "center") {
      return anchor.left + anchor.width / 2 - floatingWidth / 2 + (rtl ? -alignOffset : alignOffset);
    }
    const atStart = align === "start";
    const alignLeft = rtl ? !atStart : atStart;
    return alignLeft ? anchor.left + alignOffset : anchor.right - floatingWidth - alignOffset;
  }
  if (align === "center") {
    return anchor.top + anchor.height / 2 - floatingHeight / 2 + alignOffset;
  }
  return align === "start" ? anchor.top + alignOffset : anchor.bottom - floatingHeight - alignOffset;
}

/** Computes viewport coordinates, resolved side/align, and available dimensions for `floating` relative to `anchor`. */
export function computePosition(anchor: HTMLElement, floating: HTMLElement, options: PositionOptions = {}): Placement {
  const {
    side = "bottom",
    align = "center",
    sideOffset = 0,
    alignOffset = 0,
    collisionPadding = 8,
    flip = true,
    shift = true,
  } = options;

  const rtl = getComputedStyle(anchor).direction === "rtl";
  const pad = normalizePadding(collisionPadding);
  const offset = typeof sideOffset === "function" ? sideOffset(floating) : sideOffset;
  const anchorRect = anchor.getBoundingClientRect();
  // Use offsetWidth/offsetHeight so `@starting-style` transforms (e.g. `translate: 0 4px`) do not skew layout size.
  const floatingWidth = floating.offsetWidth;
  const floatingHeight = floating.offsetHeight;
  const vp = getViewportBounds();

  let finalSide = resolveSide(side, rtl);
  if (flip) {
    const needed = finalSide === "top" || finalSide === "bottom" ? floatingHeight : floatingWidth;
    const primarySpace = availableOnSide(finalSide, anchorRect, vp, pad, offset);
    const opposite = OPPOSITE[finalSide];
    const oppositeSpace = availableOnSide(opposite, anchorRect, vp, pad, offset);
    if (primarySpace < needed && oppositeSpace > primarySpace) {
      finalSide = opposite;
    }
  }

  const availableWidth =
    finalSide === "left" || finalSide === "right"
      ? Math.max(0, availableOnSide(finalSide, anchorRect, vp, pad, offset))
      : Math.max(0, vp.width - pad.left - pad.right);
  const availableHeight =
    finalSide === "top" || finalSide === "bottom"
      ? Math.max(0, availableOnSide(finalSide, anchorRect, vp, pad, offset))
      : Math.max(0, vp.height - pad.top - pad.bottom);

  let x = 0;
  let y = 0;
  const cross = alignedCoord(finalSide, align, anchorRect, floatingWidth, floatingHeight, rtl, alignOffset);
  if (finalSide === "top" || finalSide === "bottom") {
    if (finalSide === "top") {
      // Clamp height to availableHeight so popovers using `max-height: var(--available-height)` do not clip past the top edge before ResizeObserver settles.
      const height = Math.min(floatingHeight, availableHeight);
      y = Math.max(vp.top + pad.top, anchorRect.top - offset - height);
    } else {
      y = anchorRect.bottom + offset;
    }
    const minX = vp.left + pad.left;
    const maxX = Math.max(minX, vp.left + vp.width - pad.right - floatingWidth);
    x = shift ? Math.max(minX, Math.min(cross, maxX)) : cross;
  } else {
    x = finalSide === "left" ? anchorRect.left - offset - floatingWidth : anchorRect.right + offset;
    const minY = vp.top + pad.top;
    const maxY = Math.max(minY, vp.top + vp.height - pad.bottom - floatingHeight);
    y = shift ? Math.max(minY, Math.min(cross, maxY)) : cross;
  }

  return {
    x,
    y,
    side: finalSide,
    align,
    availableWidth,
    availableHeight,
    anchorWidth: anchorRect.width,
    anchorHeight: anchorRect.height,
  };
}

/** Positions `floating` relative to `anchor` and writes `data-side`, `data-align`, and available/anchor CSS properties. */
export function applyPosition(anchor: HTMLElement, floating: HTMLElement, options: PositionOptions = {}): Placement {
  const placed = computePosition(anchor, floating, options);
  floating.style.left = `${placed.x}px`;
  floating.style.top = `${placed.y}px`;
  floating.setAttribute("data-side", placed.side);
  floating.setAttribute("data-align", placed.align);
  floating.style.setProperty("--available-width", `${placed.availableWidth}px`);
  floating.style.setProperty("--available-height", `${placed.availableHeight}px`);
  floating.style.setProperty("--anchor-width", `${placed.anchorWidth}px`);
  floating.style.setProperty("--anchor-height", `${placed.anchorHeight}px`);
  return placed;
}

/** Clears positioning styles and attributes previously written by `applyPosition`. */
export function clearPosition(floating: HTMLElement): void {
  floating.style.removeProperty("left");
  floating.style.removeProperty("top");
  floating.removeAttribute("data-side");
  floating.removeAttribute("data-align");
  floating.style.removeProperty("--available-width");
  floating.style.removeProperty("--available-height");
  floating.style.removeProperty("--anchor-width");
  floating.style.removeProperty("--anchor-height");
}

function shadowScrollAncestors(anchor: HTMLElement): EventTarget[] {
  const targets: EventTarget[] = [];
  let cur: Node | null = anchor.parentNode;
  while (cur) {
    if (cur instanceof Element) {
      const { overflowX, overflowY } = getComputedStyle(cur);
      if (/(auto|scroll)/.test(overflowX + overflowY)) targets.push(cur);
      cur = cur.parentNode;
    } else if (cur instanceof ShadowRoot) {
      cur = cur.host;
    } else {
      cur = null;
    }
  }
  return targets;
}

/** Continuously keeps `floating` positioned against `anchor` across scroll, resize, `visualViewport`, and size changes. */
export function trackPosition(anchor: HTMLElement, floating: HTMLElement, options: PositionOptions = {}): () => void {
  const update = () => applyPosition(anchor, floating, options);
  update();

  const controller = new AbortController();
  const { signal } = controller;
  window.addEventListener("scroll", update, { capture: true, passive: true, signal });
  window.addEventListener("resize", update, { passive: true, signal });
  window.visualViewport?.addEventListener("resize", update, { passive: true, signal });
  window.visualViewport?.addEventListener("scroll", update, { passive: true, signal });
  for (const ancestor of shadowScrollAncestors(anchor)) {
    ancestor.addEventListener("scroll", update, { passive: true, signal });
  }

  const observer = new ResizeObserver(update);
  observer.observe(anchor);
  observer.observe(floating);

  let stopped = false;
  return () => {
    if (stopped) return;
    stopped = true;
    controller.abort();
    observer.disconnect();
  };
}
