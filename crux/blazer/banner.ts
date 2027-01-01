// The banner (crux#193): a state of the page that needs the person, at the top of what it is about, until it changes: an
// icon of its kind, a line or two of words, and at most two actions, each the page's own `blazer-button` given
// `slot="action"`. Its look is banner.css, and src/lib.rs renders it on the server, as chip.ts says of the chip.

import { html, LitElement, svg, unsafeCSS } from "lit";
import css from "./banner.css";
import { defineElement } from "./dev.ts";
import { takeOver } from "./taken.ts";

/** Each kind's icon, as `ICONS` in src/lib.rs draws it: the warning's triangle, the failure's and the note's circles. */
const ICONS = {
  warn: svg`<path d="M12 3 22 20H2z"/><path d="M12 10v4M12 17h.01"/>`,
  bad: svg`<circle cx="12" cy="12" r="9"/><path d="M12 7v6M12 16.5h.01"/>`,
  info: svg`<circle cx="12" cy="12" r="9"/><path d="M12 11v5M12 7.5h.01"/>`,
};

/** What `action` says: which of its actions was pressed, by its place among them, and the element. */
export interface BannerAction {
  index: number;
  action: Element;
}

export class BlazerBanner extends LitElement {
  static override styles = unsafeCSS(css);
  static override properties = {
    kind: { reflect: true },
  };

  /** Warn where it says none. */
  declare kind: "warn" | "bad" | "info" | null;

  constructor() {
    super();
    this.kind = null;
    this.addEventListener("click", this.pressed);
  }

  protected override createRenderRoot() {
    takeOver(this);
    return super.createRenderRoot();
  }

  /** A press of one of its actions, said as `action`, with which: the page's own listener on the button hears it too. */
  private pressed = (event: Event) => {
    const actions = [...this.children].filter((child) => child.slot === "action");
    const path = event.composedPath();
    const index = actions.findIndex((action) => path.includes(action));
    // A disabled action takes no press, though a page's script may click it.
    if (index < 0 || actions[index].hasAttribute("disabled")) return;
    const detail: BannerAction = { index, action: actions[index] };
    this.dispatchEvent(new CustomEvent("action", { detail, bubbles: true, composed: true }));
  };

  override render() {
    const icon = ICONS[this.kind ?? "warn"] ?? ICONS.warn;
    return html`<div part="banner" class="banner" role="status"><svg class="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${icon}</svg><span class="words"><slot></slot></span><span class="actions"><slot name="action"></slot></span></div>`;
  }
}

defineElement("blazer-banner", BlazerBanner);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-banner": BlazerBanner;
  }
}
