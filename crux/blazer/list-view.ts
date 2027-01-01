// Filterable, searchable list view (crux#306): observes light-DOM `<option>` filter items and `<template data-icon>`
// icons, renders 32px filter chips with middle-dot counts (`Label · N`), provides unified inline left-expanding search
// with zero layout shift, flat borderless hairline surface with section-header hairline masking, built-in calm status
// views (`empty`, `no-matches`, `loading`, `error`), and trailing/footer slots while products keep row ownership.

import { html, LitElement, nothing, type PropertyValues, unsafeCSS } from "lit";
import { guard } from "lit/directives/guard.js";
import "./button.ts";
import "./chip.ts";
import { checkName, defineElement, DEV } from "./dev.ts";
import "./icon-button.ts";
import css from "./list-view.css";
import "./progress.ts";
import { takeOver } from "./taken.ts";

export type ListViewStatus = "empty" | "no-matches" | "loading" | "error";
export type ListViewStatusTone = "good" | "error";

export interface ListViewFilterDetail {
  filter: string;
}

export interface ListViewSearchDetail {
  query: string;
  open: boolean;
}

export interface ListViewSearchToggleDetail {
  open: boolean;
}

interface ParsedFilter {
  value: string;
  label: string;
  count: string | null;
  icon: string;
  keep: boolean;
  disabled: boolean;
  selectedAttr: boolean;
}

interface ParsedLightDom {
  filters: ParsedFilter[];
  hasEnd: boolean;
  hasFooter: boolean;
  hasStatusIcon: boolean;
}

const SEARCH_ICON = html`<svg slot="icon" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="9" cy="9" r="6"/><path d="M13.5 13.5 17 17"/></svg>`;
const CLOSE_ICON = html`<svg slot="icon" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4.5 4.5 11.5 11.5M11.5 4.5 4.5 11.5"/></svg>`;
const GOOD_ICON = html`<svg viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5 13l4 4L19 7"/></svg>`;
const ERROR_ICON = html`<svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 8v4.5M12 16h.01"/></svg>`;

const VALID_STATUSES = new Set<ListViewStatus>(["empty", "no-matches", "loading", "error"]);

const OBSERVED_ATTRS = [
  "value",
  "selected",
  "disabled",
  "hidden",
  "slot",
  "label",
  "data-count",
  "data-icon",
  "data-keep",
];

function truthyAttr(el: Element, name: string): boolean {
  return el.hasAttribute(name) && el.getAttribute(name) !== "false";
}

function isZeroCount(count: string | null): boolean {
  if (count === null || count === "") return false;
  const n = Number(count);
  return Number.isFinite(n) && n === 0;
}

function defaultStatusTitle(status: ListViewStatus): string {
  switch (status) {
    case "empty":
      return "Nothing here";
    case "no-matches":
      return "Nothing matches";
    case "loading":
      return "Loading…";
    case "error":
      return "Couldn't load items";
  }
}

export class BlazerListView extends LitElement {
  static override properties = {
    filter: { reflect: true },
    filterLabel: { attribute: "filter-label" },
    keepEmptyFilters: { type: Boolean, reflect: true, attribute: "keep-empty-filters" },
    searchable: { type: Boolean, reflect: true },
    searchOpen: { type: Boolean, reflect: true, attribute: "search-open" },
    query: { type: String },
    searchPlaceholder: { attribute: "search-placeholder" },
    searchLabel: { attribute: "search-label" },
    resultCount: { attribute: "result-count" },
    status: { reflect: true },
    statusTitle: { attribute: "status-title" },
    statusBody: { attribute: "status-body" },
    statusAction: { attribute: "status-action" },
    statusTone: { reflect: true, attribute: "status-tone" },
    domVersion: { state: true },
    searchClosing: { state: true },
  };

  static override styles = unsafeCSS(css);

  /** Active filter option value. */
  declare filter: string | null;
  /** Accessible name for the filter chip group (defaults to `"Filters"`). */
  declare filterLabel: string | null;
  /** Keeps zero-count filter chips visible instead of hiding them. */
  declare keepEmptyFilters: boolean;
  /** Enables the inline left-expanding search control in the toolbar. */
  declare searchable: boolean;
  /** Whether the inline search pill is expanded. */
  declare searchOpen: boolean;
  /** Current search query text. */
  declare query: string;
  /** Placeholder text for the inline search input (defaults to `"Search"`). */
  declare searchPlaceholder: string | null;
  /** Accessible label for the search trigger and input (defaults to placeholder or `"Search"`). */
  declare searchLabel: string | null;
  /** Muted tabular-nums result summary displayed in the toolbar (for example `"2 of 6"`). */
  declare resultCount: string | null;
  /** Built-in status view replacing the item list (`"empty"`, `"no-matches"`, `"loading"`, or `"error"`). */
  declare status: ListViewStatus | null;
  /** Heading for the built-in status view. */
  declare statusTitle: string | null;
  /** Supporting copy for the built-in status view. */
  declare statusBody: string | null;
  /** Label for the built-in subtle status action button. */
  declare statusAction: string | null;
  /** Tone accent for the status view (`"good"` or `"error"`). */
  declare statusTone: ListViewStatusTone | null;
  declare private domVersion: number;
  declare private searchClosing: boolean;

  private initializedFilter = false;
  private closingSeq = 0;
  /** The selected chip's value as last drawn, undefined before any was. */
  private drawnFilter: string | null | undefined = undefined;
  /** Whether the chips are being scrolled, and whether the selected one waits for that to end. */
  private scrolling = false;
  private waiting = false;
  /** Where `keepSelected` last left the chips, whose own scroll event is no one's scrolling. */
  private placed: number | null = null;
  /** How far the chips could scroll then. */
  private reach = 0;
  /** Whether the selected chip is to be shown wherever it stood: it is another, or its row is another width. */
  private owed = false;
  /** Where the chips scrolled to would have the selected one's left at its row's start, and its right at its row's end,
   * as last laid out. */
  private stood: { left: number; right: number } | null = null;
  /** Heard once the chips are laid out and before they are painted, so nothing here lays the page out itself. */
  private readonly chipsSized = new ResizeObserver((sizes) => {
    for (const { target } of sizes) {
      if (target === this.chipsEl) this.owed = true;
      else if (!target.isConnected) this.chipsSized.unobserve(target);
    }
    this.keepSelected();
  });
  private sized = new WeakSet<Element>();
  private readonly watched = new MutationObserver(() => {
    this.domVersion++;
    this.requestUpdate();
  });

  constructor() {
    super();
    this.filter = null;
    this.filterLabel = null;
    this.keepEmptyFilters = false;
    this.searchable = false;
    this.searchOpen = false;
    this.query = "";
    this.searchPlaceholder = null;
    this.searchLabel = null;
    this.resultCount = null;
    this.status = null;
    this.statusTitle = null;
    this.statusBody = null;
    this.statusAction = null;
    this.statusTone = null;
    this.domVersion = 0;
    this.searchClosing = false;
  }

  private get chipsEl(): HTMLElement | null {
    return this.renderRoot?.querySelector<HTMLElement>(".chips") ?? null;
  }

  private get searchWrapEl(): HTMLElement | null {
    return this.renderRoot?.querySelector<HTMLElement>(".search") ?? null;
  }

  private get searchTriggerEl(): HTMLElement | null {
    return this.renderRoot?.querySelector<HTMLElement>(".search-trigger") ?? null;
  }

  private get searchInputEl(): HTMLInputElement | null {
    return this.renderRoot?.querySelector<HTMLInputElement>(".search-input") ?? null;
  }

  override connectedCallback() {
    super.connectedCallback();
    this.watched.observe(this, {
      childList: true,
      subtree: true,
      characterData: true,
      attributes: true,
      attributeFilter: OBSERVED_ATTRS,
    });
    if (this.hasUpdated) this.measureChips();
  }

  override disconnectedCallback() {
    super.disconnectedCallback();
    this.watched.disconnect();
    this.chipsSized.disconnect();
    this.sized = new WeakSet();
    this.scrolling = false;
    this.closingSeq++;
  }

  protected override createRenderRoot() {
    takeOver(this);
    return super.createRenderRoot();
  }

  protected override firstUpdated() {
    if (DEV) {
      checkName(this, "give it an `aria-label`", () => Boolean(this.getAttribute("aria-label")?.trim()));
    }
  }

  protected override willUpdate(changed: PropertyValues) {
    super.willUpdate(changed);
    if (!this.initializedFilter) {
      this.initializedFilter = true;
      if (this.filter === null) {
        const selected = this.parseLightDom().filters.find((opt) => opt.selectedAttr);
        if (selected) this.filter = selected.value;
      }
    }
    if (changed.has("searchable") && !this.searchable && (this.searchOpen || this.searchClosing)) {
      this.searchOpen = false;
      this.closingSeq++;
      this.searchClosing = false;
    }
  }

  protected override updated(changed: PropertyValues) {
    super.updated(changed);
    const drawn = this.chipsEl?.querySelector<HTMLElement>("blazer-chip[selected]")?.dataset.filter ?? null;
    if (drawn !== this.drawnFilter) {
      this.drawnFilter = drawn;
      this.measureChips();
    } else {
      this.measureNewChips();
    }
  }

  /** Has the row's size said again, as it is next laid out, and then each time it or a chip's changes. */
  private measureChips() {
    const chips = this.chipsEl;
    if (!chips) return;
    this.chipsSized.unobserve(chips);
    this.chipsSized.observe(chips);
    this.measureNewChips();
  }

  private measureNewChips() {
    for (const chip of this.chipsEl?.children ?? []) {
      if (this.sized.has(chip)) continue;
      this.sized.add(chip);
      this.chipsSized.observe(chip);
    }
  }

  /** Scrolls the chips, and nothing around them, as far as the selected one needs to be whole inside their padding,
   * whose end keeps it clear of the fade. No chip is wider than that. Where only a chip's width changed, it does so if
   * that is what cut the selected one: a side already cut where the chips are scrolled to is a person's to leave so. */
  private keepSelected() {
    const chips = this.chipsEl;
    if (!chips?.clientWidth) {
      // Hidden chips' scrolling may never be said to end.
      this.scrolling = false;
      return;
    }
    this.waiting = this.scrolling;
    if (this.scrolling) return;
    const { owed, stood } = this;
    this.owed = false;
    this.stood = null;
    const chip = chips.querySelector("blazer-chip[selected]");
    if (!chip) return;
    const style = getComputedStyle(chips);
    const room = chips.getBoundingClientRect();
    const box = chip.getBoundingClientRect();
    const left = box.left - room.left - parseFloat(style.paddingLeft);
    const right = box.right - room.right + parseFloat(style.paddingRight);
    const at = chips.scrollLeft;
    this.stood = { left: at + left, right: at + right };
    const by = Math.min(left, Math.max(0, right));
    // A pixel is a scroll's own rounding.
    const cutBefore = !owed && stood && (by < 0 ? stood.left - at < -1 : stood.right - at > 1);
    if (by && !cutBefore) chips.scrollLeft += by;
    this.placed = chips.scrollLeft;
    this.reach = chips.scrollWidth - chips.clientWidth;
  }

  private onChipsScroll = () => {
    const chips = this.chipsEl;
    // A browser that never says a scroll ended is not waited for.
    if (!chips || this.scrolling || !("onscrollend" in window) || chips.scrollLeft === this.placed) return;
    // Nor are chips with less to scroll, which scroll back by themselves: right to left, Chrome never says that ended.
    this.scrolling = chips.scrollWidth - chips.clientWidth >= this.reach;
  };

  private onChipsScrollEnd = () => {
    this.scrolling = false;
    if (this.waiting) this.keepSelected();
  };

  /** Expands the inline search pill and focuses its input. */
  openSearch() {
    if (!this.searchable) return;
    if (!this.searchOpen) {
      this.closingSeq++;
      this.searchClosing = false;
      this.searchOpen = true;
      this.emitSearchToggle(true);
    }
    void this.updateComplete.then(() => {
      this.searchInputEl?.focus({ preventScroll: true });
    });
  }

  /** Collapses the inline search pill and clears any active query. */
  closeSearch() {
    this.collapseSearch(false);
  }

  /** Clears the current search query without collapsing the search pill. */
  clearSearch() {
    const hadQuery = this.query.length > 0;
    this.query = "";
    if (this.searchInputEl) this.searchInputEl.value = "";
    if (hadQuery) {
      this.emitSearch();
    }
  }

  private collapseSearch(returnFocus: boolean) {
    if (!this.searchOpen) return;
    const seq = ++this.closingSeq;
    const wrap = this.searchWrapEl;
    const reduced = typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
    const duration = wrap ? parseFloat(getComputedStyle(wrap).transitionDuration) : 0;
    const width = wrap ? parseFloat(getComputedStyle(wrap).width) : 0;
    const closedWidth = wrap ? parseFloat(getComputedStyle(wrap).height) : 0;
    // Keep inputs mounted only if `.search` is wider than its closed square (`width === height`) so a `width` transition can run.
    this.searchClosing = !reduced && duration > 0 && Number.isFinite(width) && width > closedWidth;
    this.searchOpen = false;
    if (this.searchClosing && wrap) {
      void this.updateComplete.then(() => {
        if (this.closingSeq !== seq || this.searchOpen || !this.searchClosing) return;
        const widthAnim = wrap
          .getAnimations()
          .find(
            (a) =>
              (a as Animation & { transitionProperty?: string }).transitionProperty === "width" &&
              a.playState !== "finished" &&
              a.playState !== "idle",
          );
        if (!widthAnim) {
          this.searchClosing = false;
          return;
        }
        void widthAnim.finished
          .catch(() => undefined)
          .finally(() => {
            if (this.closingSeq === seq && !this.searchOpen) {
              this.searchClosing = false;
            }
          });
      });
    }
    const hadQuery = this.query.length > 0;
    if (hadQuery) {
      this.query = "";
      if (this.searchInputEl) this.searchInputEl.value = "";
      this.emitSearch();
    }
    this.emitSearchToggle(false);
    if (returnFocus) {
      void this.updateComplete.then(() => {
        this.searchTriggerEl?.focus({ preventScroll: true });
      });
    }
  }

  private emitFilterChange(filter: string) {
    const detail: ListViewFilterDetail = { filter };
    this.dispatchEvent(new CustomEvent("filter-change", { detail, bubbles: true, composed: true }));
  }

  private emitSearch() {
    const detail: ListViewSearchDetail = { query: this.query, open: this.searchOpen };
    this.dispatchEvent(new CustomEvent("search", { detail, bubbles: true, composed: true }));
  }

  private emitSearchToggle(open: boolean) {
    const detail: ListViewSearchToggleDetail = { open };
    this.dispatchEvent(new CustomEvent("search-toggle", { detail, bubbles: true, composed: true }));
  }

  private onChipClick(option: ParsedFilter) {
    if (option.disabled) return;
    this.filter = option.value;
    this.emitFilterChange(option.value);
  }

  private onSearchTriggerClick = () => {
    if (!this.searchOpen) {
      this.openSearch();
    } else {
      this.searchInputEl?.focus({ preventScroll: true });
    }
  };

  private onSearchCloseClick = () => {
    if (this.query.length > 0) {
      this.clearSearch();
      this.searchInputEl?.focus({ preventScroll: true });
    } else {
      this.collapseSearch(true);
    }
  };

  private onSearchInput = (event: Event) => {
    this.query = (event.target as HTMLInputElement).value;
    this.emitSearch();
  };

  private onSearchKeyDown = (event: KeyboardEvent) => {
    if (event.isComposing) return;
    if (event.key === "Escape" && this.searchOpen) {
      event.preventDefault();
      event.stopPropagation();
      this.collapseSearch(true);
    }
  };

  private onSearchFocusOut = (event: FocusEvent) => {
    if (!this.searchOpen || this.query.trim()) return;
    const next = event.relatedTarget as Node | null;
    if (next && this.searchWrapEl?.contains(next)) return;
    this.collapseSearch(false);
  };

  private onSearchTransitionEnd = (event: TransitionEvent) => {
    if (event.target === this.searchWrapEl && event.propertyName === "width" && !this.searchOpen) {
      this.closingSeq++;
      this.searchClosing = false;
    }
  };

  private onStatusActionClick = () => {
    this.dispatchEvent(new Event("status-action", { bubbles: true, composed: true }));
  };

  private parseLightDom(): ParsedLightDom {
    const filters: ParsedFilter[] = [];
    let hasEnd = false;
    let hasFooter = false;
    let hasStatusIcon = false;

    for (const child of this.children) {
      const hidden = (child as HTMLElement).hidden;
      const slot = child.getAttribute("slot");
      if (!hidden) {
        if (slot === "end") hasEnd = true;
        else if (slot === "footer") hasFooter = true;
        else if (slot === "status-icon") hasStatusIcon = true;
      }
      if (hidden || slot !== null) continue;
      if (child instanceof HTMLOptionElement) {
        const rawCount = child.getAttribute("data-count");
        const count = rawCount !== null && rawCount.trim() !== "" ? rawCount.trim() : null;
        const keep = truthyAttr(child, "data-keep");
        if (isZeroCount(count) && !this.keepEmptyFilters && !keep) continue;
        const value = child.value;
        const label = (child.textContent ?? "").trim() || child.getAttribute("label")?.trim() || value;
        filters.push({
          value,
          label,
          count,
          icon: child.getAttribute("data-icon") ?? "",
          keep,
          disabled: child.disabled,
          selectedAttr: child.hasAttribute("selected"),
        });
      }
    }

    return { filters, hasEnd, hasFooter, hasStatusIcon };
  }

  private findIconTemplate(name: string): HTMLTemplateElement | null {
    if (!name) return null;
    for (const child of this.children) {
      if (child instanceof HTMLTemplateElement && child.getAttribute("data-icon") === name) {
        return child;
      }
    }
    return null;
  }

  private renderChipIcon(name: string): unknown {
    return guard([name, this.domVersion], () => {
      const tmpl = this.findIconTemplate(name);
      if (!tmpl) return nothing;
      return html`<span slot="icon" class="chip-icon" aria-hidden="true">${tmpl.content.cloneNode(true)}</span>`;
    });
  }

  private renderStatusContent(activeStatus: ListViewStatus | null, hasStatusIcon: boolean) {
    if (!activeStatus) return nothing;

    const title = this.statusTitle !== null ? this.statusTitle : defaultStatusTitle(activeStatus);
    const body = this.statusBody?.trim() || "";
    const action = this.statusAction?.trim() || "";

    if (activeStatus === "loading") {
      const label = title || "Loading";
      return html`<span class="status-inline"><blazer-progress label=${label}></blazer-progress>${title ? html`<span>${title}</span>` : nothing}</span>${body ? html`<p class="status-body">${body}</p>` : nothing}`;
    }

    const defaultIcon =
      this.statusTone === "good"
        ? GOOD_ICON
        : activeStatus === "error" || this.statusTone === "error"
          ? ERROR_ICON
          : nothing;

    const iconPart =
      hasStatusIcon || defaultIcon !== nothing
        ? html`<div class="status-icon"><slot name="status-icon">${defaultIcon}</slot></div>`
        : html`<slot name="status-icon"></slot>`;

    return html`${iconPart}${title ? html`<p class="status-title">${title}</p>` : nothing}${body ? html`<p class="status-body">${body}</p>` : nothing}<slot name="status-action">${action ? html`<blazer-button kind="subtle" @click=${this.onStatusActionClick}>${action}</blazer-button>` : nothing}</slot>`;
  }

  override render() {
    const parsed = this.parseLightDom();
    const resultCount = this.resultCount?.trim() || "";
    const hasToolbar = parsed.filters.length > 0 || this.searchable || Boolean(resultCount) || parsed.hasEnd;
    const activeStatus = this.status && VALID_STATUSES.has(this.status) ? this.status : null;
    const placeholder = this.searchPlaceholder?.trim() || "Search";
    const searchLabel = this.searchLabel?.trim() || placeholder;
    const closeLabel = this.query.length > 0 ? "Clear search" : "Close search";
    const searchCls = [
      "search",
      this.searchOpen ? "is-open" : "",
      this.searchClosing ? "is-closing" : "",
    ]
      .filter(Boolean)
      .join(" ");

    return html`<div part="toolbar" class="toolbar" ?hidden=${!hasToolbar}><div class="controls"><div part="chips" class="chips" role="group" aria-label=${this.filterLabel?.trim() || "Filters"} ?hidden=${!parsed.filters.length} @scroll=${this.onChipsScroll} @scrollend=${this.onChipsScrollEnd}>${parsed.filters.map((opt) => {
      const selected = this.filter !== null ? opt.value === this.filter : opt.selectedAttr;
      const label = opt.count !== null ? `${opt.label} \u00b7 ${opt.count}` : opt.label;
      return html`<blazer-chip ?selected=${selected} ?disabled=${opt.disabled} data-filter=${opt.value} @click=${() => this.onChipClick(opt)}>${opt.icon ? this.renderChipIcon(opt.icon) : nothing}${label}</blazer-chip>`;
    })}</div><div part="end" class="end"><div class="end-collapsible">${resultCount ? html`<span class="result-count">${resultCount}</span>` : nothing}<slot name="end"></slot></div>${this.searchable ? html`<span class="search-slot" aria-hidden="true"></span>` : nothing}</div>${this.searchable
      ? html`<div part="search" class=${searchCls} @focusout=${this.onSearchFocusOut} @transitionend=${this.onSearchTransitionEnd} @transitioncancel=${this.onSearchTransitionEnd}><blazer-icon-button class="search-trigger" kind="subtle" label=${searchLabel} aria-expanded=${this.searchOpen ? "true" : "false"} @click=${this.onSearchTriggerClick}>${SEARCH_ICON}</blazer-icon-button><input type="search" class="search-input" aria-label=${searchLabel} placeholder=${placeholder} tabindex=${this.searchOpen ? "0" : "-1"} aria-hidden=${this.searchOpen ? nothing : "true"} .value=${this.query} @input=${this.onSearchInput} @keydown=${this.onSearchKeyDown}><blazer-icon-button class="search-close" kind="subtle" label=${closeLabel} tabindex=${this.searchOpen ? "0" : "-1"} aria-hidden=${this.searchOpen ? nothing : "true"} @click=${this.onSearchCloseClick}>${CLOSE_ICON}</blazer-icon-button></div>`
      : nothing}</div></div><div part="surface" class="surface"><div class="items"><slot></slot></div><div part="status" class="status" role=${activeStatus ? (activeStatus === "error" ? "alert" : "status") : nothing} ?hidden=${!activeStatus}>${this.renderStatusContent(activeStatus, parsed.hasStatusIcon)}</div></div><footer part="footer" class="footer" ?hidden=${!parsed.hasFooter}><slot name="footer"></slot></footer>`;
  }
}

defineElement("blazer-list-view", BlazerListView);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-list-view": BlazerListView;
  }
}
