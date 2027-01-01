// The box a number of a range is typed in (crux#485, of the plan crux#484), which the slider opens where it has `typed`, and
// the knob always: a press on its value, or Enter on its control, puts a box where the value stands, with its words
// selected. Enter, or leaving the box, keeps what was typed; Escape leaves it as it was. Typed words are a number by
// `parseFloat`, or by the host's `parse`, a function from the words to a number or NaN, where a page gives one, so that a
// cutoff takes "2.5k"; and what is typed is held as any value is, by the sum of range.ts, saying `input` and `change` where
// it moved. Its look is typed.css, laid over the value in the place the host gives it.

import { html, nothing, type ReactiveController } from "lit";
import type { RangeElement } from "./range.ts";

/** What a page says typed words are, as a number, or NaN where they are none. */
export type Parse = (words: string) => number;

/** What the box asks of the control it is typed into. */
export interface TypedHost extends RangeElement {
  /** What a page says typed words are; `parseFloat` where it gives none. */
  parse: Parse | null;
}

export class TypedController implements ReactiveController {
  /** Whether its box stands where its value is. */
  typing = false;
  private readonly host: TypedHost;
  /** Whether it may be typed in: a slider's `typed`, and the knob always. */
  private readonly may: () => boolean;
  /** What the box held as it opened. */
  private words = "";

  constructor(host: TypedHost, may: () => boolean) {
    this.host = host;
    this.may = may;
    host.addController(this);
  }

  hostConnected() {}

  hostUpdated() {
    if (this.typing && !this.may()) this.close();
  }

  private get box() {
    return this.host.renderRoot.querySelector<HTMLInputElement>(".typed");
  }

  /** Puts the box where its value stands, saying `words`, selected. */
  async open(words: string) {
    const host = this.host;
    if (this.typing || !this.may() || host.disabled || host.state || host.matches(":disabled")) return false;
    this.typing = true;
    this.words = words;
    host.toggleAttribute("typing", true);
    host.requestUpdate();
    await host.updateComplete;
    const box = this.box;
    box?.focus();
    box?.select();
    return true;
  }

  /** Takes the box away, keeping what was typed where `keep`, and gives the focus back to the control where `back`. */
  private close(keep = false, back = false) {
    if (!this.typing) return;
    const typed = this.box?.value.trim().replace(/−/g, "-") ?? this.words;
    this.typing = false;
    this.host.toggleAttribute("typing", false);
    this.host.requestUpdate();
    if (keep && typed !== this.words.trim()) {
      const to = this.host.parse ? this.host.parse(typed) : Number.parseFloat(typed);
      if (typeof to === "number" && Number.isFinite(to)) this.host.moveTo(to);
    }
    if (back) this.host.control?.focus();
  }

  /** What Enter on the control does: opens the box, where it may be typed in. */
  keyed(event: KeyboardEvent, words: string) {
    if (event.key !== "Enter" || event.isComposing || !this.may()) return false;
    event.preventDefault();
    void this.open(words);
    return true;
  }

  private boxKeyed = (event: KeyboardEvent) => {
    if (event.isComposing) return;
    if (event.key === "Enter") {
      event.preventDefault();
      this.close(true, true);
    } else if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      this.close(false, true);
    }
  };

  private left = () => this.close(true);

  /** What is typed is no move of the number until it is kept: the box's own `input` and `change` stay in it. */
  private kept = (event: Event) => event.stopPropagation();

  /** The box, drawn while it is typed in, or as a gallery shows it, with `words`; nothing otherwise. */
  render(words: string, named: string | null, shown = false) {
    if (!this.typing && !shown) return nothing;
    return html`<input class="typed" type="text" inputmode=${this.host.parse ? "text" : "decimal"} autocomplete="off" spellcheck="false" aria-label=${named || nothing} tabindex=${shown ? "-1" : nothing} ?readonly=${shown} .value=${this.typing ? this.words : words} @input=${this.kept} @change=${this.kept} @keydown=${shown ? nothing : this.boxKeyed} @blur=${shown ? nothing : this.left}>`;
  }
}
