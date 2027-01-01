// The progress indicator (crux#213): an action under way, in the place of what started it, until it ends, as a box's
// Reboot gives way to it while the box reboots (nerd#1393). It turns, a quarter of its ring in the accent on the rest in
// its ring's, and stands still, all in the accent, under prefers-reduced-motion. Its look is progress.css, and src/lib.rs
// renders it on the server, as chip.ts says of the chip. It is a progress bar to a reader, named by its `label`, and has
// no value, as how far the action has come is not known.

import { html, LitElement, nothing, unsafeCSS } from "lit";
import { checkName, defineElement, DEV } from "./dev.ts";
import css from "./progress.css";
import { takeOver } from "./taken.ts";

export class BlazerProgress extends LitElement {
  static override styles = unsafeCSS(css);
  static override properties = {
    label: { reflect: true },
  };

  /** What is under way, as a reader is told it: "Rebooting giffin-srv". */
  declare label: string | null;

  constructor() {
    super();
    this.label = null;
  }

  protected override createRenderRoot() {
    takeOver(this);
    return super.createRenderRoot();
  }

  protected override firstUpdated() {
    if (DEV) checkName(this, "give it a `label`", () => Boolean(this.label?.trim()));
  }

  override render() {
    return html`<span part="progress" class="progress" role="progressbar" aria-label=${this.label ?? nothing}><span class="ring"></span></span>`;
  }
}

defineElement("blazer-progress", BlazerProgress);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-progress": BlazerProgress;
  }
}
