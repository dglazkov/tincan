// The list row (crux#147): one thing of a list, pressed as a whole: its title and, with air between them, its description,
// a line above them (crux#163), a mark before them and something small after them, where it has them. Its look is list-row.css, and src/lib.rs renders
// it on the server, as chip.ts says of the chip. With an `href` it goes somewhere, as a real link.

import { html, LitElement } from "lit";
import { LINK_PROPERTIES, renderAction } from "./action.ts";
import { defineElement } from "./dev.ts";
import css from "./list-row.css";
import { PRESS_PROPERTIES, PRESS_SHADOW_ROOT_OPTIONS, PressController, pressStyles } from "./press.ts";
import { takeOver } from "./taken.ts";

export class BlazerListRow extends LitElement {
  static override shadowRootOptions = PRESS_SHADOW_ROOT_OPTIONS;
  static override styles = pressStyles(css);
  static override properties = {
    ...PRESS_PROPERTIES,
    ...LINK_PROPERTIES,
    unread: { type: Boolean, reflect: true },
  };

  declare disabled: boolean;
  declare state: "hover" | "focus" | "pressed" | null;
  declare unread: boolean;
  declare href: string | null;
  declare target: string | null;

  private readonly press = new PressController(this);

  constructor() {
    super();
    this.disabled = false;
    this.state = null;
    this.unread = false;
    this.href = null;
    this.target = null;
  }

  protected override createRenderRoot() {
    takeOver(this);
    return super.createRenderRoot();
  }

  override render() {
    return renderAction({
      part: "row",
      href: this.href,
      target: this.target,
      disabled: this.disabled,
      press: this.press,
      host: this,
      content: html`<span class="target"></span><span class="face"><span class="layer"></span><slot name="icon"></slot><span class="words"><slot name="overline"></slot><span class="label"><slot></slot></span><slot name="description"></slot></span><slot name="end"></slot></span>`,
    });
  }
}

defineElement("blazer-list-row", BlazerListRow);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-list-row": BlazerListRow;
  }
}
