// The chip, blazer's first component (crux#144): a word, with an icon before it where it has one, pressed to
// choose. A Lit element, built with the rest of the set into blazer.js by build.mjs. Its look is chip.css, which the
// server's rendering in src/lib.rs writes too, so that a page rendered whole is drawn before this script has run; its
// parameters are the CSS variables at the top of it. It says what is pressed by its click, and what it stands for is the
// page's: `selected` is set by whoever knows what the chip chooses.

import { html, LitElement } from "lit";
import css from "./chip.css";
import { defineElement } from "./dev.ts";
import { PRESS_PROPERTIES, PRESS_SHADOW_ROOT_OPTIONS, PressController, pressStyles } from "./press.ts";
import { takeOver } from "./taken.ts";

export class BlazerChip extends LitElement {
  static override shadowRootOptions = PRESS_SHADOW_ROOT_OPTIONS;
  static override styles = pressStyles(css);
  static override properties = {
    ...PRESS_PROPERTIES,
    selected: { type: Boolean, reflect: true },
  };

  declare disabled: boolean;
  declare state: "hover" | "focus" | "pressed" | null;
  declare selected: boolean;

  private readonly press = new PressController(this, {
    /** Its pressed is its `selected`, whatever the page says of the element. */
    said: (name) => (name === "aria-pressed" ? String(this.selected) : this.getAttribute(name)),
  });

  constructor() {
    super();
    this.disabled = false;
    this.state = null;
    this.selected = false;
  }

  protected override createRenderRoot() {
    takeOver(this);
    return super.createRenderRoot();
  }

  override render() {
    return html`<button part="chip" class="control" type="button" aria-pressed=${this.selected ? "true" : "false"} ?disabled=${this.disabled} @pointerdown=${this.press.pointed} @keydown=${this.press.keyed}><span class="target"></span><span class="face"><span class="layer"></span><slot name="icon"></slot><span class="label"><slot></slot></span></span></button>`;
  }
}

defineElement("blazer-chip", BlazerChip);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-chip": BlazerChip;
  }
}
