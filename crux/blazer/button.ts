// The button (crux#146): an action, primary, secondary, subtle or danger, in one word or two, with an icon before them
// where it has one. Its look is button.css, and src/lib.rs renders it on the server, as chip.ts says of the chip.

import { html, LitElement } from "lit";
import actionCss from "./action.css";
import { ACTION_PROPERTIES, PendingActionController, pendingRing, renderAction } from "./action.ts";
import css from "./button.css";
import { defineElement } from "./dev.ts";
import { PRESS_PROPERTIES, PRESS_SHADOW_ROOT_OPTIONS, PressController, pressStyles } from "./press.ts";
import { takeOver } from "./taken.ts";

export class BlazerButton extends LitElement {
  static override shadowRootOptions = PRESS_SHADOW_ROOT_OPTIONS;
  static override styles = pressStyles(actionCss + css);
  static override properties = {
    ...PRESS_PROPERTIES,
    ...ACTION_PROPERTIES,
    kind: { reflect: true },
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
    this.kind = null;
  }

  /** Runs `task`, setting `pending` while a returned Promise is in flight and ignoring concurrent calls while pending. */
  run(task: () => unknown) {
    return this.pendingAction.run(task);
  }

  /** Whether its label is words alone, with none of the page's own elements in it: only such a one takes a second line. */
  private get words() {
    return ![...this.children].some((child) => !child.slot);
  }

  private readonly labelled = (event: Event) => {
    if ((event.target as Element).parentElement?.hasAttribute("data-words") !== this.words) this.requestUpdate();
  };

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
      content: html`<span class="target"></span><span class="face"><span class="layer"></span><slot name="icon"></slot><span class="label" ?data-words=${this.words}><slot @slotchange=${this.labelled}></slot></span>${pendingRing(this.pending)}</span>`,
    });
  }
}

defineElement("blazer-button", BlazerButton);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-button": BlazerButton;
  }
}
