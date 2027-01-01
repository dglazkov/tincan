// The time picker (crux#217): a field that holds a time of the clock, and a popover to pick it from, with the hours and
// the minutes in view. It composes PickerController, FormInternalsController, and RovingFocusController, and its box is
// the field's own, a `blazer-field`'s, rendered by field.ts; its look is picker.css and time-picker.css, and src/lib.rs
// renders its field on the server, as chip.ts says of the chip, its popover being the script's alone.
//
// It holds `HH:MM`, on the 24-hour clock, as an input of type time does, and says it on the 12-hour clock, as 1:00 AM.
// specs/time-picker.md says each kind of time in words, and each typed form with what it holds, in tables its tests and
// src/lib.rs's are read from, so that the script and the server say a time one way.
//
// Its popover holds AM and PM, as a segmented control, the hours 12 and 1 to 11, and the minutes :00 to :55, each six to a
// row. A press on an hour, or on AM or PM, sets the time and keeps it open; a press on a minute sets it and closes it. With
// no time yet, the first press starts from 9:00 AM.

import { html, LitElement, type PropertyValues, unsafeCSS } from "lit";
import { checkName, defineElement, DEV } from "./dev.ts";
import field from "./field.css";
import float from "./float.css";
import { FormInternalsController } from "./form-internals.ts";
import pickerCss from "./picker.css";
import { PICKER_PROPERTIES, PickerController } from "./picker.ts";
import { RovingFocusController } from "./roving-focus.ts";
import "./segmented.ts";
import { takeOver } from "./taken.ts";
import css from "./time-picker.css";

const pad = (n: number) => String(n).padStart(2, "0");

/** A time it can hold: `HH:MM` on the 24-hour clock. */
const TIME = /^([01]\d|2[0-3]):[0-5]\d$/;

/** What a time says: 13:30 as 1:30 PM. */
export const said = (value: string) => {
  if (!TIME.test(value)) return "";
  const [h, m] = value.split(":").map(Number) as [number, number];
  return `${h % 12 || 12}:${pad(m)} ${h < 12 ? "AM" : "PM"}`;
};

/** What was typed, as a time: 1:30, 130, 1:30p, 1:30 PM, 1 pm and 13:30 each say one. With no AM or PM, an hour from 1 to
 * 12 keeps the half of the day `was` is in. Null where it says no time. */
export const read = (typed: string, was: string) => {
  const t = typed.trim().toLowerCase().match(/^(\d{1,2})(?::?(\d{2}))?\s*(?:([ap])\.?m?\.?)?$/);
  if (!t) return null;
  let h = Number(t[1]);
  const m = Number(t[2] ?? 0);
  if (m > 59 || h > 23) return null;
  if (t[3]) {
    if (h < 1 || h > 12) return null;
    h = (h % 12) + (t[3] === "p" ? 12 : 0);
  } else if (h >= 1 && h <= 12 && TIME.test(was)) {
    h = (h % 12) + (Number(was.slice(0, 2)) >= 12 ? 12 : 0);
  }
  return `${pad(h)}:${pad(m)}`;
};

const HOURS = [12, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const MINUTES = HOURS.map((_, i) => i * 5);
const DEFAULT_PLACEHOLDER = "Choose a time";

export class BlazerTimePicker extends LitElement {
  static formAssociated = true;
  static override shadowRootOptions = { ...LitElement.shadowRootOptions, delegatesFocus: true };
  static override styles = unsafeCSS(field + float + pickerCss + css);
  static override properties = PICKER_PROPERTIES;

  declare label: string | null;
  declare value: string;
  declare placeholder: string | null;
  declare hint: string | null;
  declare error: string | null;
  declare required: boolean;
  declare readonly: boolean;
  declare disabled: boolean;
  declare state: "hover" | "focus" | null;
  declare open: boolean;

  private readonly form = new FormInternalsController(this, {
    getValue: () => this.value,
    onReset: () => {
      this.value = this.getAttribute("value") ?? "";
      this.picker.reset();
    },
    onRestore: (state) => {
      if (typeof state === "string") this.value = state;
    },
    getValidity: () => {
      const input = this.picker.input;
      return input ? { flags: input.validity, message: input.validationMessage, anchor: input } : undefined;
    },
  });

  private readonly hoursRoving = new RovingFocusController(this, {
    container: () => this.renderRoot.querySelector<HTMLElement>(".hours"),
    items: () => [...this.renderRoot.querySelectorAll<HTMLElement>(".hours .cell")],
    orientation: "grid",
    columns: 6,
  });

  private readonly minutesRoving = new RovingFocusController(this, {
    container: () => this.renderRoot.querySelector<HTMLElement>(".minutes"),
    items: () => [...this.renderRoot.querySelectorAll<HTMLElement>(".minutes .cell")],
    orientation: "grid",
    columns: 6,
  });

  private readonly picker = new PickerController(this, {
    form: this.form,
    said,
    read: (typed) => read(typed, this.value),
    holds: (value) => value === "" || TIME.test(value),
    mark: () =>
      html`<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"></circle><path d="M12 7v5l3 2"></path></svg>`,
    picks: () => this.picks(),
    chosen: () => this.renderRoot.querySelector<HTMLElement>('.hours .cell[tabindex="0"]'),
  });

  constructor() {
    super();
    this.label = null;
    this.value = "";
    this.placeholder = "Choose a time";
    this.hint = null;
    this.error = null;
    this.required = false;
    this.readonly = false;
    this.disabled = false;
    this.state = null;
    this.open = false;
  }

  /** The hour and minute it holds, or 9:00 AM where it holds none, as the first press starts from. */
  private get parts(): [number, number] {
    return (this.value || "09:00").split(":").map(Number) as [number, number];
  }

  protected override createRenderRoot() {
    takeOver(this, () => this.picker.captureTyped());
    return super.createRenderRoot();
  }

  protected override firstUpdated() {
    if (DEV) checkName(this, "give it a `label` or `aria-label`", () => Boolean(this.label?.trim() || this.getAttribute("aria-label")?.trim() || (this.placeholder?.trim() && (this.hasAttribute("placeholder") || this.placeholder !== DEFAULT_PLACEHOLDER))));
  }

  protected override willUpdate(changed: PropertyValues) {
    super.willUpdate(changed);
    this.picker.willUpdate(changed);
  }

  override render() {
    return this.picker.render();
  }

  show() {
    this.picker.show();
  }

  close() {
    this.picker.close();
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

  private picks() {
    const [h, m] = this.parts;
    const set = !!this.value;
    // The cell Tab reaches in each: the chosen one, or where the first press starts from.
    const hour = h % 12;
    return html`<div class="row"><span class="caption">Hour</span><blazer-segmented aria-label="AM or PM" .value=${h < 12 ? "am" : "pm"} @change=${this.halved}><option value="am">AM</option><option value="pm">PM</option></blazer-segmented></div><div class="cells hours" role="group" aria-label="Hour" @keydown=${this.hoursRoving.handleKeyDown}>${HOURS.map(
      (n) => html`<button class="cell" type="button" tabindex=${n % 12 === hour ? 0 : -1} aria-pressed=${set && n % 12 === hour ? "true" : "false"} @click=${() => this.picker.pick(`${pad((n % 12) + (h < 12 ? 0 : 12))}:${pad(m)}`)}>${n}</button>`,
    )}</div><div class="row"><span class="caption">Minute</span></div><div class="cells minutes" role="group" aria-label="Minute" @keydown=${this.minutesRoving.handleKeyDown}>${MINUTES.map(
      (n) => html`<button class="cell" type="button" tabindex=${n === (m - (m % 5)) ? 0 : -1} aria-pressed=${set && n === m ? "true" : "false"} @click=${() => this.minute(`${pad(h)}:${pad(n)}`)}>:${pad(n)}</button>`,
    )}</div>`;
  }

  /** AM or PM chosen: the same hour in that half. Its `change` is the segmented control's, and not this picker's to say. */
  private halved(event: Event) {
    event.stopPropagation();
    const [h, m] = this.parts;
    const half = (event.target as HTMLElement & { value: string }).value === "pm" ? 12 : 0;
    this.picker.pick(`${pad((h % 12) + half)}:${pad(m)}`);
  }

  private minute(value: string) {
    this.picker.pick(value);
    this.picker.picked();
  }
}

defineElement("blazer-time-picker", BlazerTimePicker);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-time-picker": BlazerTimePicker;
  }
}
