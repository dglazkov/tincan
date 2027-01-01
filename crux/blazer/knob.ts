// The knob (crux#486, of the plan crux#484): a number of a range turned on a dial, where many numbers stand close, as on an
// instrument's panel. Its look is knob.css, and src/lib.rs renders it on the server, as chip.ts says of the chip.
//
// What it is, as a number of a range, is range.ts (crux#485): its properties, the sum of what it holds, its form, its
// events and its reset to `default`, which it writes none of itself; and its value is always one a person can type, in the
// box of typed.ts (s-knob, s-typed). Its control is a real range input laid over the dial and drawn by nothing of its own,
// as the slider's is, so that a reader's gestures and the form are the browser's own (s-control); but a press does not jump
// it, as a range input's would: a drag up or down turns it, 200 px the whole sweep and 2000 with Shift, anchored again where
// Shift changes, and its keys are its own (s-keys). The dial is an SVG whose arc and pointer are drawn by `face`, the same
// sum as `blazer::knob`'s, from where its value is along its range, the pointer by where its end is.
//
// What a turn changes is drawn so that Chrome builds the page's layers again in no frame of it, as a panel's knobs turn every
// frame while an instrument plays (crux#487): the input's own thumb is drawn by nothing, knob.css's `display: none`; the
// fill is the track's own path, its length along it a dash, so that its geometry never changes; and the pointer is drawn
// with the cap, before the halo, whose opacity is a paint layer of its own, so that the pointer shares the cap's; and its
// value's box is as wide as the knob and painted, its words in it, so that its paint is the same box whatever it says.
//
// The wheel (d-wheel): a turn of it that begins over a knob turns that knob until the wheel has rested 250 ms, with no press
// first, and one that began elsewhere on the page passes over every knob it meets.

import { html, nothing, unsafeCSS } from "lit";
import { live } from "lit/directives/live.js";
import { defineElement } from "./dev.ts";
import css from "./knob.css";
import { RANGE_PROPERTIES, RangeElement } from "./range.ts";
import typedCss from "./typed.css";
import { type Parse, TypedController } from "./typed.ts";

/** How far round its dial turns, in degrees, from its least at the dial's lower left to its most at its lower right. */
const SWEEP = 270;
/** The radius of its arc, and the length of its pointer, in the dial's 40 across. */
const ARC = 16;
const POINTER = 12;
/** How long a wheel rests before a turn of it is over (d-wheel). */
const RESTS = 250;
/** How far a wheel moves, in pixels, to be one notch: Chrome's mouse wheel says 100 a notch, and a trackpad says as far in
 * many small moves (crux#501). */
const NOTCH = 100;
/** How many pixels a line of a wheel that says lines is, as Firefox's says three lines a notch. */
const LINE = NOTCH / 3;
/** How many pixels a page of a wheel that says pages is. */
const PAGE = 800;

/** A number as the dial writes it: to two places, as `blazer::knob` writes it too. */
const place = (n: number) => String(Math.round(n * 100) / 100);

/** Where on the dial `deg` of its sweep is, at `radius` from its middle. */
const point = (deg: number, radius: number) => {
  const turn = ((deg - SWEEP / 2) * Math.PI) / 180;
  return [place(20 + radius * Math.sin(turn)), place(20 - radius * Math.cos(turn))];
};

/** The arc from `from` to `to` of its sweep, or nothing where they are one. */
const arc = (from: number, to: number) => {
  if (from === to) return "";
  const [a, b] = from < to ? [from, to] : [to, from];
  const [x0, y0] = point(a, ARC);
  const [x1, y1] = point(b, ARC);
  return `M ${x0} ${y0} A ${ARC} ${ARC} 0 ${b - a > 180 ? 1 : 0} 1 ${x1} ${y1}`;
};

/** Its track, the whole sweep. */
const TRACK = arc(0, SWEEP);

/** What the dial draws of a value `at` a percentage of its range: its fill, from its least or, `bipolar`, from 12 o'clock,
 * as a dash along the track, whose path is measured as its sweep in degrees, or no path where it is empty; and its pointer's
 * end. */
export function face(at: number, bipolar: boolean) {
  const deg = at * (SWEEP / 100);
  const [x, y] = point(deg, POINTER);
  const start = bipolar ? SWEEP / 2 : 0;
  const [from, to] = start < deg ? [start, deg] : [deg, start];
  return { fill: from === to ? "" : TRACK, dash: `${place(to - from)} 1000`, offset: place(-from), x, y };
}

// Whose the wheel is, as one listener on the window hears each of its moves first: whether this one begins a turn, as the
// wheel rested before it, and the knob it began over, where it did.
let wheelAt = -Infinity;
let wheelBegins = false;
let wheelOf: BlazerKnob | null = null;
let hearingWheel = false;
const heardWheel = () => {
  const now = performance.now();
  wheelBegins = now - wheelAt > RESTS;
  if (wheelBegins) wheelOf = null;
  wheelAt = now;
};

export class BlazerKnob extends RangeElement {
  static override styles = unsafeCSS(typedCss + css);
  static override properties = {
    ...RANGE_PROPERTIES,
    bipolar: { type: Boolean },
    size: { reflect: true },
    readout: { reflect: true },
  };

  /** Whether its fill is from 12 o'clock, as a pan's, whose rest is its middle. */
  declare bipolar: boolean;
  /** Its dial, 32, 40 or 56 across, and 48 to touch whatever it is: medium where none is given. */
  declare size: "small" | "medium" | "large" | null;
  /** `swap`: its name alone, and its value in its place while it is pointed at, turned or focused, as on a dense panel. */
  declare readout: "swap" | null;
  /** A state drawn without being in it, as a gallery shows them: such a one takes no press nor key. */
  declare state: "hover" | "focus" | "pressed" | "typing" | null;
  /** What a page says typed words are, as a number, or NaN where they are none: `parseFloat` where it gives none. */
  declare parse: Parse | null;

  private readonly typing = new TypedController(this, () => true);
  /** Where a drag was anchored, and what it held then, as a share of its range; whether Shift was held then; where the
   * pointer last was; and whether it moved. */
  private dragged: { y: number; from: number; fine: boolean; last: number; moved: boolean } | null = null;
  /** How far the wheel has moved toward its next notch, in pixels, since the last it turned. */
  private rolled = 0;

  constructor() {
    super();
    this.bipolar = false;
    this.size = null;
    this.readout = null;
    // A page may give it before the script has defined the element, as its own property, which stays.
    this.parse ??= null;
  }

  override connectedCallback() {
    super.connectedCallback();
    if (!hearingWheel) {
      hearingWheel = true;
      window.addEventListener("wheel", heardWheel, { capture: true, passive: true });
    }
  }

  /** What it says of its number: the page's words, or the number. */
  private get said() {
    return this.valueText || String(this.value);
  }

  override render() {
    const { min, max, step } = this.range;
    const at = max > min ? Math.round(((this.value - min) / (max - min)) * 1e5) / 1e3 : 0;
    const { fill, dash, offset, x, y } = face(at, this.bipolar);
    const named = this.label || this.getAttribute("aria-label");
    return html`<div class="knob" ?data-labelled=${!!this.label}><span class="dial"><input id="knob" part="knob" class="control" type="range" min=${min} max=${max} step=${step} aria-label=${this.getAttribute("aria-label") || nothing} aria-valuetext=${this.valueText || nothing} ?disabled=${this.disabled || this.form.disabled} .value=${live(String(this.value))} @input=${this.moved} @change=${this.letGo} @keydown=${this.keyedControl} @dblclick=${this.doubled} @pointerdown=${this.pressed} @pointermove=${this.dragging} @pointerup=${this.released} @pointercancel=${this.released} @wheel=${this.wheeled}><svg class="face" viewBox="0 0 40 40" aria-hidden="true"><circle class="ring" cx="20" cy="20" r="13.5"></circle><path class="track" d=${TRACK}></path><path class="fill" d=${fill} pathLength=${SWEEP} stroke-dasharray=${dash} stroke-dashoffset=${offset}></path><circle class="cap" cx="20" cy="20" r="11"></circle><line class="pointer" x1="20" y1="20" x2=${x} y2=${y}></line><circle class="halo" cx="20" cy="20" r="11"></circle></svg></span><span class="words">${this.label ? html`<label class="label" for="knob">${this.label}</label>` : nothing}<span class="value" aria-hidden="true" @click=${this.pressedValue}><span class="said">${this.said}</span></span>${this.typing.render(this.said, named, this.state === "typing")}</span></div>`;
  }

  /** How far a key or a notch of the wheel moves it: a hundredth of its range in whole steps, or with `fine` one step; where
   * its step is `any`, a hundredth, or a thousandth. */
  private by(fine: boolean) {
    const { min, max, step } = this.range;
    const span = max - min;
    if (step === "any") return span / (fine ? 1000 : 100);
    return fine ? step : step * Math.max(1, Math.round(span / step / 100));
  }

  private keyedControl = (event: KeyboardEvent) => {
    if (this.keyed(event) || this.still) return;
    const { min, max, step } = this.range;
    const tenth = step === "any" ? (max - min) / 10 : Math.max(step, (max - min) / 10);
    const to = {
      ArrowUp: this.value + this.by(event.shiftKey),
      ArrowRight: this.value + this.by(event.shiftKey),
      ArrowDown: this.value - this.by(event.shiftKey),
      ArrowLeft: this.value - this.by(event.shiftKey),
      PageUp: this.value + tenth,
      PageDown: this.value - tenth,
      Home: min,
      End: max,
    }[event.key];
    if (to === undefined) {
      this.typing.keyed(event, this.said);
      return;
    }
    event.preventDefault();
    this.moveTo(to);
  };

  /** A press turns it as it is dragged, and does not jump it to where it was pressed, as a range input's would. */
  private pressed = (event: PointerEvent) => {
    if (event.button !== 0) return;
    event.preventDefault();
    if (this.still) return;
    const control = this.control!;
    control.focus({ focusVisible: false } as FocusOptions);
    control.setPointerCapture(event.pointerId);
    this.dragged = { y: event.clientY, from: this.share, fine: event.shiftKey, last: event.clientY, moved: false };
    this.toggleAttribute("pressed", true);
  };

  /** Where it is along its range, as a share of it. */
  private get share() {
    const { min, max } = this.range;
    return max > min ? (this.value - min) / (max - min) : 0;
  }

  private dragging = (event: PointerEvent) => {
    const drag = this.dragged;
    if (!drag) return;
    // Shift pressed or let go anchors it again, where the pointer was as it changed.
    if (event.shiftKey !== drag.fine) Object.assign(drag, { y: drag.last, from: this.share, fine: event.shiftKey });
    drag.last = event.clientY;
    const { min, max } = this.range;
    const share = Math.min(1, Math.max(0, drag.from + (drag.y - event.clientY) / (drag.fine ? 2000 : 200)));
    const was = this.value;
    this.value = this.held(min + share * (max - min));
    if (this.value === was) return;
    drag.moved = true;
    this.say("input");
  };

  private released = () => {
    const drag = this.dragged;
    if (!drag) return;
    this.dragged = null;
    this.toggleAttribute("pressed", false);
    if (drag.moved) this.say("change");
  };

  /** A turn of the wheel that began over it turns it, a notch at a time; one that began elsewhere passes over (d-wheel). */
  private wheeled = (event: WheelEvent) => {
    if (wheelBegins) {
      wheelOf = this;
      this.rolled = 0;
    }
    if (wheelOf !== this || this.still || this.typing.typing) return;
    event.preventDefault();
    // Shift turns a wheel's move across, in Chrome.
    const delta = (event.deltaY || event.deltaX) * (event.deltaMode === 1 ? LINE : event.deltaMode === 2 ? PAGE : 1);
    if (!delta) return;
    // It turns by how far the wheel went, however many moves said it (crux#501): a notch for each NOTCH, what is left of one
    // kept toward the next, and dropped where the wheel turns back, so that a trackpad's tremble at rest turns nothing.
    if (Math.sign(delta) !== Math.sign(this.rolled)) this.rolled = 0;
    this.rolled += delta;
    // A third of a notch three times over is one, as a line is a third of one.
    const notches = Math.trunc(this.rolled / NOTCH + Math.sign(this.rolled) * 1e-9);
    if (!notches) return;
    this.rolled -= notches * NOTCH;
    this.moveTo(this.value - notches * this.by(event.shiftKey));
  };

  private pressedValue = () => {
    void this.typing.open(this.said);
  };
}

defineElement("blazer-knob", BlazerKnob);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-knob": BlazerKnob;
  }
}
