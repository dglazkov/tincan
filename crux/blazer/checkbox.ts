// The checkbox (crux#209): one of many, ticked to be acted on together, as ideas picked to shape at once (nerd#1345). Its look
// is checkbox.css, and src/lib.rs renders it on the server, as chip.ts says of the chip. Its control is a real checkbox,
// laid over all it reaches and drawn by nothing of its own, so that a press, Space and a reader are the browser's own; the
// ring and its tick are drawn beside it. As the switch, it turns itself over and says `change`, and has no ripple.

import { html, LitElement } from "lit";
import { live } from "lit/directives/live.js";
import css from "./checkbox.css";
import { checkName, defineElement, DEV } from "./dev.ts";
import { FormInternalsController } from "./form-internals.ts";
import { PRESS_PROPERTIES, PRESS_SHADOW_ROOT_OPTIONS, PressController, pressStyles } from "./press.ts";
import { takeOver } from "./taken.ts";

export class BlazerCheckbox extends LitElement {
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
      /** A reader meets its checkbox, not the label around it. */
      speaker: () => this.renderRoot.querySelector("input"),
      /** Its state is its `checked`, as a checkbox's: it says no pressed of the page's. */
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

  protected override firstUpdated() {
    if (DEV) checkName(this, "give it text or an `aria-label`", () => Boolean(this.getAttribute("aria-label")?.trim() || this.textContent?.trim()));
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
    return html`<label part="checkbox" class="control"><span class="face"><span class="layer"></span><span class="box"><svg class="tick" viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12.5l4.5 4.5L19 7.5"></path></svg></span><span class="label"><slot></slot></span></span><input class="target" type="checkbox" ?checked=${this.checked} .checked=${live(this.checked)} ?disabled=${this.disabled || this.form.disabled} @click=${this.clicked} @change=${this.changed} /></label>`;
  }

  /** One drawn in a state, for a gallery, takes no press nor key. */
  private clicked(event: Event) {
    if (this.state) event.preventDefault();
  }

  /** Its checkbox's own `change` stays in its shadow root: it says its own, to the page. */
  private changed(event: Event) {
    this.checked = (event.target as HTMLInputElement).checked;
    this.form.sync();
    this.dispatchEvent(new Event("change", { bubbles: true, composed: true }));
  }
}

defineElement("blazer-checkbox", BlazerCheckbox);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-checkbox": BlazerCheckbox;
  }
}
