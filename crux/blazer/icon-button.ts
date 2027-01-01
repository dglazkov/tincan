// The icon button (crux#160): a button with no word, as a page's back, its menu or its send, primary, secondary, subtle or
// danger. `label` is what it is called, for whoever cannot see the icon. Its look is icon-button.css, and src/lib.rs
// renders it on the server, as chip.ts says of the chip.

import { html, LitElement, nothing } from "lit";
import actionCss from "./action.css";
import { ACTION_PROPERTIES, PendingActionController, pendingRing, renderAction } from "./action.ts";
import { checkName, defineElement, DEV } from "./dev.ts";
import css from "./icon-button.css";
import { PRESS_PROPERTIES, PRESS_SHADOW_ROOT_OPTIONS, PressController, pressStyles } from "./press.ts";
import { takeOver } from "./taken.ts";

export class BlazerIconButton extends LitElement {
  static override shadowRootOptions = PRESS_SHADOW_ROOT_OPTIONS;
  static override styles = pressStyles(actionCss + css);
  static override properties = {
    ...PRESS_PROPERTIES,
    ...ACTION_PROPERTIES,
    kind: { reflect: true },
    label: { reflect: true },
  };

  declare disabled: boolean;
  declare state: "hover" | "focus" | "pressed" | null;
  declare href: string | null;
  declare target: string | null;
  declare submit: boolean;
  declare pending: boolean;
  /** "Loading" where it says none. */
  declare pendingAnnouncement: string | null;
  /** Secondary where it says none. */
  declare kind: "primary" | "secondary" | "subtle" | "danger" | null;
  declare label: string | null;

  private readonly press = new PressController(this, {
    /** Its label is its control's name, unless the page says another. What a pointer held over it is told is on its face,
     * as on the control a reader would be told it twice, its name and then its description. */
    said: (name) => this.getAttribute(name) ?? (name === "aria-label" ? this.label : null),
    disabled: () => this.disabled || this.pending,
  });
  private readonly pendingAction = new PendingActionController(this);

  constructor() {
    super();
    this.disabled = false;
    this.state = null;
    this.href = null;
    this.target = null;
    this.submit = false;
    this.pending = false;
    this.pendingAnnouncement = null;
    this.kind = null;
    this.label = null;
  }

  /** Runs `task`, setting `pending` while a returned Promise is in flight and ignoring concurrent calls while pending. */
  run(task: () => unknown) {
    return this.pendingAction.run(task);
  }

  protected override createRenderRoot() {
    takeOver(this);
    return super.createRenderRoot();
  }

  protected override firstUpdated() {
    if (DEV) checkName(this, "give it a `label` or `aria-label`", () => Boolean(this.label?.trim() || this.getAttribute("aria-label")?.trim()));
  }

  override render() {
    return renderAction({
      part: "button",
      href: this.href,
      target: this.target,
      disabled: this.disabled,
      pending: this.pending,
      submit: this.submit,
      press: this.press,
      host: this,
      content: html`<span class="target"></span><span class="face" title=${this.label ?? nothing}><span class="layer"></span><slot name="icon"></slot>${pendingRing(this.pending)}</span>`,
    });
  }
}

defineElement("blazer-icon-button", BlazerIconButton);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-icon-button": BlazerIconButton;
  }
}
