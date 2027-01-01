// The surface (crux#384): the box a screen puts what belongs together on, in the page's flow as a card, or over the page as
// a floating panel, so that no screen draws a fill, an edge and a radius of its own. It holds a header, a body and a footer,
// and where the page holds it to a height its body scrolls between the other two. Its look is surface.css, what floats
// float.css, and src/lib.rs renders it on the server, as chip.ts says of the chip. It says nothing to a reader of itself:
// a page that means it as a place gives it a role and an aria-label.

import { html, LitElement, unsafeCSS } from "lit";
import { defineElement } from "./dev.ts";
import float from "./float.css";
import css from "./surface.css";
import { takeOver } from "./taken.ts";

export class BlazerSurface extends LitElement {
  static override styles = unsafeCSS(float + css);
  static override properties = {
    kind: { reflect: true },
  };

  /** Card where it says none. */
  declare kind: "card" | "float" | null;

  constructor() {
    super();
    this.kind = null;
  }

  protected override createRenderRoot() {
    takeOver(this);
    return super.createRenderRoot();
  }

  /** Whether the page gave it anything for its header or its footer. */
  private holds(name: "header" | "footer") {
    return [...this.children].some((child) => child.slot === name);
  }

  /** Whether its body is a thread and nothing else: it fills the body, and scrolls between its own two ends. */
  private threaded() {
    const held = [...this.childNodes].filter((node) => node instanceof Element ? !node.slot : node instanceof Text && !!node.data.trim());
    // By a pattern, as its name written whole would be a surface made of one, to what reads what each component is made of.
    return held.length === 1 && held[0] instanceof Element && /^blazer-(thread)$/.test(held[0].localName);
  }

  private filled = () => this.requestUpdate();

  override render() {
    return html`<div part="surface" class="surface"><div part="header" class="header" ?data-held=${this.holds("header")}><slot name="header" @slotchange=${this.filled}></slot></div><div part="body" class="body" ?data-thread=${this.threaded()}><slot @slotchange=${this.filled}></slot></div><div part="footer" class="footer" ?data-held=${this.holds("footer")}><slot name="footer" @slotchange=${this.filled}></slot></div></div>`;
  }
}

defineElement("blazer-surface", BlazerSurface);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-surface": BlazerSurface;
  }
}
