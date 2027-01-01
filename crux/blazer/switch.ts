// The switch (crux#146): on or off, its word beside it. Its look is switch.css, and src/lib.rs renders it on the server,
// as chip.ts says of the chip. Unlike a chip it turns itself over, as a checkbox does, and says `change`; a page whose
// answer comes later sets `checked` back. Its thumb is what moves: it has no ripple, as Full's switch has none.

import { html, LitElement } from "lit";
import { defineElement } from "./dev.ts";
import { FormInternalsController } from "./form-internals.ts";
import { PRESS_PROPERTIES, PRESS_SHADOW_ROOT_OPTIONS, PressController, pressStyles } from "./press.ts";
import css from "./switch.css";
import { takeOver } from "./taken.ts";

export class BlazerSwitch extends LitElement {
  static formAssociated = true;
  static override shadowRootOptions = PRESS_SHADOW_ROOT_OPTIONS;
  static override styles = pressStyles(css);
  static override properties = {
    ...PRESS_PROPERTIES,
    checked: { type: Boolean, reflect: true },
  };

  declare disabled: boolean;
  declare state: "hover" | "focus" | "pressed" | null;
  declare checked: boolean;

  private defaultChecked = false;
  private hasConnected = false;

  private readonly form = new FormInternalsController(this, {
    getValue: () => (this.checked ? this.getAttribute("value") || "on" : null),
    onReset: () => {
      this.checked = this.defaultChecked;
    },
    onRestore: (state) => {
      this.checked = typeof state === "string";
    },
  });

  static override get observedAttributes() {
    return [...super.observedAttributes, "value"];
  }

  constructor() {
    super();
    this.disabled = false;
    this.state = null;
    this.checked = false;
    new PressController(this, {
      /** Its state is its `checked`, as a switch's: it says no pressed of the page's. */
      said: (name) => (name === "aria-pressed" ? null : this.getAttribute(name)),
    });
  }

  override connectedCallback() {
    if (!this.hasConnected) {
      this.hasConnected = true;
      this.defaultChecked = this.hasAttribute("checked");
    }
    super.connectedCallback();
  }

  override attributeChangedCallback(name: string, old: string | null, value: string | null) {
    super.attributeChangedCallback(name, old, value);
    if (name === "value") this.form?.sync();
  }

  protected override createRenderRoot() {
    takeOver(this);
    return super.createRenderRoot();
  }

  formResetCallback() {
    this.form.reset();
  }

  formDisabledCallback(disabled: boolean) {
    this.form.setDisabled(disabled);
  }

  formStateRestoreCallback(state: File | string | FormData | null) {
    this.form.restore(state);
  }

  override render() {
    return html`<button part="switch" class="control" type="button" role="switch" aria-checked=${this.checked ? "true" : "false"} ?disabled=${this.disabled || this.form.disabled} @click=${this.clicked}><span class="target"></span><span class="face"><span class="layer"></span><span class="label"><slot></slot></span><span class="track"><span class="thumb"></span></span></span></button>`;
  }

  private clicked() {
    if (this.disabled || this.form.disabled || this.state) return;
    this.checked = !this.checked;
    this.form.sync();
    this.dispatchEvent(new Event("change", { bubbles: true, composed: true }));
  }
}

defineElement("blazer-switch", BlazerSwitch);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-switch": BlazerSwitch;
  }
}
