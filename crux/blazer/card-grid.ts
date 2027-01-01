// A screen supplies one card per cell. Only its main action participates in arrow navigation.
import { html, LitElement, unsafeCSS } from "lit";
import { defineElement } from "./dev.ts";
import { trackFocusRecovery } from "./focus-recovery.ts";
import { RovingFocusController, type RovingFocusOptions, type RovingMove } from "./roving-focus.ts";
import { takeOver } from "./taken.ts";
import css from "./card-grid.css";

const isItemDisabled = (item: HTMLElement): boolean =>
  (item as HTMLButtonElement).disabled || item.hasAttribute("disabled") || item.getAttribute("aria-disabled") === "true";

export class BlazerCardGrid extends LitElement {
  static override styles = unsafeCSS(css);

  static override properties = {
    watchEnd: { type: Boolean, attribute: "watch-end", reflect: true },
  };

  /** Send near-end when scrolling or navigating to the last row. */
  declare watchEnd: boolean;

  private watching?: AbortController;
  private notified?: Element;
  private panel?: Element;
  private position = 0;
  private current: HTMLElement | undefined;
  private stopTracking: (() => void) | undefined;
  private readonly changes = new MutationObserver(() => {
    if (this.current && !this.contains(this.current)) this.current = undefined;
    if (this.notified && this.notified.parentElement !== this) this.notified = undefined;
    this.roving.sync();
  });

  private items = () => [...this.querySelectorAll<HTMLElement>("[data-primary]")].filter((item) => {
    if (item.closest("blazer-card-grid") !== this || this.contains(item.closest("[hidden]"))) return false;
    const section = item.closest("[data-section]");
    return !section || !this.contains(section);
  });

  private hasVisibleSections(): boolean {
    for (const child of this.children) {
      if (child.hasAttribute("data-section") && !child.hasAttribute("hidden")) return true;
    }
    return false;
  }

  private rows(columns: number): HTMLElement[][] {
    const result: HTMLElement[][] = [];
    let row: HTMLElement[] = [];
    const flush = () => {
      if (row.length) {
        result.push(row);
        row = [];
      }
    };
    for (const child of this.children) {
      if (child.hasAttribute("hidden")) continue;
      if (child.hasAttribute("data-section")) {
        flush();
        continue;
      }
      const item = child.matches("[data-primary]")
        ? (child as HTMLElement)
        : [...child.querySelectorAll<HTMLElement>("[data-primary]")].find(
            (el) => el.closest("blazer-card-grid") === this && !this.contains(el.closest("[hidden]")),
          );
      if (!item || this.contains(item.closest("[hidden]"))) continue;
      row.push(item);
      if (row.length === columns) flush();
    }
    flush();
    return result;
  }

  private handleGroupedKey(move: RovingMove, event: KeyboardEvent): boolean {
    const columns = Math.max(1, this.moves.columns ?? 1);
    const gridRows = this.rows(columns);
    if (!gridRows.length) return true;
    const flat = gridRows.flat();

    event.preventDefault();
    const target = event.target as HTMLElement | null;
    let r = -1;
    let c = -1;
    if (target) {
      for (let i = 0; i < gridRows.length; i++) {
        const col = gridRows[i]!.indexOf(target);
        if (col >= 0) {
          r = i;
          c = col;
          break;
        }
      }
    }
    if (r < 0) return true;

    let next: HTMLElement | undefined;
    if (move.jump === "start") {
      next = flat.find((item) => !isItemDisabled(item));
    } else if (move.jump === "end") {
      for (let i = flat.length - 1; i >= 0; i--) {
        if (!isItemDisabled(flat[i]!)) {
          next = flat[i];
          break;
        }
      }
    } else if (move.key === "ArrowLeft" || move.key === "ArrowRight") {
      const row = gridRows[r]!;
      const step = move.delta! > 0 ? 1 : -1;
      for (let col = c + step; col >= 0 && col < row.length; col += step) {
        if (!isItemDisabled(row[col]!)) {
          next = row[col];
          break;
        }
      }
    } else if (move.key === "ArrowUp" || move.key === "ArrowDown") {
      const step = move.key === "ArrowDown" ? 1 : -1;
      for (let nr = r + step; nr >= 0 && nr < gridRows.length; nr += step) {
        const row = gridRows[nr]!;
        const nc = Math.min(c, row.length - 1);
        if (!isItemDisabled(row[nc]!)) {
          next = row[nc];
          break;
        }
      }
    }

    if (!next) return true;
    for (const item of flat) item.tabIndex = item === next ? 0 : -1;
    this.current = next;
    next.focus();
    if (this.watching) {
      // Focus can scroll the panel. Count that scroll and the key as one move.
      this.position = this.scrollPosition();
      this.approach(gridRows[gridRows.length - 1]!.includes(next));
    }
    return true;
  }

  private readonly moves: RovingFocusOptions = {
    container: () => this,
    items: this.items,
    orientation: "grid",
    wrap: false,
    onKey: (move, event) => {
      if (!this.hasVisibleSections()) return false;
      if (move.delta === undefined && !move.jump) return false;
      return this.handleGroupedKey(move, event);
    },
    onMove: (index) => {
      if (!this.watching) return;
      // Focus can scroll the panel. Count that scroll and the key as one move.
      this.position = this.scrollPosition();
      const columns = this.moves.columns!;
      const row = (i: number) => Math.floor(i / columns);
      this.approach(row(index) === row(this.items().length - 1));
    },
    activeIndex: () => this.current ? this.items().indexOf(this.current) : -1,
  };
  private readonly roving = new RovingFocusController(this, this.moves);

  constructor() {
    super();
    this.watchEnd = false;
    this.addEventListener("keydown", (event) => {
      if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
      if (!["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End"].includes(event.key)) return;
      const item = event.target as HTMLElement;
      if (!item.matches("[data-primary]") || item.closest("blazer-card-grid") !== this) return;
      const section = item.closest("[data-section]");
      if (section && this.contains(section)) return;
      // Read the tracks at the keystroke, including a resize since the last frame.
      const grid = this.renderRoot.querySelector(".grid");
      if (!grid) return;
      this.moves.columns = getComputedStyle(grid).gridTemplateColumns.trim().split(/\s+/).filter(Boolean).length || 1;
      this.roving.handleKeyDown(event);
    });
    this.addEventListener("focusin", (event) => this.follow(event.target as HTMLElement));
    this.addEventListener("focusout", (event) => {
      if (event.relatedTarget) this.release();
    });
  }

  private follow(target: HTMLElement) {
    if (target.closest("blazer-card-grid") !== this) return;
    let card = target;
    while (card.parentElement !== this) card = card.parentElement!;
    const items = this.items();
    const index = items.findIndex((item) => card.contains(item));
    if (index >= 0) {
      this.current = items[index];
      this.roving.sync();
    }
    // One tracker for the focused control, even in a gallery of many cards.
    this.release();
    this.stopTracking = trackFocusRecovery(target, {
      fallback: () => {
        const remaining = new Set(this.items());
        // Filtering can remove several earlier cards in the same render.
        const nearby = index >= 0 ? [...items.slice(index), ...items.slice(0, index).reverse()] : items;
        return [...nearby.filter((item) => remaining.delete(item)), ...remaining];
      },
    });
  }

  // Measure only on movement. Reflow and card replacement cannot start another batch.
  private approach(lastRow?: boolean, forward = true) {
    let last = this.lastElementChild;
    while (last && (last.hasAttribute("hidden") || last.hasAttribute("data-section"))) {
      last = last.previousElementSibling;
    }
    if (!last) return;
    if (lastRow === undefined) {
      const row = last.getBoundingClientRect();
      const top = this.panel ? this.panel.getBoundingClientRect().top + this.panel.clientTop : 0;
      const bottom = top + (this.panel?.clientHeight ?? innerHeight);
      lastRow = row.bottom > Math.max(0, top) && row.top < Math.min(innerHeight, bottom);
    }
    if (!lastRow) {
      this.notified = undefined;
    } else if (forward && this.notified !== last) {
      this.notified = last;
      this.dispatchEvent(new Event("near-end", { bubbles: true, composed: true }));
    }
  }

  private scrollPosition() {
    return this.panel?.scrollTop ?? scrollY;
  }

  protected override updated() {
    if (!this.watchEnd || !this.isConnected) return this.stopWatching();
    if (this.watching) return;
    this.watching = new AbortController();
    const options = { signal: this.watching.signal, passive: true };
    for (let node: Element | null = this; node;) {
      if (/auto|scroll/.test(getComputedStyle(node).overflowY)) {
        this.panel = node;
        break;
      }
      const root = node.getRootNode();
      node = node.assignedSlot ?? node.parentElement ?? (root instanceof ShadowRoot ? root.host : null);
    }
    this.position = this.scrollPosition();
    (this.panel ?? window).addEventListener("scroll", () => {
      const previous = this.position;
      this.position = this.scrollPosition();
      if (previous !== this.position) this.approach(undefined, this.position > previous);
    }, options);

    // A tall panel may have no scroll range at all.
    const fits = () => {
      const box = this.panel ?? document.documentElement;
      return box.scrollHeight <= box.clientHeight;
    };
    this.addEventListener("wheel", (event) => {
      if (event.deltaY > 0 && !event.ctrlKey && fits()) this.approach();
    }, options);
    let start = 0;
    this.addEventListener("touchstart", (event) => start = event.touches[0]!.clientY, options);
    this.addEventListener("touchend", (event) => {
      if (start - event.changedTouches[0]!.clientY > 12 && fits()) this.approach();
    }, options);
  }

  private stopWatching() {
    this.watching?.abort();
    this.watching = this.panel = this.notified = undefined;
  }

  override connectedCallback() {
    super.connectedCallback();
    this.changes.observe(this, {
      childList: true, subtree: true, attributes: true,
      attributeFilter: ["hidden", "disabled", "aria-disabled", "data-primary", "data-section"],
    });
    const focused = this.querySelector<HTMLElement>(":focus");
    if (focused) this.follow(focused);
    this.requestUpdate();
  }

  private release() {
    this.stopTracking?.();
    this.stopTracking = undefined;
  }

  override disconnectedCallback() {
    this.stopWatching();
    this.changes.disconnect();
    this.release();
    super.disconnectedCallback();
  }

  protected override createRenderRoot() {
    takeOver(this);
    return super.createRenderRoot();
  }

  override render() {
    return html`<div class="grid" part="grid"><slot></slot></div>`;
  }
}

defineElement("blazer-card-grid", BlazerCardGrid);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-card-grid": BlazerCardGrid;
  }
}
