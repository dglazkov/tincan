// Roving focus (crux#278): manages one tab stop per group, arrow-key movement with RTL swapping, Home and End,
// wrap-around, and disabled skipping, shared by tabs, segmented controls, and the time and date pickers.

import type { ReactiveController, ReactiveControllerHost } from "lit";

export type RovingOrientation = "horizontal" | "vertical" | "both" | "grid";

export interface RovingMove {
  key: string;
  rtl: boolean;
  delta?: number;
  jump?: "start" | "end";
}

export interface RovingFocusOptions {
  /** Container element whose computed `direction` decides RTL arrow swapping. */
  container: () => HTMLElement | null;
  /** Navigable items in DOM order. */
  items: () => HTMLElement[];
  orientation: RovingOrientation;
  /** Column count when `orientation` is `"grid"`. */
  columns?: number;
  /** Whether movement wraps from the last item to the first and back (default `true`). */
  wrap?: boolean;
  /** Whether the whole group is currently inactive (for example `disabled` or a gallery `state`). */
  disabled?: () => boolean;
  /** Index that holds `tabindex="0"` after each host update. When omitted, keeps whichever enabled item is active. */
  activeIndex?: () => number;
  /** Called after arrow, Home, or End moves focus to a new enabled item. */
  onMove?: (index: number, item: HTMLElement) => void;
  /** Optional custom key handler for domain grids such as calendar month navigation. Receives RTL-adjusted `move`. */
  onKey?: (move: RovingMove, event: KeyboardEvent) => boolean | void;
}

const isItemDisabled = (item: HTMLElement): boolean =>
  (item as HTMLButtonElement).disabled || item.hasAttribute("disabled") || item.getAttribute("aria-disabled") === "true";

export class RovingFocusController implements ReactiveController {
  private readonly host: ReactiveControllerHost & HTMLElement;
  private readonly options: RovingFocusOptions;

  constructor(host: ReactiveControllerHost & HTMLElement, options: RovingFocusOptions) {
    this.host = host;
    this.options = options;
    host.addController(this);
  }

  hostUpdated() {
    this.sync();
  }

  /** Ensures one item holds `tabindex="0"` and all others hold `tabindex="-1"`. */
  sync() {
    const items = this.options.items();
    if (!items.length) return;
    let target = this.options.activeIndex ? this.options.activeIndex() : items.findIndex((item) => item.tabIndex === 0);
    if (this.options.activeIndex && target >= 0 && target < items.length) {
      if (isItemDisabled(items[target]!) && !this.options.disabled?.()) {
        const enabled = items.findIndex((item) => !isItemDisabled(item));
        if (enabled >= 0) target = enabled;
      }
    } else if (target < 0 || target >= items.length || isItemDisabled(items[target]!)) {
      target = items.findIndex((item) => !isItemDisabled(item));
    }
    for (let i = 0; i < items.length; i++) {
      items[i]!.tabIndex = i === target ? 0 : -1;
    }
  }

  /** Focuses the item currently holding the tab stop, or the first enabled item. */
  focus(options?: FocusOptions) {
    const items = this.options.items();
    const target =
      items.find((item) => item.tabIndex === 0 && !isItemDisabled(item)) ?? items.find((item) => !isItemDisabled(item));
    target?.focus(options);
  }

  handleKeyDown = (event: KeyboardEvent) => {
    if (this.options.disabled?.()) return;
    const container = this.options.container();
    const rtl = getComputedStyle(container ?? this.host).direction === "rtl";
    const move = this.resolveMove(event.key, rtl);
    if (this.options.onKey?.(move, event)) return;
    if (move.delta === undefined && !move.jump) return;

    const items = this.options.items();
    if (!items.length) return;
    event.preventDefault();

    const target = event.target as HTMLElement | null;
    let current = target ? items.indexOf(target) : -1;
    if (current < 0) current = this.options.activeIndex?.() ?? items.findIndex((item) => item.tabIndex === 0);
    if (current < 0) current = 0;

    const next = this.findNext(items, current, move);
    if (next < 0) return;
    for (let i = 0; i < items.length; i++) items[i]!.tabIndex = i === next ? 0 : -1;
    items[next]!.focus();
    this.options.onMove?.(next, items[next]!);
  };

  private resolveMove(key: string, rtl: boolean): RovingMove {
    const { orientation, columns = 1 } = this.options;
    let delta: number | undefined;
    let jump: "start" | "end" | undefined;
    if (key === "ArrowLeft" && orientation !== "vertical") delta = rtl ? 1 : -1;
    else if (key === "ArrowRight" && orientation !== "vertical") delta = rtl ? -1 : 1;
    else if (key === "ArrowUp" && orientation !== "horizontal") delta = orientation === "grid" ? -columns : -1;
    else if (key === "ArrowDown" && orientation !== "horizontal") delta = orientation === "grid" ? columns : 1;
    else if (key === "Home") jump = "start";
    else if (key === "End") jump = "end";
    return { key, rtl, delta, jump };
  }

  private findNext(items: HTMLElement[], current: number, move: RovingMove): number {
    const count = items.length;
    const wrap = this.options.wrap ?? true;
    if (move.jump === "start") return items.findIndex((item) => !isItemDisabled(item));
    if (move.jump === "end") {
      for (let i = count - 1; i >= 0; i--) if (!isItemDisabled(items[i]!)) return i;
      return -1;
    }
    const delta = move.delta!;
    const step = Math.abs(delta) > 1 ? delta : Math.sign(delta);
    let idx = current;
    for (let tries = 0; tries < count; tries++) {
      idx = wrap ? (((idx + step) % count) + count) % count : idx + step;
      if (idx < 0 || idx >= count) return -1;
      if (!wrap && this.options.orientation === "grid" && (move.key === "ArrowLeft" || move.key === "ArrowRight")) {
        const columns = this.options.columns ?? 1;
        if (Math.floor(idx / columns) !== Math.floor(current / columns)) return -1;
      }
      if (!isItemDisabled(items[idx]!)) return idx;
    }
    return -1;
  }
}
