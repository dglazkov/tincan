// The floating action (crux#160): a screen's one main action, in a word or two with an icon before them, held over what
// scrolls at the end of the window's foot. Its look is floating-action.css, and src/lib.rs renders it on the server, as
// chip.ts says of the chip.

import { html, LitElement } from "lit";
import actionCss from "./action.css";
import { ACTION_PROPERTIES, PendingActionController, pendingRing, renderAction } from "./action.ts";
import { defineElement } from "./dev.ts";
import float from "./float.css";
import css from "./floating-action.css";
import { PRESS_PROPERTIES, PRESS_SHADOW_ROOT_OPTIONS, PressController, pressStyles } from "./press.ts";
import { takeOver } from "./taken.ts";

export class BlazerFloatingAction extends LitElement {
  static override shadowRootOptions = PRESS_SHADOW_ROOT_OPTIONS;
  static override styles = pressStyles(actionCss + float + css);
  static override properties = {
    ...PRESS_PROPERTIES,
    ...ACTION_PROPERTIES,
  };

  declare disabled: boolean;
  declare state: "hover" | "focus" | "pressed" | null;
  declare href: string | null;
  declare target: string | null;
  declare submit: boolean;
  declare pending: boolean;
  /** "Loading" where it says none. */
  declare pendingAnnouncement: string | null;

  private readonly press = new PressController(this, {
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
  }

  /** Runs `task`, setting `pending` while a returned Promise is in flight and ignoring concurrent calls while pending. */
  run(task: () => unknown) {
    return this.pendingAction.run(task);
  }

  protected override createRenderRoot() {
    takeOver(this);
    return super.createRenderRoot();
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
      content: html`<span class="target"></span><span class="face"><span class="layer"></span><slot name="icon"></slot><span class="label"><slot></slot></span>${pendingRing(this.pending)}</span>`,
    });
  }
}

defineElement("blazer-floating-action", BlazerFloatingAction);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-floating-action": BlazerFloatingAction;
  }
}
