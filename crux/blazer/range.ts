// What a number of a range is (crux#485, of the plan crux#484): the rules the slider keeps, and the knob after it, in one
// home, as picker.ts is of both pickers. A control of the kind extends `RangeElement` and draws itself; all else is here:
//
// - its properties: `label`, `value`, `min`, `max`, `step`, `default`, `valueText`, `name`, `disabled` and `state`;
// - the sum: what it holds is a whole number of steps from `min`, the nearest to what it was given, between `min` and `max`,
//   or, where `step` is `any`, any number of its range, as a range input holds one; with no `value`, the middle of its
//   range. `src/lib.rs` has the same sum, `blazer::range`, which the server draws by;
// - the form: it is a member of its form by its `name`, gives it its number, and a form's reset takes it back to the
//   attribute `value`, whatever its `default`; a fieldset around it disables it;
// - the events: it says `input` while the number moves and `change` once it is let go, a key saying both, each with `value`
//   already the new one; a page setting `value` says neither;
// - the reset: a double-click on its control, Delete and Backspace take it back to `default`, saying `input` and `change`,
//   and do nothing where it has no `default`.
//
// Its control is a real range input, of the class `control`, which `input` leaves the shadow root by itself, and which the
// control draws as it will: `moved` and `letGo` are what it says to that input's `input` and `change`, and `keyed` to its
// keys. Where it was moved to before the script ran is the person's, and stays.

import { LitElement, type PropertyDeclarations } from "lit";
import { checkName, DEV } from "./dev.ts";
import { FormInternalsController } from "./form-internals.ts";
import { takeOver } from "./taken.ts";

/** How far apart the numbers it holds are, or `any`. */
export type Step = number | "any";

/** The range a number moves in, as the sum has it. */
export interface Range {
  min: number;
  max: number;
  step: Step;
}

/** What a page gave as a number, or `otherwise` where it gave none. */
const given = (value: number | null | undefined, otherwise: number) => (typeof value === "number" && Number.isFinite(value) ? value : otherwise);

/** How many decimals a number is written with. */
const decimals = (value: number) => {
  const [digits, power] = String(value).split("e");
  return Math.max(0, (digits.split(".")[1] ?? "").length - Number(power ?? 0));
};

/** The range it moves in, of what a page gave: never upside down, its step never nothing. */
export function rangeOf(min: number | null | undefined, max: number | null | undefined, step: Step | null | undefined): Range {
  const least = given(min, 0);
  const by = step === "any" ? "any" : given(step, 1);
  return { min: least, max: Math.max(least, given(max, 100)), step: by === "any" || by > 0 ? by : 1 };
}

/** The sum: what a number of `range` holds of `value`, as a range input would. */
export function hold(value: number | null | undefined, { min, max, step }: Range): number {
  const within = Math.min(Math.max(given(value, min + (max - min) / 2), min), max);
  if (step === "any") return within;
  const steps = Math.min(Math.round((within - min) / step), Math.floor((max - min) / step + 1e-9));
  return Number((min + steps * step).toFixed(Math.min(100, Math.max(decimals(min), decimals(step)))));
}

/** `step` as an attribute says it: a number, or `any`. */
const stepConverter = {
  fromAttribute: (said: string | null): Step | null => (said === null ? null : said.trim().toLowerCase() === "any" ? "any" : Number(said)),
  toAttribute: (step: Step | null) => (step === null ? null : String(step)),
};

export const RANGE_PROPERTIES: PropertyDeclarations = {
  label: {},
  value: { type: Number },
  min: { type: Number },
  max: { type: Number },
  step: { converter: stepConverter },
  default: { type: Number },
  valueText: { attribute: "value-text" },
  name: { reflect: true },
  disabled: { type: Boolean, reflect: true },
  state: { reflect: true },
  "aria-label": {},
};

export abstract class RangeElement extends LitElement {
  static formAssociated = true;
  static override shadowRootOptions = { ...LitElement.shadowRootOptions, delegatesFocus: true };
  static override properties = RANGE_PROPERTIES;

  declare label: string | null;
  /** The number it holds: the middle of its range where a page gives it none. */
  declare value: number;
  declare min: number;
  declare max: number;
  /** How far apart the numbers it holds are, 1 where none is given, or `any`. */
  declare step: number | "any";
  /** What a double-click, Delete and Backspace take it back to; with none, they do nothing. */
  declare default: number | null;
  /** What it says in place of its number, in the page's words, as "3 m": the page's to set as it moves. */
  declare valueText: string | null;
  /** What its form calls it. */
  declare name: string | null;
  declare disabled: boolean;
  /** A state drawn without being in it, as a gallery shows them: such a one takes no press nor key. */
  declare state: string | null;

  protected readonly form = new FormInternalsController(this, {
    getValue: () => String(this.value),
    onReset: () => {
      this.value = Number(this.getAttribute("value") ?? NaN);
    },
    onRestore: (state) => {
      if (typeof state === "string") this.value = Number(state);
    },
  });

  constructor() {
    super();
    this.label = null;
    this.value = NaN;
    this.min = 0;
    this.max = 100;
    this.step = 1;
    this.default = null;
    this.valueText = null;
    this.name = null;
    this.disabled = false;
    this.state = null;
  }

  /** Its real range input. */
  get control() {
    return this.renderRoot.querySelector<HTMLInputElement>(".control");
  }

  /** The range it moves in, as the sum has it. */
  get range(): Range {
    return rangeOf(this.min, this.max, this.step);
  }

  /** What it would hold of a number. */
  held(value: number) {
    return hold(value, this.range);
  }

  /** Whether it takes a press or a key now. */
  protected get still() {
    return this.disabled || this.form.disabled || !!this.state;
  }

  /** Where it was moved to before the script ran is the person's, and stays. */
  protected override createRenderRoot() {
    takeOver(this, () => {
      const moved = this.shadowRoot?.querySelector<HTMLInputElement>(".control");
      if (moved) this.value = moved.valueAsNumber;
    });
    return super.createRenderRoot();
  }

  protected override firstUpdated() {
    if (DEV) checkName(this, "give it a `label` or `aria-label`", () => Boolean(this.label?.trim() || this.getAttribute("aria-label")?.trim()));
  }

  protected override willUpdate() {
    this.value = this.held(this.value);
  }

  /** Says each of `types` from the element, as its own. */
  protected say(...types: ("input" | "change")[]) {
    if (types.includes("input")) this.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
    if (types.includes("change")) this.dispatchEvent(new Event("change", { bubbles: true, composed: true }));
  }

  /** Moves it to what it would hold of `to`, saying `input` and `change` where that is not what it held. */
  moveTo(to: number) {
    const was = this.value;
    this.value = this.held(to);
    if (this.value === was) return false;
    this.say("input", "change");
    return true;
  }

  /** Takes it back to its `default`, where it has one. */
  reset() {
    if (this.default === null || !Number.isFinite(this.default) || this.still) return false;
    return this.moveTo(this.default);
  }

  /** What its control's `input` says: its `input` leaves the shadow root by itself, after this. */
  protected moved = () => {
    this.value = this.control!.valueAsNumber;
  };

  /** What its control's `change` says, which does not leave the shadow root by itself. */
  protected letGo = () => {
    this.say("change");
  };

  /** What its control's keys do beyond the browser's own: Delete and Backspace reset it, where it has a `default`. */
  protected keyed(event: KeyboardEvent) {
    if (this.state && event.key !== "Tab") {
      event.preventDefault();
      return true;
    }
    if ((event.key === "Delete" || event.key === "Backspace") && this.default !== null && Number.isFinite(this.default)) {
      event.preventDefault();
      this.reset();
      return true;
    }
    return false;
  }

  /** What a double-click on its control does. */
  protected doubled = () => {
    this.reset();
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
