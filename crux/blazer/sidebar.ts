// Collapsible navigation sidebar (crux#301): observes semantic light-DOM `<section>`, `<hr>`, `<a href>`, and
// `<button>` rows plus `<template data-icon="NAME">` icons, supports live `header`, `footer`, `bar`, and per-row
// `data-end-slot` projections, collapses smoothly to 0px on desktop with `localStorage` persistence under
// `storage-key`, and promotes the single rail container to a `popover="manual"` modal drawer at `<= 700px`.

import { html, LitElement, nothing, type PropertyValues, type TemplateResult, unsafeCSS } from "lit";
import { guard } from "lit/directives/guard.js";
import { safeHref } from "./action.ts";
import { checkName, defineElement, DEV } from "./dev.ts";
import "./icon-button.ts";
import { PopupController } from "./popup.ts";
import css from "./sidebar.css";
import { takeOver } from "./taken.ts";

const NARROW_MEDIA = "(max-width: 700px)";
const DOT_TONES = new Set(["neutral", "accent", "good", "warn", "bad", "robot", "muted"]);
const ACTION_TONES = new Set(["neutral", "accent", "good", "warn", "bad", "robot"]);
const COUNT_TONES = new Set(["quiet", "accent", "bad", "pill"]);

const HIDE_ICON = html`<svg slot="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="2"></rect><path d="M9 4v16"></path><path d="M16 9l-3 3 3 3"></path></svg>`;
const SHOW_ICON = html`<svg slot="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="2"></rect><path d="M9 4v16"></path><path d="M13 9l3 3-3 3"></path></svg>`;

export type SidebarDotTone = "neutral" | "accent" | "good" | "warn" | "bad" | "robot" | "muted";
export type SidebarActionTone = "neutral" | "accent" | "good" | "warn" | "bad" | "robot";
export type SidebarCountTone = "quiet" | "accent" | "bad" | "pill";
export type SidebarAttention = "unread" | "alarm";

export interface SidebarToggleDetail {
  collapsed: boolean;
  open: boolean;
}

interface ParsedAction {
  href: string | null;
  label: string;
  icon: string;
  tone: SidebarActionTone;
  active: boolean;
  current: string | null;
}

interface ParsedRow {
  kind: "row";
  source: HTMLAnchorElement | HTMLButtonElement;
  isLink: boolean;
  href: string | null;
  target: string | null;
  rel: string | null;
  title: string | null;
  ariaLabel: string | null;
  label: string;
  current: string | null;
  icon: string;
  dot: SidebarDotTone | null;
  dotTitle: string | null;
  child: boolean;
  unread: boolean;
  disabled: boolean;
  count: string | null;
  countTone: SidebarCountTone;
  endSlot: string | null;
  action: ParsedAction | null;
}

interface ParsedDivider {
  kind: "divider";
}

interface ParsedFooterSlot {
  kind: "footer-slot";
}

type ParsedItem = ParsedRow | ParsedDivider | ParsedFooterSlot;

interface ParsedSection {
  label: string | null;
  items: ParsedItem[];
}

interface ParsedTree {
  sections: ParsedSection[];
  hasScrollingActions: boolean;
  footerSection: ParsedItem[] | null;
  hasSlottedFooter: boolean;
}

function truthyAttr(el: Element, name: string): boolean {
  return el.hasAttribute(name) && el.getAttribute(name) !== "false";
}

function readRow(el: HTMLAnchorElement | HTMLButtonElement): ParsedRow {
  const rawHref = el instanceof HTMLAnchorElement ? el.getAttribute("href") : null;
  const href = safeHref(rawHref);
  const isLink = href !== null;
  const rawCurrent = el.getAttribute("aria-current");
  const current = rawCurrent && rawCurrent !== "false" ? rawCurrent : null;
  const rawDot = el.getAttribute("data-dot") ?? "";
  const dot = DOT_TONES.has(rawDot) ? (rawDot as SidebarDotTone) : null;
  const rawCountTone = el.getAttribute("data-count-tone") ?? "";
  const countTone = COUNT_TONES.has(rawCountTone) ? (rawCountTone as SidebarCountTone) : "quiet";
  const count = el.getAttribute("data-count");
  const endSlot = el.getAttribute("data-end-slot")?.trim() || null;

  const rawActionHref = el.getAttribute("data-action-href");
  const actionHref = safeHref(rawActionHref);
  const actionLabel = el.getAttribute("data-action-label") ?? "";
  const actionIcon = el.getAttribute("data-action-icon") ?? "";
  const rawActionTone = el.getAttribute("data-action-tone") ?? "";
  const actionTone = ACTION_TONES.has(rawActionTone) ? (rawActionTone as SidebarActionTone) : "neutral";
  const rawActionCurrent = el.getAttribute("data-action-current");
  const actionCurrent =
    rawActionCurrent !== null && rawActionCurrent !== "false" ? rawActionCurrent || "page" : null;
  const hasAction =
    rawActionHref !== null || Boolean(actionLabel.trim()) || Boolean(actionIcon.trim()) || actionCurrent !== null;

  return {
    kind: "row",
    source: el,
    isLink,
    href,
    target: isLink ? el.getAttribute("target") : null,
    rel: isLink ? el.getAttribute("rel") : null,
    title: el.getAttribute("title"),
    ariaLabel: el.getAttribute("aria-label"),
    label: (el.textContent ?? "").trim(),
    current,
    icon: el.getAttribute("data-icon") ?? "",
    dot,
    dotTitle: el.getAttribute("data-dot-title"),
    child: truthyAttr(el, "data-child"),
    unread: truthyAttr(el, "data-unread"),
    disabled: !isLink && (el as HTMLButtonElement).disabled,
    count: count && count.length > 0 ? count : null,
    countTone,
    endSlot,
    action: hasAction
      ? {
          href: actionHref,
          label: actionLabel,
          icon: actionIcon,
          tone: actionTone,
          active: truthyAttr(el, "data-action-active"),
          current: actionCurrent,
        }
      : null,
  };
}

function readItems(container: Element, allowFooterSlot: boolean): ParsedItem[] {
  const items: ParsedItem[] = [];
  for (const child of container.children) {
    if ((child as HTMLElement).hidden || child.hasAttribute("slot")) continue;
    if (allowFooterSlot && child.getAttribute("data-slot") === "footer") {
      items.push({ kind: "footer-slot" });
    } else if (child instanceof HTMLHRElement) {
      items.push({ kind: "divider" });
    } else if (child instanceof HTMLAnchorElement || child instanceof HTMLButtonElement) {
      items.push(readRow(child));
    }
  }
  return items;
}

const OBSERVED_ATTRS = [
  "href",
  "target",
  "rel",
  "disabled",
  "hidden",
  "title",
  "aria-current",
  "aria-label",
  "label",
  "slot",
  "data-footer",
  "data-slot",
  "data-icon",
  "data-dot",
  "data-dot-title",
  "data-child",
  "data-unread",
  "data-count",
  "data-count-tone",
  "data-end-slot",
  "data-action-href",
  "data-action-label",
  "data-action-icon",
  "data-action-tone",
  "data-action-active",
  "data-action-current",
];

export class BlazerSidebar extends LitElement {
  static override properties = {
    collapsed: { type: Boolean, reflect: true },
    open: { type: Boolean, reflect: true },
    noReveal: { type: Boolean, reflect: true, attribute: "no-reveal" },
    storageKey: { attribute: "storage-key" },
    attention: { reflect: true },
    state: { reflect: true },
    isNarrow: { state: true },
    domVersion: { state: true },
  };

  static override styles = unsafeCSS(css);

  /** Whether the desktop rail is collapsed to 0px. */
  declare collapsed: boolean;
  /** Whether the narrow-screen modal drawer is open. */
  declare open: boolean;
  /** Suppresses the built-in desktop **Show sidebar** reveal button when collapsed. */
  declare noReveal: boolean;
  /** `localStorage` key used to persist desktop `collapsed` state. */
  declare storageKey: string | null;
  /** Attention indicator dot on **Show sidebar** (`"unread"` or `"alarm"`). */
  declare attention: SidebarAttention | null;
  /** Visual state drawn for gallery display (`"hover"`, `"focus"`, or `"pressed"`). */
  declare state: "hover" | "focus" | "pressed" | null;
  declare private isNarrow: boolean;
  declare private domVersion: number;

  private narrowQuery: MediaQueryList | null = null;
  private syncedStorageKey: string | null = null;
  private lastActiveKey: string | null = null;
  private focusOnDrawerOpen = false;
  private readonly endSlots = new Map<string, HTMLSlotElement>();

  private readonly watched = new MutationObserver(() => {
    this.domVersion++;
    this.requestUpdate();
  });

  private readonly popup = new PopupController(this, {
    isOpen: () => this.isNarrow && this.open,
    content: () => this.railEl,
    trigger: () => this.barToggleEl,
    returnFocusTo: () => this.barToggleEl,
    modal: true,
    position: false,
    closeOnEscape: true,
    closeOnOutsideClick: true,
    onRequestClose: () => {
      if (this.open) {
        this.open = false;
        this.emitToggle();
      }
    },
    onOpen: () => {
      this.scrollActiveIntoView();
      if (this.focusOnDrawerOpen) {
        this.focusOnDrawerOpen = false;
        // At once, before a next key can reach the page behind the drawer (crux#848).
        const active = this.renderRoot.querySelector<HTMLElement>(
          '.rail [aria-current]:not([aria-current="false"])',
        );
        const target = active ?? this.hideToggleEl;
        target?.focus({ preventScroll: true });
      }
    },
  });

  constructor() {
    super();
    this.collapsed = false;
    this.open = false;
    this.noReveal = false;
    this.storageKey = null;
    this.attention = null;
    this.state = null;
    this.isNarrow = typeof matchMedia === "function" ? matchMedia(NARROW_MEDIA).matches : false;
    this.domVersion = 0;
  }

  private get railEl(): HTMLElement | null {
    return this.renderRoot?.querySelector<HTMLElement>(".rail") ?? null;
  }

  private get hideToggleEl(): HTMLElement | null {
    return this.renderRoot?.querySelector<HTMLElement>(".hide-toggle") ?? null;
  }

  private get revealToggleEl(): HTMLElement | null {
    return this.renderRoot?.querySelector<HTMLElement>('[part="reveal"]') ?? null;
  }

  private get barToggleEl(): HTMLElement | null {
    return this.renderRoot?.querySelector<HTMLElement>(".bar-toggle") ?? null;
  }

  override connectedCallback() {
    super.connectedCallback();
    if (typeof matchMedia === "function") {
      this.narrowQuery = matchMedia(NARROW_MEDIA);
      this.isNarrow = this.narrowQuery.matches;
      this.narrowQuery.addEventListener("change", this.onNarrowChange);
    }
    this.syncFromStorage();
    this.watched.observe(this, {
      childList: true,
      subtree: true,
      characterData: true,
      attributes: true,
      attributeFilter: OBSERVED_ATTRS,
    });
  }

  override disconnectedCallback() {
    super.disconnectedCallback();
    this.watched.disconnect();
    this.narrowQuery?.removeEventListener("change", this.onNarrowChange);
    this.narrowQuery = null;
  }

  protected override createRenderRoot() {
    takeOver(this);
    return super.createRenderRoot();
  }

  protected override firstUpdated() {
    if (DEV) {
      checkName(this, "give it an `aria-label`", () => Boolean(this.getAttribute("aria-label")?.trim()));
    }
    this.lastActiveKey = this.currentActiveKey();
  }

  protected override willUpdate(changed: PropertyValues) {
    super.willUpdate(changed);
    if (changed.has("storageKey") && this.storageKey && this.storageKey !== this.syncedStorageKey) {
      this.syncFromStorage();
    } else if (changed.has("collapsed") && this.storageKey && this.syncedStorageKey === this.storageKey) {
      this.persistCollapsed();
    }
    if (changed.get("isNarrow") === true && !this.isNarrow && this.open) {
      this.open = false;
    }
  }

  protected override updated(changed: PropertyValues) {
    super.updated(changed);
    const activeKey = this.currentActiveKey();
    if (activeKey !== this.lastActiveKey) {
      this.lastActiveKey = activeKey;
      if (activeKey && (!this.isNarrow || this.open) && !this.collapsed) {
        this.scrollActiveIntoView();
      }
    }
    if (changed.has("isNarrow") && !this.isNarrow && this.popup.isOpen) {
      this.popup.close({ returnFocus: false });
    }
  }

  private syncNarrow(): boolean {
    const matches = this.narrowQuery ? this.narrowQuery.matches : this.isNarrow;
    if (matches !== this.isNarrow) {
      this.isNarrow = matches;
      const rail = this.railEl;
      if (rail) {
        if (matches) rail.setAttribute("popover", "manual");
        else rail.removeAttribute("popover");
      }
    }
    return this.isNarrow;
  }

  /** Expands the desktop sidebar or opens the narrow-screen modal drawer. */
  show() {
    if (this.syncNarrow()) {
      if (this.open) return;
      this.focusOnDrawerOpen = true;
      this.open = true;
      this.popup.show();
      this.emitToggle();
      return;
    }
    if (!this.collapsed) return;
    this.collapsed = false;
    this.persistCollapsed();
    this.emitToggle();
  }

  /** Collapses the desktop sidebar or closes the narrow-screen modal drawer. */
  hide() {
    if (this.syncNarrow()) {
      if (!this.open) return;
      this.focusOnDrawerOpen = false;
      this.open = false;
      this.popup.close({ returnFocus: true });
      this.emitToggle();
      return;
    }
    if (this.collapsed) return;
    this.collapsed = true;
    this.persistCollapsed();
    this.emitToggle();
  }

  /** Toggles the sidebar open/visible state for the current viewport mode. */
  toggle() {
    if (this.syncNarrow()) {
      if (this.open) this.hide();
      else this.show();
    } else if (this.collapsed) {
      this.show();
    } else {
      this.hide();
    }
  }

  /** Scrolls the active row (`aria-current`) into view inside the scrolling navigation area. */
  scrollActiveIntoView() {
    const active = this.renderRoot?.querySelector<HTMLElement>(
      '.rail [aria-current]:not([aria-current="false"])',
    );
    if (!active) return;
    const scroller = this.renderRoot?.querySelector<HTMLElement>(".nav");
    if (scroller && scroller.contains(active) && scroller.scrollHeight > scroller.clientHeight) {
      const aRect = active.getBoundingClientRect();
      const sRect = scroller.getBoundingClientRect();
      if (aRect.height > 0 && sRect.height > 0) {
        if (aRect.top < sRect.top) {
          scroller.scrollTop += aRect.top - sRect.top;
        } else if (aRect.bottom > sRect.bottom) {
          scroller.scrollTop += aRect.bottom - sRect.bottom;
        }
        return;
      }
    }
    active.scrollIntoView({ block: "nearest", inline: "nearest" });
  }

  private emitToggle() {
    const detail: SidebarToggleDetail = { collapsed: this.collapsed, open: this.open };
    this.dispatchEvent(new CustomEvent("toggle", { detail, bubbles: true, composed: true }));
  }

  private syncFromStorage() {
    const key = this.storageKey;
    if (!key) return;
    this.syncedStorageKey = key;
    try {
      const stored = localStorage.getItem(key);
      if (stored === "true" || stored === "1") {
        this.collapsed = true;
      } else if (stored === "false" || stored === "0") {
        this.collapsed = false;
      }
    } catch {
      // Ignore unavailable storage (e.g. sandboxed frames or private browsing).
    }
  }

  private persistCollapsed() {
    const key = this.storageKey;
    if (!key) return;
    try {
      localStorage.setItem(key, String(this.collapsed));
    } catch {
      // Ignore unavailable storage.
    }
  }

  private onNarrowChange = (event: MediaQueryListEvent) => {
    const wasNarrow = this.isNarrow;
    this.isNarrow = event.matches;
    if (wasNarrow && !this.isNarrow) {
      const rail = this.railEl;
      if (rail?.matches(":popover-open")) {
        try {
          rail.hidePopover();
        } catch {
          // Ignore if popover cannot hide mid-teardown.
        }
      }
      if (rail) rail.removeAttribute("popover");
      const wasOpen = this.open;
      this.open = false;
      this.focusOnDrawerOpen = false;
      this.popup.close({ returnFocus: false });
      if (wasOpen) this.emitToggle();
    }
    this.requestUpdate();
  };

  private onHideButtonClick = () => {
    if (this.isNarrow) {
      this.hide();
      return;
    }
    const hadFocus = Boolean(this.railEl && this.shadowRoot?.activeElement);
    this.hide();
    if (hadFocus && !this.noReveal) {
      void this.updateComplete.then(() => {
        this.revealToggleEl?.focus({ preventScroll: true });
      });
    }
  };

  private onRevealButtonClick = () => {
    const hadFocus = Boolean(this.shadowRoot?.activeElement);
    this.show();
    if (hadFocus) {
      void this.updateComplete.then(() => {
        this.hideToggleEl?.focus({ preventScroll: true });
      });
    }
  };

  private onBarToggleClick = () => {
    this.toggle();
  };

  private parseTree(): ParsedTree {
    const sections: ParsedSection[] = [];
    let loose: ParsedItem[] = [];
    let footerSection: ParsedItem[] | null = null;
    let hasSlottedFooter = false;

    const flushLoose = () => {
      if (loose.length) {
        sections.push({ label: null, items: loose });
        loose = [];
      }
    };

    for (const child of this.children) {
      if (child.getAttribute("slot") === "footer") {
        hasSlottedFooter = true;
      }
      if ((child as HTMLElement).hidden || child.hasAttribute("slot")) continue;
      if (child instanceof HTMLTemplateElement) continue;

      if (child.localName === "section") {
        if (child.hasAttribute("data-footer")) {
          if (footerSection === null) {
            footerSection = readItems(child, true);
          }
          continue;
        }
        flushLoose();
        const items = readItems(child, false);
        if (items.length) {
          const label = child.getAttribute("aria-label") || child.getAttribute("label");
          sections.push({ label: label?.trim() || null, items });
        }
      } else if (child instanceof HTMLHRElement) {
        loose.push({ kind: "divider" });
      } else if (child instanceof HTMLAnchorElement || child instanceof HTMLButtonElement) {
        loose.push(readRow(child));
      }
    }
    flushLoose();

    const hasScrollingActions = sections.some((section) =>
      section.items.some((item) => item.kind === "row" && item.action !== null),
    );

    return { sections, hasScrollingActions, footerSection, hasSlottedFooter };
  }

  private currentActiveKey(): string | null {
    const all = this.querySelectorAll('a[aria-current], button[aria-current], [data-action-current]');
    for (const el of all) {
      if (el.closest("[slot]")) continue;
      const cur = el.getAttribute("aria-current");
      if (cur && cur !== "false") {
        return `row:${safeHref(el.getAttribute("href")) ?? ""}:${(el.textContent ?? "").trim()}`;
      }
      const actCur = el.getAttribute("data-action-current");
      if (actCur !== null && actCur !== "false") {
        return `act:${safeHref(el.getAttribute("data-action-href")) ?? ""}:${el.getAttribute("data-action-label") ?? ""}`;
      }
    }
    return null;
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

  private renderClonedIcon(name: string, cls: string): unknown {
    return guard([name, this.domVersion], () => {
      const tmpl = this.findIconTemplate(name);
      if (!tmpl) return nothing;
      return html`<span class=${cls} aria-hidden="true">${tmpl.content.cloneNode(true)}</span>`;
    });
  }

  private endSlotElement(name: string): HTMLSlotElement {
    let slot = this.endSlots.get(name);
    if (!slot) {
      slot = document.createElement("slot");
      slot.name = name;
      this.endSlots.set(name, slot);
    }
    return slot;
  }

  private handleRowClick(row: ParsedRow, event: MouseEvent) {
    if (row.disabled) {
      event.preventDefault();
      return;
    }
    if (!row.isLink && row.source instanceof HTMLButtonElement) {
      row.source.click();
    }
    if (this.isNarrow && this.open) {
      this.open = false;
      this.focusOnDrawerOpen = false;
      this.popup.close({ returnFocus: false });
      this.emitToggle();
    }
  }

  private handleActionClick = () => {
    if (this.isNarrow && this.open) {
      this.open = false;
      this.focusOnDrawerOpen = false;
      this.popup.close({ returnFocus: false });
      this.emitToggle();
    }
  };

  private renderRow(row: ParsedRow, isStateTarget: boolean): TemplateResult {
    const wrapCls = [
      "row-wrap",
      row.current ? "is-current" : "",
      row.unread ? "is-unread" : "",
      row.action ? "has-action" : "",
      row.endSlot ? "has-end-slot" : "",
      isStateTarget ? "is-state-target" : "",
    ]
      .filter(Boolean)
      .join(" ");

    const leading = row.icon
      ? this.renderClonedIcon(row.icon, "row-icon")
      : row.dot
        ? html`<span class="row-dot-box" aria-hidden="true"><span class="row-dot" data-tone=${row.dot} title=${row.dotTitle || nothing}></span></span>`
        : nothing;

    const count =
      row.count !== null ? html`<span class="row-count" data-tone=${row.countTone}>${row.count}</span>` : nothing;

    const end = row.endSlot ? html`<span class="row-end">${this.endSlotElement(row.endSlot)}</span>` : nothing;

    const content = html`${leading}<span class="row-label">${row.label}</span>${count}${end}`;

    const control = row.isLink
      ? html`<a
          class="row control"
          href=${row.href ?? "#"}
          target=${row.target ?? nothing}
          rel=${row.rel ?? nothing}
          title=${row.title ?? nothing}
          aria-label=${row.ariaLabel ?? nothing}
          aria-current=${row.current ?? nothing}
          data-child=${row.child ? "" : nothing}
          @click=${(e: MouseEvent) => this.handleRowClick(row, e)}
        >${content}</a>`
      : html`<button
          class="row control"
          type="button"
          ?disabled=${row.disabled}
          title=${row.title ?? nothing}
          aria-label=${row.ariaLabel ?? nothing}
          aria-current=${row.current ?? nothing}
          data-child=${row.child ? "" : nothing}
          @click=${(e: MouseEvent) => this.handleRowClick(row, e)}
        >${content}</button>`;

    const action = row.action ? this.renderRowAction(row.action) : nothing;

    return html`<div class=${wrapCls}>${control}${action}</div>`;
  }

  private renderRowAction(action: ParsedAction): TemplateResult {
    const cls = [
      "row-action",
      action.active ? "is-active" : "",
      action.current ? "is-current" : "",
    ]
      .filter(Boolean)
      .join(" ");
    const icon = action.icon ? this.renderClonedIcon(action.icon, "row-action-icon") : nothing;
    if (action.href !== null) {
      return html`<a
        class=${cls}
        href=${action.href}
        aria-label=${action.label || nothing}
        title=${action.label || nothing}
        data-tone=${action.tone}
        aria-current=${action.current ?? nothing}
        @click=${this.handleActionClick}
      >${icon}</a>`;
    }
    return html`<button
      type="button"
      class=${cls}
      aria-label=${action.label || nothing}
      title=${action.label || nothing}
      data-tone=${action.tone}
      aria-current=${action.current ?? nothing}
      @click=${this.handleActionClick}
    >${icon}</button>`;
  }

  private renderItems(items: ParsedItem[], stateTargetRow: ParsedRow | null): TemplateResult[] {
    return items.map((item) => {
      if (item.kind === "divider") return html`<hr class="divider">`;
      if (item.kind === "footer-slot") return html`<slot name="footer"></slot>`;
      return this.renderRow(item, item === stateTargetRow);
    });
  }

  override render() {
    const parsed = this.parseTree();
    const ariaLabel = this.getAttribute("aria-label")?.trim() || nothing;
    const isCollapsedDesktop = this.collapsed && !this.isNarrow;
    const isDrawer = this.isNarrow || this.popup.isMounted;
    const drawerOpen = this.isNarrow && this.open;
    const showReveal = isCollapsedDesktop && !this.noReveal;

    // In gallery state previews (`hover`, `focus`, `pressed`), highlight the first non-current row.
    let stateTargetRow: ParsedRow | null = null;
    if (this.state) {
      outer: for (const sec of parsed.sections) {
        for (const item of sec.items) {
          if (item.kind === "row" && !item.current && !item.disabled) {
            stateTargetRow = item;
            break outer;
          }
        }
      }
      if (!stateTargetRow && parsed.footerSection) {
        for (const item of parsed.footerSection) {
          if (item.kind === "row" && !item.current && !item.disabled) {
            stateTargetRow = item;
            break;
          }
        }
      }
    }

    const hasFooterSlotMarker = parsed.footerSection?.some((item) => item.kind === "footer-slot") ?? false;
    const hasFooter = (parsed.footerSection !== null && parsed.footerSection.length > 0) || parsed.hasSlottedFooter;

    return html`<div part="bar" class="bar"><div class="bar-toggle-wrap"><blazer-icon-button class="bar-toggle" kind="subtle" label="Show sidebar" aria-expanded=${drawerOpen ? "true" : "false"} @click=${this.onBarToggleClick}>${SHOW_ICON}</blazer-icon-button><span class="attention-dot" aria-hidden="true"></span></div><div class="bar-content"><slot name="bar"></slot></div></div>${showReveal
      ? html`<div class="reveal-wrap"><blazer-icon-button part="reveal" label="Show sidebar" aria-expanded="false" @click=${this.onRevealButtonClick}>${SHOW_ICON}</blazer-icon-button><span class="attention-dot" aria-hidden="true"></span></div>`
      : nothing}<nav part="rail" class="rail" popover=${isDrawer ? "manual" : nothing} role=${isDrawer ? "dialog" : nothing} aria-modal=${isDrawer ? "true" : nothing} aria-label=${ariaLabel} ?inert=${isCollapsedDesktop} aria-hidden=${isCollapsedDesktop ? "true" : nothing}><div class="rail-inner"><div part="header" class="header"><div class="header-slot"><slot name="header"></slot></div><blazer-icon-button part="hide" class="hide-toggle" kind="subtle" label="Hide sidebar" @click=${this.onHideButtonClick}>${HIDE_ICON}</blazer-icon-button></div><div part="nav" class=${parsed.hasScrollingActions ? "nav has-actions" : "nav"}>${parsed.sections.map(
      (sec) =>
        html`<div class="group" role="group" aria-label=${sec.label ?? nothing}>${this.renderItems(sec.items, stateTargetRow)}</div>`,
    )}</div><footer part="footer" class="footer" ?hidden=${!hasFooter}>${parsed.footerSection
      ? html`${this.renderItems(parsed.footerSection, stateTargetRow)}${!hasFooterSlotMarker && parsed.hasSlottedFooter ? html`<slot name="footer"></slot>` : nothing}`
      : html`<slot name="footer"></slot>`}</footer></div></nav>`;
  }
}

defineElement("blazer-sidebar", BlazerSidebar);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-sidebar": BlazerSidebar;
  }
}
