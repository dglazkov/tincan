// The badge (crux#147): a word or two that say what something is, with nothing to press. Its look is badge.css, and
// src/lib.rs renders it on the server, as chip.ts says of the chip.

import { html, LitElement, unsafeCSS } from "lit";
import css from "./badge.css";
import { defineElement } from "./dev.ts";
import { takeOver } from "./taken.ts";

export class BlazerBadge extends LitElement {
  static override styles = unsafeCSS(css);
  static override properties = {
    kind: { reflect: true },
  };

  /** Neutral where it says none. */
  declare kind: "neutral" | "accent" | "good" | "warn" | "bad" | "robot" | "brief" | null;

  constructor() {
    super();
    this.kind = null;
  }

  protected override createRenderRoot() {
    takeOver(this);
    return super.createRenderRoot();
  }

  override render() {
    return html`<span part="badge" class="badge"><slot></slot></span>`;
  }
}

defineElement("blazer-badge", BlazerBadge);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-badge": BlazerBadge;
  }
}
