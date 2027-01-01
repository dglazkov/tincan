// General Blazer popover element (crux#530): adaptive top-layer popover supporting modal mode (focus trap,
// outside-click & Escape dismissal, focus return, phone bottom sheet at <= 600px) and non-modal mode (anchored on
// both desktop and phone, no focus trap, Escape dismissal, single-open coordination, allowed outside region), while
// keeping persistent layers such as `blazer-snackbar` interactive.
import { html, LitElement, type PropertyValues, unsafeCSS } from "lit";
import { checkName, defineElement, DEV } from "./dev.ts";
import { collectTabbables, isFocusableCandidate } from "./focus-recovery.ts";
import { composedContains, getDeepActiveElement, isInsidePersistentLayer, isTopLayer } from "./layers.ts";
import "./icon-button.ts";
import { PopupController, type PopupDismissReason } from "./popup.ts";
import css from "./popover.css";
import { type Align, type PositionOptions, type Side } from "./position.ts";
import { takeOver } from "./taken.ts";

const PHONE_MEDIA = "(max-width: 600px)";
const POPOVER_REGISTRY_KEY = Symbol.for("blazer.popovers");

const CLOSE_ICON = html`<svg slot="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" aria-hidden="true"><path d="M6 6l12 12M18 6 6 18"></path></svg>`;

export type AllowedOutsideRegion =
  | HTMLElement
  | string
  | Iterable<HTMLElement>
  | ((target: EventTarget, path: EventTarget[]) => boolean)
  | null;

export type PopoverCloseReason = PopupDismissReason | "coordination";

function getOpenRegistry(): Set<BlazerPopover> {
  const g = globalThis as Record<symbol, Set<BlazerPopover> | undefined>;
  return (g[POPOVER_REGISTRY_KEY] ??= new Set<BlazerPopover>());
}

export class BlazerPopover extends LitElement {
  static override styles = unsafeCSS(css);
  static override properties = {
    open: { type: Boolean, reflect: true },
    modal: { type: Boolean, reflect: true },
    label: { type: String },
    anchor: {},
    side: { type: String },
    align: { type: String },
    sideOffset: { type: Number, attribute: "side-offset" },
    alignOffset: { type: Number, attribute: "align-offset" },
    allowOutside: { attribute: "allow-outside" },
    state: { type: String, reflect: true },
    returnFocusTo: { attribute: false },
  };

  /** Whether the popover is currently open. */
  declare open: boolean;
  /** Modal popovers trap focus, lock outside content inert, and become a bottom sheet at `<= 600px`. */
  declare modal: boolean;
  /** Accessible dialog label and phone sheet title. */
  declare label: string;
  /** Anchor element (reference or element id/selector) when positioning without or separate from a trigger slot. */
  declare anchor: HTMLElement | string | null;
  /** Preferred placement side relative to the anchor. */
  declare side: Side;
  /** Preferred cross-axis alignment relative to the anchor. */
  declare align: Align;
  /** Override distance between anchor and popover edge; defaults to `--blazer-popover-offset`. */
  declare sideOffset: number | null;
  /** Cross-axis offset in pixels along the anchor edge. */
  declare alignOffset: number;
  /** Region(s) whose clicks/taps do not dismiss a non-modal popover (element, id/selector, iterable, or predicate). */
  declare allowOutside: AllowedOutsideRegion;
  /** Gallery preview state (`open` or `sheet`); internal/gallery use. */
  declare state: "open" | "sheet" | null;
  /** Explicit focus-return target tried first when the popover closes. */
  declare returnFocusTo: HTMLElement | null;

  private phoneQuery?: MediaQueryList;
  private isPhone = false;
  private openEmitted = false;
  private trapListening = false;

  private readonly popup = new PopupController(this, {
    isOpen: () => this.open,
    content: () => this.surfaceEl,
    anchor: () => this.getAnchorEl(),
    trigger: () => this.getTriggerEl(),
    returnFocusTo: () => this.returnFocusTo,
    position: () => this.positionOptions(),
    modal: () => this.modal,
    closeOnEscape: true,
    closeOnOutsideClick: true,
    closeOnFocusOut: false,
    contains: (target, path) => this.isAllowedOutside(target, path),
    onOpen: () => this.handleOpen(),
    onRequestClose: (reason) => {
      this.open = false;
      this.emitClose(reason);
    },
    onClose: (reason) => {
      this.handleClosed(reason);
    },
  });

  constructor() {
    super();
    this.open = false;
    this.modal = false;
    this.label = "";
    this.anchor = null;
    this.side = "bottom";
    this.align = "center";
    this.sideOffset = null;
    this.alignOffset = 0;
    this.allowOutside = null;
    this.state = null;
    this.returnFocusTo = null;
  }

  private get surfaceEl(): HTMLElement | null {
    return this.shadowRoot?.querySelector<HTMLElement>(".popover") ?? null;
  }

  private get triggerSlot(): HTMLSlotElement | null {
    return this.shadowRoot?.querySelector<HTMLSlotElement>('slot[name="trigger"]') ?? null;
  }

  protected override createRenderRoot() {
    takeOver(this);
    return super.createRenderRoot();
  }

  override connectedCallback() {
    super.connectedCallback();
    if (!this.phoneQuery && typeof window.matchMedia === "function") {
      this.phoneQuery = window.matchMedia(PHONE_MEDIA);
      this.isPhone = this.phoneQuery.matches;
      this.phoneQuery.addEventListener("change", this.onPhoneChange);
    }
  }

  override disconnectedCallback() {
    this.phoneQuery?.removeEventListener("change", this.onPhoneChange);
    this.phoneQuery = undefined;
    this.detachModalTrap();
    getOpenRegistry().delete(this);
    super.disconnectedCallback();
  }

  /** Opens the popover and registers it for single-open coordination. */
  show() {
    if (this.open) return;
    this.open = true;
    this.popup.show();
  }

  /** Closes the popover; pass `false` or `{ returnFocus: false }` to keep focus where it is. */
  close(options?: boolean | { returnFocus?: boolean }) {
    const returnFocus = typeof options === "boolean" ? options : options?.returnFocus;
    if (!this.open && !this.popup.isOpen) return;
    this.open = false;
    this.detachModalTrap();
    getOpenRegistry().delete(this);
    this.popup.close({ reason: "programmatic", returnFocus });
    this.emitClose("programmatic");
  }

  /** Toggles between open and closed states. */
  toggle() {
    if (this.open) {
      this.close();
    } else {
      this.show();
    }
  }

  /** Recomputes anchor positioning while open (useful when slotted content or anchor changes). */
  reposition() {
    this.popup.reposition();
  }

  protected override firstUpdated() {
    if (DEV) {
      checkName(this, "give it a `label` or `aria-label`", () =>
        Boolean(this.label?.trim() || this.getAttribute("aria-label")?.trim()),
      );
    }
  }

  protected override updated(changed: PropertyValues<this>) {
    if (
      this.popup.isOpen &&
      (changed.has("anchor") ||
        changed.has("side") ||
        changed.has("align") ||
        changed.has("sideOffset") ||
        changed.has("alignOffset") ||
        changed.has("modal"))
    ) {
      this.popup.reposition();
      if (this.modal) {
        this.attachModalTrap();
      } else {
        this.detachModalTrap();
      }
    }
  }

  private readonly onPhoneChange = (event: MediaQueryListEvent) => {
    this.isPhone = event.matches;
    if (this.popup.isOpen && this.modal) {
      this.popup.reposition();
    }
  };

  private resolveTarget(ref: HTMLElement | string | null): HTMLElement | null {
    if (!ref) return null;
    if (ref instanceof HTMLElement) return ref;
    const root = this.getRootNode();
    if (root instanceof Document || root instanceof ShadowRoot) {
      const byId = root.getElementById(ref);
      if (byId) return byId;
      if (root instanceof ShadowRoot) {
        const docById = document.getElementById(ref);
        if (docById) return docById;
      }
      try {
        const matched = root.querySelector(ref);
        if (matched instanceof HTMLElement) return matched;
      } catch {
        // Bare IDs such as numeric or spaced strings are handled above; ignore invalid selector syntax.
      }
    }
    return document.getElementById(ref);
  }

  private getTriggerEl(): HTMLElement | null {
    const assigned = this.triggerSlot?.assignedElements({ flatten: true }) ?? [];
    for (const el of assigned) {
      if (el instanceof HTMLElement) return el;
    }
    const slotted = this.querySelector('[slot="trigger"]');
    return slotted instanceof HTMLElement ? slotted : null;
  }

  private getAnchorEl(): HTMLElement | null {
    return this.resolveTarget(this.anchor) ?? this.getTriggerEl();
  }

  private positionOptions(): PositionOptions | false {
    const anchor = this.getAnchorEl();
    if ((this.modal && this.isPhone) || !anchor) {
      return false;
    }
    const rawOffset = getComputedStyle(this).getPropertyValue("--_offset").trim();
    const parsedOffset = Number.parseFloat(rawOffset);
    const defaultOffset = Number.isFinite(parsedOffset) ? parsedOffset : 6;
    return {
      side: this.side,
      align: this.align,
      sideOffset: this.sideOffset ?? defaultOffset,
      alignOffset: this.alignOffset,
      collisionPadding: 8,
    };
  }

  private isAllowedOutside(target: EventTarget, path: EventTarget[]): boolean {
    if (this.modal || !this.allowOutside) return false;
    if (typeof this.allowOutside === "function") {
      return this.allowOutside(target, path);
    }
    const targetNode = target instanceof Node ? target : null;
    if (!targetNode) return false;
    if (this.allowOutside instanceof HTMLElement) {
      return path.includes(this.allowOutside) || composedContains(this.allowOutside, targetNode);
    }
    if (typeof this.allowOutside === "string") {
      return this.matchesStringRegion(this.allowOutside, targetNode, path);
    }
    for (const item of this.allowOutside) {
      if (item instanceof HTMLElement && (path.includes(item) || composedContains(item, targetNode))) {
        return true;
      }
    }
    return false;
  }

  private matchesStringRegion(spec: string, target: Node, path: EventTarget[]): boolean {
    const root = this.getRootNode();
    const scopes: Array<Document | ShadowRoot> =
      root instanceof ShadowRoot ? [root, document] : [document];
    for (const scope of scopes) {
      const byId = scope.getElementById(spec);
      if (byId && (path.includes(byId) || composedContains(byId, target))) {
        return true;
      }
      try {
        for (const el of scope.querySelectorAll(spec)) {
          if (el instanceof HTMLElement && (path.includes(el) || composedContains(el, target))) {
            return true;
          }
        }
      } catch {
        // Ignore invalid selector syntax when `allow-outside` is an unescaped element id.
      }
    }
    return false;
  }

  private isAncestorOfThis(other: BlazerPopover): boolean {
    const otherSurface = other.surfaceEl;
    if (!otherSurface) return false;
    if (composedContains(otherSurface, this)) return true;
    const anchor = this.getAnchorEl();
    return !!anchor && composedContains(otherSurface, anchor);
  }

  private closeSiblings() {
    const registry = getOpenRegistry();
    for (const other of [...registry]) {
      if (other === this) continue;
      if (this.isAncestorOfThis(other)) continue;
      other.closeFromCoordination();
    }
  }

  private closeFromCoordination() {
    if (!this.open && !this.popup.isOpen) return;
    this.open = false;
    this.detachModalTrap();
    getOpenRegistry().delete(this);
    this.emitClose("coordination");
    this.popup.close({ reason: "programmatic", returnFocus: false });
  }

  private handleOpen() {
    this.closeSiblings();
    getOpenRegistry().add(this);
    if (this.modal) {
      this.attachModalTrap();
      this.focusModalEntry();
    }
    this.emitOpen();
  }

  private handleClosed(reason: PopupDismissReason) {
    this.detachModalTrap();
    getOpenRegistry().delete(this);
    this.emitClose(reason);
  }

  private focusModalEntry() {
    const surface = this.surfaceEl;
    if (!surface) return;
    const tabbables = collectTabbables(surface);
    const preferred = tabbables.find((el) => el.hasAttribute("autofocus")) ?? tabbables[0];
    if (preferred) {
      preferred.focus();
      return;
    }
    const autofocused = this.querySelector<HTMLElement>("[autofocus]");
    if (autofocused && isFocusableCandidate(autofocused, false)) {
      autofocused.focus();
      return;
    }
    surface.focus();
  }

  private attachModalTrap() {
    if (this.trapListening) return;
    this.trapListening = true;
    document.addEventListener("keydown", this.onDocumentKeyDown, true);
  }

  private detachModalTrap() {
    if (!this.trapListening) return;
    this.trapListening = false;
    document.removeEventListener("keydown", this.onDocumentKeyDown, true);
  }

  private readonly onDocumentKeyDown = (event: KeyboardEvent) => {
    if (event.key !== "Tab" || !this.modal || !this.open) return;
    const surface = this.surfaceEl;
    if (!surface || !isTopLayer(surface)) return;
    const path = event.composedPath();
    if (isInsidePersistentLayer(path)) return;

    const tabbables = collectTabbables(surface);
    if (tabbables.length === 0) {
      event.preventDefault();
      surface.focus();
      return;
    }

    const active = getDeepActiveElement();
    const index = active ? tabbables.findIndex((el) => el === active || composedContains(el, active)) : -1;
    const first = tabbables[0]!;
    const last = tabbables[tabbables.length - 1]!;

    if (index === -1) {
      event.preventDefault();
      (event.shiftKey ? last : first).focus();
    } else if (event.shiftKey && index === 0) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && index === tabbables.length - 1) {
      event.preventDefault();
      first.focus();
    }
  };

  private readonly onTriggerClick = () => {
    this.toggle();
  };

  private readonly onTriggerSlotChange = () => {
    this.requestUpdate();
    if (this.popup.isOpen) this.popup.reposition();
  };

  private readonly onCloseClick = () => {
    this.close();
  };

  private emitOpen() {
    if (this.openEmitted) return;
    this.openEmitted = true;
    this.dispatchEvent(new CustomEvent("open", { bubbles: true, composed: true }));
  }

  private emitClose(reason: PopoverCloseReason) {
    if (!this.openEmitted) return;
    this.openEmitted = false;
    this.dispatchEvent(new CustomEvent("close", { detail: { reason }, bubbles: true, composed: true }));
  }

  override render() {
    const anchored = !!this.getAnchorEl();
    const classes = [
      "popover",
      this.modal ? "is-modal" : "",
      this.modal && !anchored ? "is-unanchored" : "",
    ]
      .filter(Boolean)
      .join(" ");

    return html`<span class="trigger" @click=${this.onTriggerClick}><slot name="trigger" @slotchange=${this.onTriggerSlotChange}></slot></span><div part="popover" popover="manual" tabindex="-1" role="dialog" class=${classes} aria-modal=${this.modal ? "true" : "false"} aria-label=${this.label || "Popover"}><div class="sheet-handle" aria-hidden="true"></div><div class="sheet-head"><h2 class="sheet-title">${this.label}</h2><blazer-icon-button class="sheet-close" kind="subtle" label="Close" @click=${this.onCloseClick}>${CLOSE_ICON}</blazer-icon-button></div><div part="body" class="body"><slot></slot></div></div>`;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    "blazer-popover": BlazerPopover;
  }
}

defineElement("blazer-popover", BlazerPopover);
