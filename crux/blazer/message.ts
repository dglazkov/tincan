// The message (crux#385): one thing said in a thread: who said it and when, its words, a caption for what goes with them,
// and an action, where it has them. The person's own stands at the end, in the accent's wash; another's at the start; and
// another's still being written turns a ring. Its look is message.css, and src/lib.rs renders it on the server, as chip.ts
// says of the chip. A reader hears an article named by who and when, busy while it is written.

import { html, LitElement, nothing, unsafeCSS } from "lit";
import { defineElement } from "./dev.ts";
import css from "./message.css";
import { takeOver } from "./taken.ts";

export class BlazerMessage extends LitElement {
  static override styles = unsafeCSS(css);
  static override properties = {
    who: { reflect: true },
    when: { reflect: true },
    own: { type: Boolean, reflect: true },
    working: { type: Boolean, reflect: true },
  };

  /** Who said it, as the page names them: "You", "Robot". */
  declare who: string | null;
  /** When, as the page says a time: "10:38 AM". */
  declare when: string | null;
  /** Whether the person reading said it. */
  declare own: boolean;
  /** Whether another is still writing it. */
  declare working: boolean;

  constructor() {
    super();
    this.who = null;
    this.when = null;
    this.own = false;
    this.working = false;
  }

  protected override createRenderRoot() {
    takeOver(this);
    return super.createRenderRoot();
  }

  override render() {
    const { who, when } = this;
    const working = this.working && !this.own;
    const named = Boolean(who || when);
    const head = named
      ? html`<div part="head" class="head" id="head">${who ? html`<span class="who">${who}</span>` : nothing}${when ? html`<span class="when">${when}</span>` : nothing}</div>`
      : nothing;
    const ring = working ? html`<span class="ring" role="img" aria-label="Working"></span>` : nothing;
    return html`<div part="message" class="message" role="article" aria-labelledby=${named ? "head" : nothing} aria-busy=${working ? "true" : nothing}>${head}<div part="bubble" class="bubble"><div class="words">${ring}<div class="said"><slot></slot></div></div><slot name="caption"></slot><slot name="action"></slot></div></div>`;
  }
}

defineElement("blazer-message", BlazerMessage);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-message": BlazerMessage;
  }
}
