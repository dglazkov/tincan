// What every component that is pressed shares (crux#146): forwarding ARIA attributes to the real control inside the
// shadow root (crux#158), shared press.css styles, and the pointer/keyboard ripple.

import { LitElement, type PropertyDeclarations, type ReactiveController, type ReactiveControllerHost, unsafeCSS } from "lit";
import css from "./press.css";

/** What the element says for its control, as `Aria` does in src/lib.rs. */
/** `aria-pressed` is what a toggle says it is in (crux#188); a chip says its own, its `selected`. `aria-keyshortcuts` is the
 * key that presses it from anywhere on the page, which the page listens for (crux#795). */
export const ARIA_ATTRIBUTES = [
  "aria-label",
  "aria-expanded",
  "aria-haspopup",
  "aria-current",
  "aria-pressed",
  "aria-keyshortcuts",
] as const;

export const ARIA_PROPERTIES: PropertyDeclarations = Object.fromEntries(
  ARIA_ATTRIBUTES.map((name) => [name, {}]),
);

export const PRESS_PROPERTIES: PropertyDeclarations = {
  disabled: { type: Boolean, reflect: true },
  state: { reflect: true },
  ...ARIA_PROPERTIES,
};

export const PRESS_SHADOW_ROOT_OPTIONS = { ...LitElement.shadowRootOptions, delegatesFocus: true };

/** A component's styles: what is shared, then its own. */
export const pressStyles = (own: string) => unsafeCSS(css + own);

/** Whether the person asked for no motion, kept as it changes, as a query asked in a press may lay out a framed page. */
const motion = matchMedia("(prefers-reduced-motion: reduce)");
let still = motion.matches;
motion.addEventListener("change", (event) => (still = event.matches));

export interface PressOptions {
  /** What a reader meets of it, where what the page says of the element goes. Defaults to `.control`. */
  speaker?: () => Element | null;
  /** What it says of `name` to its control: defaults to the host's own attribute. */
  said?: (name: string) => string | null;
  /** When true, pointer and keyboard activations do not ripple. */
  disabled?: () => boolean;
}

export class PressController implements ReactiveController {
  private readonly host: ReactiveControllerHost & HTMLElement & { renderRoot: HTMLElement | DocumentFragment };
  private readonly options: PressOptions;
  /** Each pointer's ripple not yet moved, and where it was pressed. */
  private placing = new Map<HTMLElement, [number, number]>();
  private measure?: IntersectionObserver;

  constructor(
    host: ReactiveControllerHost & HTMLElement & { renderRoot: HTMLElement | DocumentFragment },
    options: PressOptions = {},
  ) {
    this.host = host;
    this.options = options;
    host.addController(this);
  }

  hostDisconnected() {
    this.measure?.disconnect();
    this.placing.clear();
  }

  /** Read from the element after each render, as a link and a button are two controls, and either may be new. */
  hostUpdated() {
    const control = this.options.speaker ? this.options.speaker() : this.host.renderRoot.querySelector(".control");
    if (!control) return;
    for (const name of ARIA_ATTRIBUTES) {
      const said = this.options.said ? this.options.said(name) : this.host.getAttribute(name);
      if (said === null) control.removeAttribute(name);
      else control.setAttribute(name, said);
    }
  }

  pointed = (event: PointerEvent) => {
    if (event.button === 0 && !this.options.disabled?.()) this.ripple(event.clientX, event.clientY);
  };

  /** A link is pressed by Enter alone, as a button is by Space too. */
  keyed = (event: KeyboardEvent) => {
    if (this.options.disabled?.()) return;
    const presses = event.key === "Enter" || (event.key === " " && !!this.host.renderRoot.querySelector("button"));
    if (presses && !event.repeat) this.ripple();
  };

  /** A ripple from a point of the layer, where it was pressed, or its middle, for a key. A press in the margin that makes
   * it 48 to touch ripples from the nearest edge. None where the person asked for no motion: press.css has none either,
   * but a span would still be left to wait for an animation that never ends.
   *
   * Nothing of the page's layout is read here, as a read in pointerdown, where :active has just changed the style, makes
   * Chrome lay the page out then and again for the frame (crux#191): press.css sizes the ripple and puts it in the
   * middle from the layer's own size, and a pointer's is moved to where it was pressed once the layer's box is known,
   * by an IntersectionObserver, which measures it with the frame's own layout. The ripple is drawn first at scale 0,
   * where it is nothing wherever it is, and moved by `translate`, which lays nothing out. */
  private ripple(x?: number, y?: number) {
    if (still) return;
    const layer = this.host.renderRoot.querySelector<HTMLElement>(".layer")!;
    const ripple = document.createElement("span");
    ripple.className = "ripple";
    ripple.addEventListener("animationend", () => ripple.remove());
    layer.append(ripple);
    if (x === undefined || y === undefined) return;
    this.placing.set(ripple, [x, y]);
    this.measure ??= new IntersectionObserver((entries) => this.place(entries));
    this.measure.observe(layer);
  }

  /** Each ripple waiting moved from the middle of its layer to where it was pressed, as the layer was laid out. */
  private place(entries: IntersectionObserverEntry[]) {
    this.measure!.disconnect();
    const boxes = new Map(entries.map((entry) => [entry.target, entry.boundingClientRect]));
    const from = (point: number, start: number, length: number) => Math.min(Math.max(point - start, 0), length) - length / 2;
    for (const [ripple, [x, y]] of this.placing) {
      const box = boxes.get(ripple.parentElement!);
      if (box) ripple.style.translate = `${from(x, box.left, box.width)}px ${from(y, box.top, box.height)}px`;
    }
    this.placing.clear();
  }
}
