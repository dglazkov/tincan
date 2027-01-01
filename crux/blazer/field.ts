// The text field (crux#147): one line or several of what a person writes, its label above and a hint or what is wrong
// below. Its look is field.css, and src/lib.rs renders it on the server, as chip.ts says of the chip. Its input is in a
// shadow root, out of any form's reach, so the element is a member of the form itself: it gives the form its value and
// the input's own check, says `change` out of the root, and sends the form on Enter as an input in it would. What a page
// calls the element it says to that input (crux#161), as press.ts does for a control, as a reader meets the input alone.
//
// Of type number, it keeps the rules of a number of a range that range.ts says, the slider's and the knob's (crux#499): its
// `default`, which a double-click, Delete and Backspace take it back to, saying `input` and `change`, Delete and Backspace
// only while what it holds is not being typed over, as they are a typist's own once a key has edited it; and its
// `value-text`, the page's words for its number, which a reader hears and its box shows while it is not being typed in.

import { html, LitElement, nothing, type PropertyDeclarations, unsafeCSS } from "lit";
import { live } from "lit/directives/live.js";
import { checkName, defineElement, DEV } from "./dev.ts";
import css from "./field.css";
import { FormInternalsController } from "./form-internals.ts";
import { takeOver } from "./taken.ts";

/** Reactive properties shared by a field and a picker's box. */
export const FIELD_PROPERTIES: PropertyDeclarations = {
  label: {},
  value: {},
  placeholder: {},
  hint: {},
  error: { reflect: true },
  required: { type: Boolean, reflect: true },
  readonly: { type: Boolean, reflect: true },
  disabled: { type: Boolean, reflect: true },
  state: { reflect: true },
  "aria-label": {},
};

export interface FieldRenderOptions {
  label: string | null;
  placeholder: string | null;
  hint: string | null;
  error: string | null;
  ariaLabel: string | null;
  required: boolean;
  readonly: boolean;
  disabled: boolean;
  state: string | null;
  value: string;
  rows?: number;
  type?: string;
  autocomplete?: string | null;
  min?: string | null;
  max?: string | null;
  step?: string | null;
  /** What its box says of a number in the page's words, while it is not being typed in, and a reader hears. */
  valueText?: string | null;
  popup?: string | null;
  expanded?: boolean;
  onInput: (event: Event) => void;
  onChange?: () => void;
  onKeyDown: (event: KeyboardEvent) => void;
  end?: unknown;
  trailing?: unknown;
}

/** Shared field box rendering for `blazer-field` and pickers. */
export function renderField({
  label,
  placeholder,
  hint,
  error,
  ariaLabel,
  required,
  readonly,
  disabled,
  state,
  value,
  rows = 0,
  type = "text",
  autocomplete = null,
  min = null,
  max = null,
  step = null,
  valueText = null,
  popup = null,
  expanded = false,
  onInput,
  onChange,
  onKeyDown,
  end = nothing,
  trailing = nothing,
}: FieldRenderOptions) {
  const note = error || hint;
  const said = note ? "note" : nothing;
  const wrong = error ? "true" : nothing;
  // What the page calls it, or with no label its placeholder, is what a reader hears.
  const named = ariaLabel || (label ? nothing : (placeholder ?? nothing));
  const still = readonly || !!state;
  const words = rows > 0 ? null : valueText || null;
  const control =
    rows > 0
      ? html`<textarea part="field" class="control" rows=${rows} placeholder=${placeholder ?? nothing} autocomplete=${autocomplete ?? nothing} aria-label=${named} aria-describedby=${said} aria-invalid=${wrong} ?required=${required} ?readonly=${still} ?disabled=${disabled} .value=${live(value)} @input=${onInput} @change=${onChange ?? nothing}></textarea>`
      : html`<input part="field" class="control" type=${type} min=${min ?? nothing} max=${max ?? nothing} step=${step ?? nothing} aria-valuetext=${words ?? nothing} placeholder=${placeholder ?? nothing} autocomplete=${autocomplete ?? nothing} aria-label=${named} aria-describedby=${said} aria-invalid=${wrong} ?required=${required} ?readonly=${still} ?disabled=${disabled} aria-haspopup=${popup ?? nothing} aria-expanded=${popup ? String(expanded) : nothing} .value=${live(value)} @input=${onInput} @change=${onChange ?? nothing} @keydown=${onKeyDown}>`;
  return html`<label class="field">${label ? html`<span class="label">${label}</span>` : nothing}<span class="box"><span class="target"></span>${control}${words === null ? nothing : html`<span class="said" aria-hidden="true">${words}</span>`}${end}</span></label>${note ? html`<span class="note" id="note">${note}</span>` : nothing}${trailing}`;
}

export class BlazerField extends LitElement {
  static formAssociated = true;
  static override shadowRootOptions = { ...LitElement.shadowRootOptions, delegatesFocus: true };
  static override styles = unsafeCSS(css);
  static override properties = {
    ...FIELD_PROPERTIES,
    type: {},
    autocomplete: {},
    min: {},
    max: {},
    step: {},
    default: { type: Number },
    valueText: { attribute: "value-text" },
    rows: { type: Number },
  };

  declare label: string | null;
  declare value: string;
  declare placeholder: string | null;
  declare hint: string | null;
  /** What is wrong with what it holds, in the page's words: it says so, and leaves whether it is sent to the page. */
  declare error: string | null;
  declare type: string;
  declare autocomplete: string | null;
  /** The least, the most and the step of what it holds, as an input's own of a number, a date or a time are: the arrows
   * keep to them, a reader is told them, and the form's check holds it to them. With `rows`, they mean nothing. */
  declare min: string | null;
  declare max: string | null;
  declare step: string | null;
  /** Of a number, what a double-click, Delete and Backspace take it back to; with none, they do as an input's do. */
  declare default: number | null;
  /** Of a number, what it says in place of it, in the page's words, as "3 m": the page's to set as it moves. */
  declare valueText: string | null;
  /** How many lines it shows, where it holds several; none is one line. */
  declare rows: number;
  declare required: boolean;
  declare readonly: boolean;
  declare disabled: boolean;
  /** A state drawn without being in it, hover or focus, as a gallery shows them: such a one takes no key. */
  declare state: "hover" | "focus" | null;

  private readonly form = new FormInternalsController(this, {
    getValue: () => this.value,
    onReset: () => {
      this.value = this.getAttribute("value") ?? "";
    },
    onRestore: (state) => {
      if (typeof state === "string") this.value = state;
    },
    getValidity: () => {
      const input = this.input;
      return input ? { flags: input.validity, message: input.validationMessage, anchor: input } : undefined;
    },
  });

  constructor() {
    super();
    this.label = null;
    this.value = "";
    this.placeholder = null;
    this.hint = null;
    this.error = null;
    this.type = "text";
    this.autocomplete = null;
    this.min = null;
    this.max = null;
    this.step = null;
    this.default = null;
    this.valueText = null;
    this.rows = 0;
    this.required = false;
    this.readonly = false;
    this.disabled = false;
    this.state = null;
    this.addEventListener("focusin", () => (this.edited = false));
    this.addEventListener("dblclick", (event) => {
      if (event.composedPath()[0] === this.input) this.reset();
    });
  }

  /** Whether a key has edited what it holds since it was focused or last said `change`. */
  private edited = false;

  /** Whether it is a number, which keeps the rules of a number of a range. */
  private get number() {
    return this.type === "number" && !(this.rows > 0);
  }

  /** Takes it back to its `default`, where it is a number with one, saying `input` and `change` where that moved it. */
  reset() {
    if (!this.number || this.default === null || !Number.isFinite(this.default)) return false;
    if (this.disabled || this.form.disabled || this.readonly || this.state) return false;
    this.edited = false;
    const to = String(this.default);
    if (this.value === to) return false;
    this.value = to;
    this.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
    this.dispatchEvent(new Event("change", { bubbles: true, composed: true }));
    return true;
  }

  private get input() {
    return this.renderRoot.querySelector<HTMLInputElement | HTMLTextAreaElement>(".control") ?? undefined;
  }

  /** What was typed before the script ran is the person's, and goes on as it was, with where they were in it. */
  protected override createRenderRoot() {
    takeOver(this, () => {
      const typed = this.shadowRoot?.querySelector<HTMLInputElement | HTMLTextAreaElement>(".control");
      if (!typed) return;
      this.value = typed.value;
      const [start, end] = [typed.selectionStart, typed.selectionEnd];
      if (typeof start === "number" && typeof end === "number") {
        return () => this.input?.setSelectionRange(start, end);
      }
    });
    return super.createRenderRoot();
  }

  protected override firstUpdated() {
    if (DEV) checkName(this, "give it a `label`, `placeholder`, or `aria-label`", () => Boolean(this.label?.trim() || this.getAttribute("aria-label")?.trim() || this.placeholder?.trim()));
  }

  override render() {
    return renderField({
      label: this.label,
      placeholder: this.placeholder,
      hint: this.hint,
      error: this.error,
      ariaLabel: this.getAttribute("aria-label"),
      required: this.required,
      readonly: this.readonly,
      disabled: this.disabled || this.form.disabled,
      state: this.state,
      value: this.value,
      rows: this.rows,
      type: this.type,
      autocomplete: this.autocomplete,
      min: this.min,
      max: this.max,
      step: this.step,
      valueText: this.number ? this.valueText : null,
      onInput: this.typed,
      onChange: this.changed,
      onKeyDown: this.keyed,
    });
  }

  private typed = (event: Event) => {
    this.value = (event.target as HTMLInputElement | HTMLTextAreaElement).value;
    this.edited = true;
  };

  /** `input` leaves a shadow root by itself, and `change` does not. */
  private changed = () => {
    this.edited = false;
    this.dispatchEvent(new Event("change", { bubbles: true, composed: true }));
  };

  private keyed = (event: KeyboardEvent) => {
    if (event.key === "Enter" && !event.isComposing && !this.state) this.form.submit();
    if ((event.key === "Delete" || event.key === "Backspace") && !this.edited && this.number && this.default !== null && Number.isFinite(this.default)) {
      event.preventDefault();
      this.reset();
    }
  };

  formResetCallback() {
    this.form.reset();
  }

  formDisabledCallback(disabled: boolean) {
    this.form.setDisabled(disabled);
  }

  formStateRestoreCallback(state: File | string | FormData | null) {
    this.form.restore(state);
  }
}

defineElement("blazer-field", BlazerField);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-field": BlazerField;
  }
}
