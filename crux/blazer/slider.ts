// The slider (crux#400): one number of a range, dragged or stepped, as a tower's radius on reverie's Artifact Bench. Its look
// is slider.css, and src/lib.rs renders it on the server, as chip.ts says of the chip. Its control is a real range input laid
// over all it reaches and drawn by nothing of its own, so that a drag, the arrow keys and a reader are the browser's own; the
// track and thumb are drawn beneath it, in an SVG as wide as the thumb travels, so that a thumb's place is a percentage of
// it, as the server says it too, with no style attribute and nothing measured.
//
// Its thumb, halo and focus ring are each a dash of no length, its round cap a disc, along a line a hundredth longer than the
// travel, as Chrome draws no dash at a line's very end, so that a value moves a dash and changes no shape's bounds: a circle at its place had Chrome build the page's layers again
// at every value, as a seek bar set each frame (crux#488). The ring is a disc with a smaller one masked out of it, and the
// track's fill a dash from its start as long as the thumb is along, on a line as long.
//
// What it is, as a number of a range, is range.ts (crux#485): its properties, the sum of what it holds, its form, its
// events and its reset to `default`, which it writes none of itself. With `typed`, a press on its value or Enter opens the
// box of typed.ts where its value stands; with neither `default` nor `typed`, it is as it was before them (s-slider).

import { html, nothing, svg, unsafeCSS } from "lit";
import { live } from "lit/directives/live.js";
import { defineElement } from "./dev.ts";
import { RANGE_PROPERTIES, RangeElement } from "./range.ts";
import css from "./slider.css";
import typedCss from "./typed.css";
import { type Parse, TypedController } from "./typed.ts";

export class BlazerSlider extends RangeElement {
  static override styles = unsafeCSS(css + typedCss);
  static override properties = {
    ...RANGE_PROPERTIES,
    typed: { type: Boolean },
  };

  /** Whether a press on its value, or Enter, opens a box to type a number in. */
  declare typed: boolean;
  /** A state drawn without being in it, as a gallery shows them: such a one takes no press nor key. */
  declare state: "hover" | "focus" | "pressed" | "typing" | null;
  /** What a page says typed words are, as a number, or NaN where they are none: `parseFloat` where it gives none. */
  declare parse: Parse | null;

  private readonly typing = new TypedController(this, () => this.typed);

  constructor() {
    super();
    this.typed = false;
    // A page may give it before the script has defined the element, as its own property, which stays.
    this.parse ??= null;
  }

  /** What it says of its number: the page's words, or the number. */
  private get said() {
    return this.valueText || String(this.value);
  }

  override render() {
    const { min, max, step } = this.range;
    const said = this.valueText || nothing;
    const at = max > min ? Math.round(((this.value - min) / (max - min)) * 1e5) / 1e3 : 0;
    // Where its thumb is drawn, as a dash along all its travel (crux#488): what moves is the dash, not a shape's bounds.
    const dash = 0 - at;
    const named = this.label || this.getAttribute("aria-label");
    return html`<div class="slider" ?data-labelled=${!!this.label} ?data-typed=${this.typed}>${this.label ? html`<label class="label" for="slider">${this.label}</label>` : nothing}<span class="value" aria-hidden="true" @click=${this.pressedValue}>${this.said}</span>${this.typing.render(this.said, named, this.state === "typing")}<span class="rail"><input id="slider" part="slider" class="control" type="range" min=${min} max=${max} step=${step} aria-label=${this.getAttribute("aria-label") || nothing} aria-valuetext=${said} ?disabled=${this.disabled || this.form.disabled} .value=${live(String(this.value))} @input=${this.moved} @change=${this.letGo} @keydown=${this.keyedControl} @dblclick=${this.doubled}><span class="track"></span><span class="lead"></span><svg class="travel" aria-hidden="true">${svg`<line class="fill" x1="0" x2="101%" y1="50%" y2="50%" pathLength="101" stroke-dasharray=${`${at} 202`}></line><mask id="ringed" maskUnits="userSpaceOnUse" x="-50%" y="0" width="200%" height="100%"><rect x="-50%" width="200%" height="100%" fill="white"></rect><line class="dot hole" x1="0" x2="101%" y1="50%" y2="50%" pathLength="101" stroke-dashoffset=${dash}></line></mask><line class="dot halo" x1="0" x2="101%" y1="50%" y2="50%" pathLength="101" stroke-dashoffset=${dash}></line><line class="dot thumb" x1="0" x2="101%" y1="50%" y2="50%" pathLength="101" stroke-dashoffset=${dash}></line><line class="dot ring" mask="url(#ringed)" x1="0" x2="101%" y1="50%" y2="50%" pathLength="101" stroke-dashoffset=${dash}></line>`}</svg></span></div>`;
  }

  private keyedControl = (event: KeyboardEvent) => {
    if (!this.keyed(event) && !this.still) this.typing.keyed(event, this.said);
  };

  private pressedValue = () => {
    void this.typing.open(this.said);
  };
}

defineElement("blazer-slider", BlazerSlider);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-slider": BlazerSlider;
  }
}
