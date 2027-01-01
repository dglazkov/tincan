// The snackbar (crux#192): the result of what the person just did, in one line of words on the inverse surface, with at
// most one action and a close button. Its look is snackbar.css, and src/lib.rs renders it on the server, as chip.ts says of
// the chip. It is placed by the page, as the board floats it above its bottom bar: it has no position of its own.
//
// One element shows one message at a time. `show(words, {kind, action})` puts the message in it, replacing the one showing:
// its words as its text, and its action as a subtle button with `slot="action"`, as a page writes one in its HTML. A done
// one goes by itself after `--blazer-snackbar-time`, timed by the page's own clock, `setTimeout`, from its show; a failed
// one stays until it is closed. It says `close` as it goes, with why in its detail, and `action` as its action is pressed,
// once it has gone, so that a page's answer may show another.

import { html, LitElement, unsafeCSS, type PropertyValues } from "lit";
import "./button.ts";
import "./icon-button.ts";
import { defineElement } from "./dev.ts";
import float from "./float.css";
import { registerPersistentLayer } from "./layers.ts";
import { animateOut } from "./presence.ts";
import css from "./snackbar.css";
import { takeOver } from "./taken.ts";
import { ms } from "./time.ts";

export type SnackbarKind = "done" | "failed";

/** Why it went: its time ran out, Close was pressed, its action was, or the page closed it. */
export type SnackbarGone = "time" | "close" | "action" | "page";

export class BlazerSnackbar extends LitElement {
  static override styles = unsafeCSS(float + css);
  static override properties = {
    kind: { reflect: true },
    open: { type: Boolean, reflect: true },
  };

  /** Done where it says none. */
  declare kind: SnackbarKind | null;
  /** Whether it is showing. */
  declare open: boolean;

  private going: ReturnType<typeof setTimeout> | undefined;
  private unregisterLayer?: () => void;
  private cancelExit?: () => void;
  private pendingAction?: HTMLElement & { pending?: boolean; updateComplete?: Promise<boolean> };
  private pendingObserver?: MutationObserver;

  constructor() {
    super();
    this.kind = null;
    this.open = false;
  }

  protected override createRenderRoot() {
    takeOver(this);
    return super.createRenderRoot();
  }

  /** Shows `words`, with an action's word where it has one, in place of what it showed. */
  show(words: string, { kind = "done", action }: { kind?: SnackbarKind; action?: string } = {}) {
    this.stopExit();
    this.clearPendingAction();
    const said: Node[] = [document.createTextNode(words)];
    if (action) {
      const button = document.createElement("blazer-button");
      button.setAttribute("kind", "subtle");
      button.slot = "action";
      button.textContent = action;
      said.push(button);
    }
    this.replaceChildren(...said);
    this.kind = kind;
    this.open = true;
    this.timed();
  }

  /** Takes it away, saying `close`, where it is showing. */
  close() {
    this.gone("page");
  }

  override connectedCallback() {
    super.connectedCallback();
    this.syncLayer();
    if (this.hasUpdated) this.timed();
  }

  override disconnectedCallback() {
    super.disconnectedCallback();
    this.unregisterLayer?.();
    this.unregisterLayer = undefined;
    clearTimeout(this.going);
    this.going = undefined;
    this.clearPendingAction();
    this.stopExit();
  }

  override render() {
    const role = this.kind === "failed" ? "alert" : "status";
    return html`<div part="snackbar" class="snackbar"><svg class="mark" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" aria-hidden="true"><circle cx="12" cy="12" r="9"></circle><path d="M12 7v6M12 16.5h.01"></path></svg><span class="words" role=${role}><slot></slot></span><slot name="action" @click=${this.acted}></slot><blazer-icon-button class="close" part="close" kind="subtle" label="Close" @click=${() => this.gone("close")}><svg slot="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" aria-hidden="true"><path d="M6 6l12 12M18 6 6 18"></path></svg></blazer-icon-button></div>`;
  }

  /** Where it opens, or its kind changes, its time starts again: a done one's from now, and a failed one has none. */
  protected override updated(changed: PropertyValues) {
    super.updated(changed);
    if (changed.has("open")) {
      this.syncLayer();
      if (!this.open && changed.get("open") === true) {
        this.startExit();
      } else if (this.open) {
        this.stopExit();
      }
    }
    if (changed.has("open") || changed.has("kind")) this.timed();
  }

  private stopExit() {
    this.cancelExit?.();
    this.cancelExit = undefined;
    this.removeAttribute("data-exiting");
  }

  private startExit() {
    this.stopExit();
    const box = this.shadowRoot?.querySelector<HTMLElement>(".snackbar");
    if (!box || !this.isConnected) return;
    this.setAttribute("data-exiting", "");
    this.cancelExit = animateOut(box, () => {
      this.cancelExit = undefined;
      this.removeAttribute("data-exiting");
    });
  }

  private syncLayer() {
    if (this.open && this.isConnected) {
      this.unregisterLayer ??= registerPersistentLayer(this);
    } else {
      this.unregisterLayer?.();
      this.unregisterLayer = undefined;
    }
  }

  private timed() {
    clearTimeout(this.going);
    this.going = undefined;
    if (!this.open || this.kind === "failed" || !this.isConnected || this.pendingAction) return;
    const time = ms(getComputedStyle(this).getPropertyValue("--_time") || "6s");
    this.going = setTimeout(() => this.gone("time"), time);
  }

  private clearPendingAction() {
    this.pendingAction = undefined;
    this.pendingObserver?.disconnect();
    this.pendingObserver = undefined;
  }

  private acted(event: Event) {
    if (!this.open) return;
    const target = event.target as HTMLElement | null;
    const button = target?.closest?.('[slot="action"]') as (HTMLElement & { pending?: boolean; updateComplete?: Promise<boolean> }) | null;
    if (button && button.pending) {
      clearTimeout(this.going);
      this.going = undefined;
      this.watchPendingAction(button);
      return;
    }
    this.finishAction();
  }

  private finishAction() {
    if (!this.open) return;
    this.gone("action");
    this.dispatchEvent(new Event("action", { bubbles: true, composed: true }));
  }

  private async watchPendingAction(button: HTMLElement & { pending?: boolean; updateComplete?: Promise<boolean> }) {
    this.clearPendingAction();
    this.pendingAction = button;
    const settle = () => {
      queueMicrotask(() => {
        if (this.pendingAction !== button || !this.open || !this.isConnected || !button.isConnected || button.pending) return;
        this.clearPendingAction();
        this.finishAction();
      });
    };
    await button.updateComplete;
    if (this.pendingAction !== button || !this.open || !this.isConnected) return;
    if (!button.pending) {
      settle();
      return;
    }
    this.pendingObserver = new MutationObserver(() => {
      if (!button.pending) settle();
    });
    this.pendingObserver.observe(button, { attributes: true, attributeFilter: ["pending"] });
  }

  private gone(why: SnackbarGone) {
    if (!this.open) return;
    this.clearPendingAction();
    clearTimeout(this.going);
    this.going = undefined;
    this.open = false;
    this.dispatchEvent(new CustomEvent("close", { bubbles: true, composed: true, detail: { why } }));
  }
}

defineElement("blazer-snackbar", BlazerSnackbar);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-snackbar": BlazerSnackbar;
  }
}
