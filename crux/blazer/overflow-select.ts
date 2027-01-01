// Shared host-only overflow controller (crux#445, crux#447): observes ONLY the host element via ResizeObserver
// (never parentElement), document.fonts.ready, and option updates, switching between the inline layout and a
// matched-shape dropdown trigger without oscillation.

import type { ReactiveController, ReactiveControllerHost } from "lit";

export interface OverflowSelectOptions {
  /** Number of options; never morph when 0. */
  getOptionCount: () => number;
  /** Ground-truth overflow measurement on the live inline layout. */
  isInlineOverflowing: () => boolean;
  /** Ground-truth overflow measurement on the hidden in-flow sizer (with 1px hysteresis). */
  isSizerOverflowing: () => boolean;
  /** Called whenever morphed state changes. */
  onChange?: (morphed: boolean) => void;
}

export class OverflowSelectController implements ReactiveController {
  private readonly host: ReactiveControllerHost & HTMLElement;
  private readonly options: OverflowSelectOptions;
  private _morphed = false;
  private observer?: ResizeObserver;
  private disposed = false;
  private justMorphed = false;
  private optionsDirty = false;

  constructor(host: ReactiveControllerHost & HTMLElement, options: OverflowSelectOptions) {
    this.host = host;
    this.options = options;
    host.addController(this);
  }

  get morphed(): boolean {
    return this._morphed;
  }

  /** Marks that light-DOM options or counts changed so the next update re-evaluates overflow. */
  notifyOptionsChanged() {
    this.optionsDirty = true;
  }

  hostConnected() {
    this.disposed = false;
    this.observer = new ResizeObserver(() => this.measure("resize"));
    this.observer.observe(this.host);
    void document.fonts?.ready?.then(() => {
      if (!this.disposed && this.host.isConnected) this.measure("fonts");
    });
  }

  hostDisconnected() {
    this.disposed = true;
    this.observer?.disconnect();
    this.observer = undefined;
    this.justMorphed = false;
    this.optionsDirty = false;
  }

  hostUpdated() {
    const dirty = this.optionsDirty;
    this.optionsDirty = false;
    if (this.justMorphed && !dirty) {
      this.justMorphed = false;
      return;
    }
    this.justMorphed = false;
    this.measure("updated");
  }

  private measure(source: "resize" | "fonts" | "updated") {
    if (this.disposed || !this.host.isConnected) return;
    const count = this.options.getOptionCount();
    let next = false;
    if (count > 0 && this.host.clientWidth > 0) {
      next = this._morphed ? this.options.isSizerOverflowing() : this.options.isInlineOverflowing();
    }
    if (next === this._morphed) return;
    if (source === "updated" && !this._morphed && next) {
      this.justMorphed = true;
    }
    this._morphed = next;
    this.options.onChange?.(next);
    this.host.requestUpdate();
  }
}
