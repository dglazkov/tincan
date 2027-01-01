// The tabs (crux#182, crux#447): the sections of a screen, one chosen, shown by a line under its words that slides to
// the tab pressed. When tabs overflow available width, they automatically morph into a matched-shape 48px flat
// bottom-hairline dropdown trigger using SelectPopupController and OverflowSelectController, preserving counts, and
// morph back when space opens up.

import { html, LitElement, nothing, type PropertyValues } from "lit";
import { checkName, defineElement, DEV } from "./dev.ts";
import { OverflowSelectController } from "./overflow-select.ts";
import { PRESS_PROPERTIES, PRESS_SHADOW_ROOT_OPTIONS, PressController, pressStyles } from "./press.ts";
import { RovingFocusController } from "./roving-focus.ts";
import popupCss from "./select-popup.css";
import { CHEVRON, renderSelectPopup, type SelectOptionItem, SelectPopupController } from "./select-popup.ts";
import css from "./tabs.css";
import { takeOver } from "./taken.ts";
import { ms } from "./time.ts";

export class BlazerTabs extends LitElement {
  static override shadowRootOptions = PRESS_SHADOW_ROOT_OPTIONS;
  static override styles = pressStyles(popupCss + css);
  static override properties = {
    ...PRESS_PROPERTIES,
    value: { reflect: true },
  };

  declare disabled: boolean;
  declare state: "hover" | "focus" | "pressed" | null;
  declare value: string | undefined;

  /** Where the indicator was drawn as the choice changed, for the one newly shown to slide from. */
  private from: DOMRect | undefined;
  private sliding: Animation | undefined;
  private readonly watched = new MutationObserver(() => {
    this.overflow.notifyOptionsChanged();
    this.popupCtrl.notifyItemsChanged();
    this.requestUpdate();
  });

  private readonly roving = new RovingFocusController(this, {
    container: () => this.renderRoot.querySelector<HTMLElement>(".list"),
    items: () => [...this.renderRoot.querySelectorAll<HTMLElement>(".control")],
    orientation: "horizontal",
    disabled: () => this.disabled || !!this.state,
    activeIndex: () => this.at,
    onMove: (i) => this.choose(i),
  });

  private readonly popupCtrl = new SelectPopupController(this, {
    getValue: () => this.value ?? "",
    getItems: () => this.items,
    getLabel: () => this.getAttribute("aria-label")?.trim() || "Sections",
    isStill: () => this.disabled || !!this.state,
    getTrigger: () => this.trigger,
    onSelect: (_item, index) => this.choose(index),
  });

  private readonly overflow = new OverflowSelectController(this, {
    getOptionCount: () => this.items.length,
    isInlineOverflowing: () => {
      const list = this.renderRoot.querySelector<HTMLElement>(".list");
      return !!list && list.scrollWidth > list.clientWidth + 0.5;
    },
    isSizerOverflowing: () => {
      const sizer = this.renderRoot.querySelector<HTMLElement>(".sizer");
      return !!sizer && sizer.scrollWidth > sizer.clientWidth + 0.5;
    },
    onChange: (morphed) => {
      this.from = undefined;
      if (morphed) this.sliding?.cancel();
      else this.popupCtrl.close(false);
    },
  });

  constructor() {
    super();
    this.disabled = false;
    this.state = null;
    // Registered after overflow/popup so PressController mirrors ARIA onto whichever control just rendered.
    new PressController(this, {
      speaker: () => this.renderRoot.querySelector(".overflow-trigger, .list"),
      said: (name) => {
        if (this.renderRoot.querySelector(".overflow-trigger")) {
          if (name === "aria-haspopup") return "listbox";
          if (name === "aria-expanded") return this.popupCtrl.isOpen ? "true" : "false";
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
          count: child.dataset.count?.trim() ? child.dataset.count : undefined,
          disabled: child.disabled,
        });
      }
    }
    return out;
  }

  private get at() {
    return Math.max(0, this.items.findIndex((item) => item.value === this.value));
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

  /** Its options, their words and their counts, as a page changes them. */
  override connectedCallback() {
    super.connectedCallback();
    this.watched.observe(this, {
      childList: true,
      subtree: true,
      characterData: true,
      attributes: true,
      attributeFilter: ["value", "data-count", "disabled"],
    });
  }

  override disconnectedCallback() {
    super.disconnectedCallback();
    this.watched.disconnect();
  }

  /** What it says of the page's focus: the trigger when morphed, or the chosen tab when inline. */
  override focus(options?: FocusOptions) {
    if (this.overflow.morphed) {
      this.trigger?.focus(options);
      return;
    }
    this.roving.focus(options);
  }

  /** No value, or one that is none of its tabs, chooses the first, as one is always chosen. Where the choice changes, where
   * the indicator is drawn now is kept, before it is drawn anew. */
  protected override willUpdate(changed: PropertyValues) {
    super.willUpdate(changed);
    if (this.hasUpdated && changed.has("value") && !this.overflow.morphed) {
      this.from ??= this.renderRoot.querySelector('.control[aria-selected="true"] .indicator')?.getBoundingClientRect();
    }
    this.value = this.items[this.at]?.value;
    if ((this.disabled || this.state) && this.popupCtrl.isOpen) {
      this.popupCtrl.close(false);
    }
  }

  override render() {
    const items = this.items;
    const at = this.at;

    if (this.overflow.morphed && items.length > 0) {
      const selected = items[at];
      const ariaLabel = this.getAttribute("aria-label")?.trim();
      return html`<button
        class="overflow-trigger"
        type="button"
        role="combobox"
        aria-haspopup="listbox"
        aria-expanded=${this.popupCtrl.isOpen ? "true" : "false"}
        aria-controls=${this.popupCtrl.isMounted ? "listbox" : nothing}
        aria-label=${ariaLabel || nothing}
        aria-readonly=${this.state ? "true" : nothing}
        ?disabled=${this.disabled}
        @click=${this.popupCtrl.onTriggerClick}
        @keydown=${this.popupCtrl.onTriggerKeyDown}
      ><span class="target"></span><span class="overflow-value"><span class="overflow-label">${selected?.label ?? ""}</span>${selected?.count ? html`<span class="overflow-count">${selected.count}</span>` : nothing}</span><span class="overflow-chevron" aria-hidden="true">${CHEVRON}</span></button><div class="sizer" aria-hidden="true">${items.map(
        (item) => html`<span class="sizer-item"><span class="sizer-words"><span class="sizer-word" data-word=${item.label}>${item.label}</span>${item.count ? html`<span class="sizer-count">${item.count}</span>` : nothing}</span></span>`,
      )}</div>${renderSelectPopup(this.popupCtrl)}`;
    }

    return html`<div part="tabs" class="list" role="tablist">${items.map((item, i) => {
      return html`<button part="tab" class="control" type="button" role="tab" aria-selected=${i === at ? "true" : "false"} tabindex=${i === at ? 0 : -1} ?disabled=${this.disabled} @click=${() => this.choose(i)} @keydown=${this.roving.handleKeyDown}><span class="target"></span><span class="face"><span class="layer"></span><span class="words"><span class="word" data-word=${item.label}>${item.label}</span>${item.count ? html`<span class="count">${item.count}</span>` : nothing}<span class="indicator"></span></span></span></button>`;
    })}</div>`;
  }

  /** The indicator newly shown slides from where the last was drawn, as wide as it was, to its own place and width. */
  protected override updated(changed: PropertyValues) {
    super.updated(changed);
    const from = this.from;
    this.from = undefined;
    if (!from || this.overflow.morphed) return;
    this.sliding?.cancel();
    const shown = this.renderRoot.querySelector<HTMLElement>('.control[aria-selected="true"] .indicator');
    if (!shown || matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    const to = shown.getBoundingClientRect();
    if (from.left === to.left && from.width === to.width) return;
    const style = getComputedStyle(shown);
    this.sliding = shown.animate(
      [
        { left: `${from.left - to.left}px`, width: `${from.width}px` },
        { left: "0px", width: "100%" },
      ],
      {
        duration: ms(style.getPropertyValue("--blazer-motion-duration-slide")),
        easing: style.getPropertyValue("--blazer-motion-easing-quick").trim(),
      },
    );
  }

  private choose(i: number) {
    if (this.disabled || this.state || i === this.at) return;
    const item = this.items[i];
    if (!item || item.disabled) return;
    this.value = item.value;
    this.dispatchEvent(new Event("change", { bubbles: true, composed: true }));
  }
}

defineElement("blazer-tabs", BlazerTabs);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-tabs": BlazerTabs;
  }
}
