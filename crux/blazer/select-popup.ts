// Shared dropdown/bottom-sheet listbox, finder, typeahead, keyboard navigation, and PopupController integration
// (crux#296, crux#447), consumed by BlazerSelect, BlazerSegmented, and BlazerTabs.

import { html, nothing, type ReactiveController, type ReactiveControllerHost, type TemplateResult } from "lit";
import { PopupController } from "./popup.ts";

export const DEFAULT_THRESHOLD = 8;
export const PHONE_MEDIA = "(max-width: 600px)";

export const CHEVRON = html`<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 6l4 4 4-4"/></svg>`;
const SEARCH = html`<svg class="finder-icon" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="7" cy="7" r="4.5"/><path d="M10.5 10.5L14 14"/></svg>`;
const CHECK = html`<svg class="check" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3.5 8.5l3 3 6-6.5"/></svg>`;
const CLEAR = html`<svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" aria-hidden="true"><path d="M4.5 4.5l7 7M11.5 4.5l-7 7"/></svg>`;

export interface SelectOptionItem {
  value: string;
  label: string;
  description?: string;
  group?: string;
  icon?: string;
  count?: string;
  disabled?: boolean;
  selectedAttr?: boolean;
}

export interface SelectPopupOptions {
  /** Current selected value (empty or undefined when none is selected). */
  getValue: () => string | undefined;
  /** Current options from the host's single source of truth. */
  getItems: () => SelectOptionItem[];
  /** Accessible label for the sheet header, listbox, and finder. */
  getLabel: () => string;
  /** Whether opening and selecting are blocked (disabled, readonly, or forced gallery state). */
  isStill: () => boolean;
  /** Trigger element used for anchor positioning and focus return. */
  getTrigger: () => HTMLElement | null;
  /** Minimum option count that shows the built-in finder (`0` always shows it; defaults to 8). */
  getThreshold?: () => number;
  /** Optional cloned icon renderer for `item.icon`. */
  renderIcon?: (name: string, cls: string) => unknown;
  /** Called when an enabled option is chosen, with its original index in `getItems()`. */
  onSelect: (item: SelectOptionItem, index: number) => void;
  /** Called whenever open state changes (e.g. so `BlazerSelect` can reflect `open`). */
  onOpenChange?: (open: boolean) => void;
}

type IndexedItem = { item: SelectOptionItem; index: number };

function highlight(text: string, query: string): unknown {
  if (!query) return text;
  const idx = text.toLowerCase().indexOf(query.toLowerCase());
  if (idx < 0) return text;
  const before = text.slice(0, idx);
  const match = text.slice(idx, idx + query.length);
  const after = text.slice(idx + query.length);
  return html`${before}<mark>${match}</mark>${after}`;
}

export class SelectPopupController implements ReactiveController {
  readonly host: ReactiveControllerHost & HTMLElement & { renderRoot: HTMLElement | DocumentFragment; updateComplete: Promise<boolean> };
  readonly options: SelectPopupOptions;
  readonly popup: PopupController;

  private openState = false;
  query = "";
  activeIndex = -1;
  isPhone: boolean;
  private focusOnOpen = false;
  private typeahead = "";
  private typeaheadTimer = 0;
  private phoneQuery: MediaQueryList | null = null;
  private dirtyPosition = false;
  private lastItemsKey = "";
  private lastQuery = "";
  private lastPhone = false;

  constructor(
    host: ReactiveControllerHost & HTMLElement & { renderRoot: HTMLElement | DocumentFragment; updateComplete: Promise<boolean> },
    options: SelectPopupOptions,
  ) {
    this.host = host;
    this.options = options;
    this.isPhone = typeof matchMedia === "function" ? matchMedia(PHONE_MEDIA).matches : false;
    host.addController(this);
    this.popup = new PopupController(host, {
      isOpen: () => this.openState,
      content: () => this.floating,
      anchor: () => this.options.getTrigger(),
      trigger: () => this.options.getTrigger(),
      modal: () => this.isPhone,
      position: () =>
        this.isPhone
          ? false
          : {
              side: "bottom",
              align: "start",
              sideOffset: (el) => parseFloat(getComputedStyle(el).getPropertyValue("--_popup-offset")) || 6,
              collisionPadding: 8,
              flip: true,
              shift: true,
            },
      closeOnEscape: true,
      closeOnOutsideClick: true,
      closeOnFocusOut: () => !this.isPhone,
      onRequestClose: () => {
        this.query = "";
        this.activeIndex = -1;
        this.setOpen(false);
      },
      onOpen: () => {
        if (this.focusOnOpen) {
          this.focusOnOpen = false;
          this.focusInsidePopover();
        }
      },
      onClose: () => {
        this.query = "";
      },
    });
  }

  get isOpen(): boolean {
    return this.openState;
  }

  get isMounted(): boolean {
    return this.openState || this.popup.isMounted;
  }

  get floating(): HTMLElement | null {
    return this.host.renderRoot?.querySelector<HTMLElement>(".popover") ?? null;
  }

  get listEl(): HTMLElement | null {
    return this.host.renderRoot?.querySelector<HTMLElement>(".popup-list") ?? null;
  }

  get finderInput(): HTMLInputElement | null {
    return this.host.renderRoot?.querySelector<HTMLInputElement>(".finder-input") ?? null;
  }

  get effectiveThreshold(): number {
    const t = this.options.getThreshold?.();
    return t !== undefined && Number.isFinite(t) && t >= 0 ? t : DEFAULT_THRESHOLD;
  }

  get hasFinder(): boolean {
    return this.options.getItems().length >= this.effectiveThreshold;
  }

  private setOpen(next: boolean) {
    if (this.openState === next) return;
    this.openState = next;
    this.options.onOpenChange?.(next);
    this.host.requestUpdate();
  }

  /** Syncs an externally reflected `open` property (such as on `BlazerSelect`) inside `willUpdate`. */
  syncExternalOpen(next: boolean, changed: boolean): boolean {
    if (changed) {
      if (next && this.options.isStill()) {
        this.openState = false;
        this.query = "";
        this.activeIndex = -1;
        return false;
      }
      this.openState = next;
      if (next) {
        this.query = "";
        this.activeIndex = this.initialActiveIndex(this.options.getItems());
      } else {
        this.query = "";
        this.activeIndex = -1;
      }
    } else if (this.openState && this.activeIndex < 0 && !this.query) {
      this.activeIndex = this.initialActiveIndex(this.options.getItems());
    }
    return this.openState;
  }

  /** Marks popup geometry stale after light-DOM mutations while open. */
  notifyItemsChanged() {
    if (this.openState) this.dirtyPosition = true;
  }

  hostConnected() {
    if (typeof matchMedia === "function") {
      this.phoneQuery = matchMedia(PHONE_MEDIA);
      this.isPhone = this.phoneQuery.matches;
      this.phoneQuery.addEventListener("change", this.onPhoneChange);
    }
  }

  hostDisconnected() {
    this.phoneQuery?.removeEventListener("change", this.onPhoneChange);
    this.phoneQuery = null;
    clearTimeout(this.typeaheadTimer);
    this.focusOnOpen = false;
  }

  hostUpdated() {
    const itemsKey = this.options
      .getItems()
      .map((i) => `${i.value}\0${i.label}\0${i.count ?? ""}`)
      .join("\n");
    if (
      this.openState &&
      (this.dirtyPosition || this.query !== this.lastQuery || this.isPhone !== this.lastPhone || itemsKey !== this.lastItemsKey)
    ) {
      this.dirtyPosition = false;
      this.popup.reposition();
    }
    this.lastItemsKey = itemsKey;
    this.lastQuery = this.query;
    this.lastPhone = this.isPhone;
  }

  /** Opens the option list or bottom sheet. */
  show() {
    if (this.openState || this.options.isStill()) return;
    this.focusOnOpen = true;
    this.query = "";
    this.activeIndex = this.initialActiveIndex(this.options.getItems());
    this.popup.show();
    this.setOpen(true);
  }

  /** Closes the option list or bottom sheet. */
  close(returnFocus = false) {
    if (!this.openState) return;
    this.focusOnOpen = false;
    this.query = "";
    this.activeIndex = -1;
    this.setOpen(false);
    this.popup.close({ returnFocus });
  }

  onTriggerClick = () => {
    if (this.options.isStill()) return;
    if (this.openState) this.close(true);
    else this.show();
  };

  onTriggerKeyDown = (event: KeyboardEvent) => {
    if (event.isComposing || this.options.isStill()) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp" || event.key === "Enter" || event.key === " ") {
      if (!this.openState) {
        event.preventDefault();
        this.show();
      }
    }
  };

  filteredItems(all: SelectOptionItem[]): IndexedItem[] {
    const q = this.query.trim().toLowerCase();
    const indexed = all.map((item, index) => ({ item, index }));
    if (!q || all.length < this.effectiveThreshold) return indexed;
    return indexed.filter(
      ({ item }) =>
        item.label.toLowerCase().includes(q) ||
        (item.description ?? "").toLowerCase().includes(q) ||
        (item.group ?? "").toLowerCase().includes(q),
    );
  }

  private firstEnabled(list: IndexedItem[]): number {
    return list.findIndex(({ item }) => !item.disabled);
  }

  private lastEnabled(list: IndexedItem[]): number {
    for (let i = list.length - 1; i >= 0; i--) {
      if (!list[i]!.item.disabled) return i;
    }
    return -1;
  }

  private initialActiveIndex(all: SelectOptionItem[]): number {
    if (!all.length) return -1;
    const current = this.options.getValue();
    const selected = current !== undefined && current !== "" ? all.findIndex((item) => !item.disabled && item.value === current) : -1;
    if (selected >= 0) return selected;
    return all.findIndex((item) => !item.disabled);
  }

  private onPhoneChange = (event: MediaQueryListEvent) => {
    this.isPhone = event.matches;
    this.host.requestUpdate();
  };

  /** Focuses the finder or list as the popup opens, before a next key can reach the trigger (crux#781). */
  private focusInsidePopover() {
    const target = this.hasFinder ? this.finderInput : this.listEl;
    target?.focus({ preventScroll: true });
    // The list's height settles with the frame.
    requestAnimationFrame(() => {
      if (this.openState) this.scrollActiveIntoView();
    });
  }

  private scrollActiveIntoView() {
    const active = this.listEl?.querySelector<HTMLElement>(".option.is-active");
    active?.scrollIntoView({ block: "nearest" });
  }

  private moveActive(delta: number) {
    const list = this.filteredItems(this.options.getItems());
    if (!list.length) return;
    let idx = this.activeIndex;
    if (idx < 0 || idx >= list.length) {
      this.activeIndex = delta > 0 ? this.firstEnabled(list) : this.lastEnabled(list);
    } else {
      for (let step = 0; step < list.length; step++) {
        idx = (idx + delta + list.length) % list.length;
        if (!list[idx]!.item.disabled) {
          this.activeIndex = idx;
          break;
        }
      }
    }
    this.host.requestUpdate();
    void this.host.updateComplete.then(() => this.scrollActiveIntoView());
  }

  private jumpByChar(ch: string) {
    clearTimeout(this.typeaheadTimer);
    const lower = ch.toLowerCase();
    const list = this.filteredItems(this.options.getItems());
    if (!list.length) return;

    const repeatedSingle = this.typeahead.length > 0 && [...this.typeahead].every((c) => c === lower);
    this.typeahead = repeatedSingle ? lower : this.typeahead + lower;
    this.typeaheadTimer = window.setTimeout(() => {
      this.typeahead = "";
    }, 600);

    const start = repeatedSingle || this.typeahead.length === 1 ? Math.max(0, this.activeIndex + 1) : 0;
    for (let offset = 0; offset < list.length; offset++) {
      const idx = (start + offset) % list.length;
      const { item } = list[idx]!;
      if (!item.disabled && item.label.toLowerCase().startsWith(this.typeahead)) {
        this.activeIndex = idx;
        this.host.requestUpdate();
        void this.host.updateComplete.then(() => this.scrollActiveIntoView());
        return;
      }
    }
  }

  chooseEntry(entry: IndexedItem) {
    if (entry.item.disabled || this.options.isStill()) return;
    this.close(true);
    this.options.onSelect(entry.item, entry.index);
  }

  clearQuery = () => {
    this.finderInput?.focus({ preventScroll: true });
    this.query = "";
    this.activeIndex = this.initialActiveIndex(this.options.getItems());
    this.host.requestUpdate();
    void this.host.updateComplete.then(() => {
      this.finderInput?.focus({ preventScroll: true });
      this.scrollActiveIntoView();
    });
  };

  onPopoverKeyDown = (event: KeyboardEvent) => {
    if (event.isComposing) return;
    if (event.key === "Escape" && this.hasFinder && this.query.length > 0) {
      event.preventDefault();
      event.stopPropagation();
      this.clearQuery();
    }
  };

  onFinderInput = (event: Event) => {
    this.query = (event.target as HTMLInputElement).value;
    this.activeIndex = this.firstEnabled(this.filteredItems(this.options.getItems()));
    this.host.requestUpdate();
  };

  onFinderKeyDown = (event: KeyboardEvent) => {
    if (event.isComposing) return;
    const list = this.filteredItems(this.options.getItems());
    if (event.key === "ArrowDown") {
      event.preventDefault();
      this.moveActive(1);
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      this.moveActive(-1);
    } else if (event.key === "Home") {
      event.preventDefault();
      this.activeIndex = this.firstEnabled(list);
      this.host.requestUpdate();
      void this.host.updateComplete.then(() => this.scrollActiveIntoView());
    } else if (event.key === "End") {
      event.preventDefault();
      this.activeIndex = this.lastEnabled(list);
      this.host.requestUpdate();
      void this.host.updateComplete.then(() => this.scrollActiveIntoView());
    } else if (event.key === "Enter") {
      event.preventDefault();
      const entry = list[this.activeIndex];
      if (entry && !entry.item.disabled) this.chooseEntry(entry);
    } else if (event.key === "Escape" && this.query.length > 0) {
      event.preventDefault();
      event.stopPropagation();
      this.clearQuery();
    }
  };

  onListKeyDown = (event: KeyboardEvent) => {
    if (event.isComposing) return;
    const list = this.filteredItems(this.options.getItems());
    if (event.key === "ArrowDown") {
      event.preventDefault();
      this.moveActive(1);
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      this.moveActive(-1);
    } else if (event.key === "Home") {
      event.preventDefault();
      this.activeIndex = this.firstEnabled(list);
      this.host.requestUpdate();
      void this.host.updateComplete.then(() => this.scrollActiveIntoView());
    } else if (event.key === "End") {
      event.preventDefault();
      this.activeIndex = this.lastEnabled(list);
      this.host.requestUpdate();
      void this.host.updateComplete.then(() => this.scrollActiveIntoView());
    } else if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      const entry = list[this.activeIndex];
      if (entry && !entry.item.disabled) this.chooseEntry(entry);
    } else if (event.key.length === 1 && !event.ctrlKey && !event.metaKey && !event.altKey) {
      this.jumpByChar(event.key);
    }
  };

  setActiveRow(filteredIndex: number, disabled?: boolean) {
    if (!disabled && this.activeIndex !== filteredIndex) {
      this.activeIndex = filteredIndex;
      this.host.requestUpdate();
    }
  }
}

function renderOptionRow(ctrl: SelectPopupController, entry: IndexedItem, filteredIndex: number, q: string): TemplateResult {
  const { item } = entry;
  const current = ctrl.options.getValue();
  const selected = current !== undefined && current !== "" && item.value === current;
  const active = filteredIndex === ctrl.activeIndex && !item.disabled;
  const hasDesc = Boolean(item.description);
  const count = item.count?.trim() ? item.count : "";
  const cls = [
    "option",
    selected ? "is-selected" : "",
    active ? "is-active" : "",
    hasDesc ? "has-desc" : "",
    item.disabled ? "is-disabled" : "",
  ]
    .filter(Boolean)
    .join(" ");
  return html`<div
    id=${`opt-${filteredIndex}`}
    class=${cls}
    role="option"
    aria-selected=${selected ? "true" : "false"}
    aria-disabled=${item.disabled ? "true" : nothing}
    @click=${() => ctrl.chooseEntry(entry)}
    @mousemove=${() => ctrl.setActiveRow(filteredIndex, item.disabled)}
  >
    <span class="option-main">
      ${item.icon && ctrl.options.renderIcon ? ctrl.options.renderIcon(item.icon, "option-icon") : nothing}
      <span class="option-copy">
        <span class="option-title">
          <span class="option-text">${highlight(item.label, q)}</span>
          ${count ? html`<span class="option-count">${count}</span>` : nothing}
        </span>
        ${hasDesc ? html`<span class="option-desc">${highlight(item.description!, q)}</span>` : nothing}
      </span>
    </span>
    ${CHECK}
  </div>`;
}

function renderOptionList(ctrl: SelectPopupController, list: IndexedItem[], q: string): unknown {
  if (!list.length) {
    const trimmed = ctrl.query.trim();
    return html`<div class="empty" role="status">
      <span>${trimmed ? `No matches for “${trimmed}”` : "No options"}</span>
      ${trimmed ? html`<button class="empty-clear" type="button" @click=${ctrl.clearQuery}>Clear search</button>` : nothing}
    </div>`;
  }

  const blocks: TemplateResult[] = [];
  let currentGroup: string | null = null;
  let groupItems: { entry: IndexedItem; filteredIndex: number }[] = [];
  let groupIndex = 0;

  const flushGroup = () => {
    if (!groupItems.length) return;
    if (currentGroup) {
      const gIdx = groupIndex++;
      const hasDivider = gIdx > 0;
      blocks.push(html`<div class=${hasDivider ? "group has-divider" : "group"} role="group" aria-labelledby=${`group-${gIdx}`}>
        <div class="group-head" id=${`group-${gIdx}`} role="presentation">${highlight(currentGroup, q)}</div>
        ${groupItems.map(({ entry, filteredIndex }) => renderOptionRow(ctrl, entry, filteredIndex, q))}
      </div>`);
    } else {
      for (const { entry, filteredIndex } of groupItems) {
        blocks.push(renderOptionRow(ctrl, entry, filteredIndex, q));
      }
    }
    groupItems = [];
  };

  list.forEach((entry, filteredIndex) => {
    const group = entry.item.group ?? "";
    if (group !== currentGroup) {
      flushGroup();
      currentGroup = group;
    }
    groupItems.push({ entry, filteredIndex });
  });
  flushGroup();
  return blocks;
}

/** Renders the shared adaptive popover/bottom-sheet listbox when `ctrl.isMounted` is true. */
export function renderSelectPopup(ctrl: SelectPopupController): unknown {
  if (!ctrl.isMounted) return nothing;
  const all = ctrl.options.getItems();
  const named = ctrl.options.getLabel();
  const finder = all.length >= ctrl.effectiveThreshold;
  const filtered = ctrl.filteredItems(all);
  const q = ctrl.query.trim();
  const activeId = ctrl.isOpen && ctrl.activeIndex >= 0 && ctrl.activeIndex < filtered.length ? `opt-${ctrl.activeIndex}` : nothing;
  const countText = q ? `${filtered.length} of ${all.length}` : `${all.length}`;

  return html`<div
    part="popover"
    class=${finder ? "popover has-finder" : "popover"}
    popover="manual"
    role=${ctrl.isPhone ? "dialog" : nothing}
    aria-modal=${ctrl.isPhone ? "true" : nothing}
    aria-label=${ctrl.isPhone ? named : nothing}
    @keydown=${ctrl.onPopoverKeyDown}
  >${ctrl.isPhone
    ? html`<div class="sheet-handle" aria-hidden="true"></div><div class="sheet-head"><h3 class="sheet-title">${named}</h3><button class="sheet-close" type="button" aria-label="Close" @click=${() => ctrl.close(true)}>${CLEAR}</button></div>`
    : nothing}${finder
    ? html`<div class="finder">
        ${SEARCH}
        <input
          class="finder-input"
          type="text"
          role="combobox"
          aria-autocomplete="list"
          aria-expanded="true"
          aria-controls="listbox"
          aria-activedescendant=${activeId}
          aria-label=${`Filter ${named}`}
          placeholder="Type to find..."
          autocomplete="off"
          .value=${ctrl.query}
          @input=${ctrl.onFinderInput}
          @keydown=${ctrl.onFinderKeyDown}
        >
        <span class="finder-count">${countText}</span>
        <button class="finder-clear" type="button" aria-label="Clear search" ?hidden=${!ctrl.query.length} @click=${ctrl.clearQuery}>${CLEAR}</button>
      </div>`
    : nothing}<div
    part="listbox"
    id="listbox"
    class="popup-list"
    role="listbox"
    tabindex="-1"
    aria-label=${named}
    aria-activedescendant=${!finder ? activeId : nothing}
    @keydown=${ctrl.onListKeyDown}
  >${renderOptionList(ctrl, filtered, q)}</div></div>`;
}
