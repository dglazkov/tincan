// The segmented control (crux#171, crux#447): one of a few, one always chosen, a single thumb sliding behind the
// words. With `optional` (crux#224), none may be: no thumb is drawn until a press or a key chooses, and then it comes
// in where it goes. When labels overflow available width, it automatically morphs into a matched-shape 32px pill
// dropdown trigger using SelectPopupController and OverflowSelectController, and morphs back when space opens up.

import { html, LitElement, nothing, type PropertyValues } from "lit";
import { check, checkName, defineElement, DEV } from "./dev.ts";
import { FormInternalsController } from "./form-internals.ts";
import { OverflowSelectController } from "./overflow-select.ts";
import { PRESS_PROPERTIES, PRESS_SHADOW_ROOT_OPTIONS, PressController, pressStyles } from "./press.ts";
import { RovingFocusController } from "./roving-focus.ts";
import popupCss from "./select-popup.css";
import { CHEVRON, renderSelectPopup, type SelectOptionItem, SelectPopupController } from "./select-popup.ts";
import css from "./segmented.css";
import { takeOver } from "./taken.ts";

const DEFAULT_PLACEHOLDER = "Choose an option";

export class BlazerSegmented extends LitElement {
  static formAssociated = true;
  static override shadowRootOptions = PRESS_SHADOW_ROOT_OPTIONS;
  static override styles = pressStyles(popupCss + css);
  static override properties = {
    ...PRESS_PROPERTIES,
    value: { reflect: true },
    optional: { type: Boolean, reflect: true },
  };

  declare disabled: boolean;
  declare state: "hover" | "focus" | "pressed" | null;
  declare value: string | undefined;
  declare optional: boolean;

  private defaultValue: string | null = null;
  private hasConnected = false;

  private readonly watched = new MutationObserver(() => {
    this.overflow.notifyOptionsChanged();
    this.popupCtrl.notifyItemsChanged();
    this.requestUpdate();
  });

  private readonly form = new FormInternalsController(this, {
    getValue: () => this.value ?? null,
    onReset: () => {
      this.value = this.defaultValue ?? undefined;
      this.popupCtrl.close(false);
    },
    onRestore: (state) => {
      this.value = typeof state === "string" ? state : undefined;
    },
  });

  private readonly roving = new RovingFocusController(this, {
    container: () => this.renderRoot.querySelector<HTMLElement>(".track"),
    items: () => [...this.renderRoot.querySelectorAll<HTMLElement>(".control")],
    orientation: "both",
    disabled: () => this.disabled || this.form.disabled || !!this.state,
    activeIndex: () => Math.max(0, this.at),
    onMove: (i) => this.choose(i),
  });

  private readonly popupCtrl = new SelectPopupController(this, {
    getValue: () => this.value ?? "",
    getItems: () => this.items,
    getLabel: () => this.getAttribute("aria-label")?.trim() || DEFAULT_PLACEHOLDER,
    isStill: () => this.disabled || this.form.disabled || !!this.state,
    getTrigger: () => this.trigger,
    onSelect: (_item, index) => this.choose(index),
  });

  private readonly overflow = new OverflowSelectController(this, {
    getOptionCount: () => this.items.length,
    isInlineOverflowing: () =>
      [...this.renderRoot.querySelectorAll<HTMLElement>(".track .label")].some((l) => l.scrollWidth > l.clientWidth + 0.5),
    isSizerOverflowing: () =>
      [...this.renderRoot.querySelectorAll<HTMLElement>(".sizer .sizer-label")].some((l) => l.scrollWidth > l.clientWidth + 0.5),
    onChange: (morphed) => {
      if (!morphed) this.popupCtrl.close(false);
    },
  });

  constructor() {
    super();
    this.disabled = false;
    this.state = null;
    this.optional = false;
    // Registered after overflow/popup so PressController mirrors ARIA onto whichever control just rendered.
    new PressController(this, {
      speaker: () => this.renderRoot.querySelector(".overflow-trigger, .track"),
      said: (name) => {
        if (this.renderRoot.querySelector(".overflow-trigger")) {
          if (name === "aria-haspopup") return "listbox";
          if (name === "aria-expanded") return this.popupCtrl.isOpen ? "true" : "false";
          if (name === "aria-label") return this.getAttribute("aria-label")?.trim() || null;
        }
        return this.getAttribute(name);
      },
    });
  }

  private get trigger(): HTMLButtonElement | null {
    return this.renderRoot?.querySelector<HTMLButtonElement>(".overflow-trigger") ?? null;
  }

  private get items(): SelectOptionItem[] {
    const out: SelectOptionItem[] = [];
    for (const child of this.children) {
      if (child instanceof HTMLOptionElement) {
        out.push({
          value: child.getAttribute("value") !== null ? child.value : child.text,
          label: child.text,
          disabled: child.disabled,
        });
      }
    }
    return out;
  }

  /** The one chosen, or -1 for none, which only `optional` allows. */
  private get at() {
    const items = this.items;
    const at = items.findIndex((item) => item.value === this.value);
    return at < 0 && !this.optional ? 0 : at;
  }

  override connectedCallback() {
    if (!this.hasConnected) {
      this.hasConnected = true;
      this.defaultValue = this.getAttribute("value");
    }
    super.connectedCallback();
    this.watched.observe(this, {
      childList: true,
      subtree: true,
      characterData: true,
      attributes: true,
      attributeFilter: ["value", "disabled"],
    });
  }

  override disconnectedCallback() {
    super.disconnectedCallback();
    this.watched.disconnect();
  }

  protected override createRenderRoot() {
    takeOver(this);
    return super.createRenderRoot();
  }

  protected override firstUpdated() {
    if (DEV) checkName(this, "give it an `aria-label`", () => Boolean(this.getAttribute("aria-label")?.trim()));
  }

  protected override async getUpdateComplete(): Promise<boolean> {
    let result = await super.getUpdateComplete();
    while (this.isUpdatePending) {
      result = await super.getUpdateComplete();
    }
    return result;
  }

  /** What it says of the page's focus: the trigger when morphed, or the active radio when inline. */
  override focus(options?: FocusOptions) {
    if (this.overflow.morphed) {
      this.trigger?.focus(options);
      return;
    }
    this.roving.focus(options);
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

  /** No value, or one that is none of its choices, chooses the first, as one is always chosen; with `optional`, none. */
  protected override willUpdate(changed: PropertyValues) {
    super.willUpdate(changed);
    const items = this.items;
    this.value = items[this.at]?.value;
    if ((this.disabled || this.form.disabled || this.state) && this.popupCtrl.isOpen) {
      this.popupCtrl.close(false);
    }
    if (DEV) {
      check(this, "options:blazer-segmented", () =>
        items.length > 5
          ? `blazer: <blazer-segmented> supports at most 5 options (got ${items.length}); use a select or list for more`
          : null,
      );
    }
  }

  override render() {
    const items = this.items;
    const at = this.at;
    const off = this.disabled || this.form.disabled;

    if (this.overflow.morphed && items.length > 0) {
      const selected = at >= 0 ? items[at] : undefined;
      const ariaLabel = this.getAttribute("aria-label")?.trim();
      const placeholder = ariaLabel || DEFAULT_PLACEHOLDER;
      return html`<button
        class="overflow-trigger"
        type="button"
        role="combobox"
        aria-haspopup="listbox"
        aria-expanded=${this.popupCtrl.isOpen ? "true" : "false"}
        aria-controls=${this.popupCtrl.isMounted ? "listbox" : nothing}
        aria-label=${ariaLabel || nothing}
        aria-readonly=${this.state ? "true" : nothing}
        ?disabled=${off}
        @click=${this.popupCtrl.onTriggerClick}
        @keydown=${this.popupCtrl.onTriggerKeyDown}
      ><span class="target"></span><span class=${selected ? "overflow-label" : "overflow-label is-placeholder"}>${selected ? selected.label : placeholder}</span><span class="overflow-chevron" aria-hidden="true">${CHEVRON}</span></button><div class="sizer" aria-hidden="true">${items.map(
        (item) => html`<span class="sizer-item"><span class="sizer-label">${item.label}</span></span>`,
      )}</div>${renderSelectPopup(this.popupCtrl)}<slot hidden @slotchange=${() => this.requestUpdate()}></slot>`;
    }

    const reach = Math.max(0, at);
    return html`<div part="segmented" class="track" role="radiogroup" data-of=${items.length} data-at=${at < 0 ? nothing : at}><span class="thumb"></span>${items.map(
      (item, i) =>
        html`<button part="choice" class="control" type="button" role="radio" aria-checked=${i === at ? "true" : "false"} tabindex=${i === reach ? 0 : -1} ?disabled=${off} @click=${() => this.choose(i)} @keydown=${this.roving.handleKeyDown}><span class="target"></span><span class="face"><span class="layer"></span><span class="label">${item.label}</span></span></button>`,
    )}</div><slot hidden @slotchange=${() => this.requestUpdate()}></slot>`;
  }

  private choose(i: number) {
    if (this.disabled || this.form.disabled || this.state || i === this.at) return;
    const item = this.items[i];
    if (!item || item.disabled) return;
    this.value = item.value;
    this.form.sync();
    this.dispatchEvent(new Event("change", { bubbles: true, composed: true }));
  }
}

defineElement("blazer-segmented", BlazerSegmented);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-segmented": BlazerSegmented;
  }
}
