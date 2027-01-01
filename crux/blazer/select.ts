// Adaptive select (crux#296, crux#447): a dropdown trigger reading `--blazer-field-*` parameters that adapts between
// an anchored top-layer popover on desktop and a modal bottom sheet on phones (<= 600px), and between a plain list
// below `threshold` (default 8) and a pinned type-as-you-go finder at or above `threshold`. Options come from light-DOM
// `<option>` and `<optgroup>` children, with optional `data-description`, `data-count`, and `<template data-icon="NAME">` icons.

import { html, LitElement, nothing, type PropertyValues, unsafeCSS } from "lit";
import { guard } from "lit/directives/guard.js";
import { checkName, defineElement, DEV } from "./dev.ts";
import field from "./field.css";
import { FIELD_PROPERTIES } from "./field.ts";
import float from "./float.css";
import { FormInternalsController } from "./form-internals.ts";
import popupCss from "./select-popup.css";
import {
  CHEVRON,
  DEFAULT_THRESHOLD,
  renderSelectPopup,
  type SelectOptionItem,
  SelectPopupController,
} from "./select-popup.ts";
import css from "./select.css";
import { takeOver } from "./taken.ts";

const DEFAULT_PLACEHOLDER = "Choose an option";

export class BlazerSelect extends LitElement {
  static formAssociated = true;
  static override shadowRootOptions = { ...LitElement.shadowRootOptions, delegatesFocus: true };
  static override styles = unsafeCSS(field + float + popupCss + css);
  static override properties = {
    ...FIELD_PROPERTIES,
    open: { type: Boolean, reflect: true },
    threshold: { type: Number },
    domVersion: { state: true },
  };

  declare label: string | null;
  declare value: string;
  declare placeholder: string | null;
  declare hint: string | null;
  declare error: string | null;
  declare required: boolean;
  declare readonly: boolean;
  declare disabled: boolean;
  declare state: "hover" | "focus" | null;
  /** Whether the dropdown or phone sheet is open. */
  declare open: boolean;
  /** Minimum number of options that triggers the built-in finder (`0` always shows it). */
  declare threshold: number;
  declare private domVersion: number;

  private hasConnected = false;
  private readonly watched = new MutationObserver(() => {
    this.domVersion++;
    this.popupCtrl.notifyItemsChanged();
    this.requestUpdate();
  });

  private readonly form = new FormInternalsController(this, {
    getValue: () => this.value,
    onReset: () => {
      this.value = this.defaultValue();
      this.close(false);
    },
    onRestore: (state) => {
      if (typeof state === "string") this.value = state;
    },
    getValidity: () => {
      if (this.required && !this.value) {
        return {
          flags: { valueMissing: true },
          message: "Please select an item in the list.",
          anchor: this.trigger ?? undefined,
        };
      }
      return { flags: {} };
    },
  });

  private readonly popupCtrl = new SelectPopupController(this, {
    getValue: () => this.value,
    getItems: () => this.items,
    getLabel: () => this.getAttribute("aria-label") || this.label || (this.placeholder ?? DEFAULT_PLACEHOLDER),
    isStill: () => this.still,
    getTrigger: () => this.trigger,
    getThreshold: () => this.threshold,
    renderIcon: (name, cls) => this.renderClonedIcon(name, cls),
    onSelect: (item) => this.applySelection(item),
    onOpenChange: (open) => {
      if (this.open !== open) this.open = open;
    },
  });

  constructor() {
    super();
    this.label = null;
    this.value = "";
    this.placeholder = DEFAULT_PLACEHOLDER;
    this.hint = null;
    this.error = null;
    this.required = false;
    this.readonly = false;
    this.disabled = false;
    this.state = null;
    this.open = false;
    this.threshold = DEFAULT_THRESHOLD;
    this.domVersion = 0;
  }

  private get trigger(): HTMLButtonElement | null {
    return this.renderRoot?.querySelector<HTMLButtonElement>("button.control") ?? null;
  }

  private get still(): boolean {
    return this.disabled || this.form.disabled || this.readonly || !!this.state;
  }

  private get items(): SelectOptionItem[] {
    const out: SelectOptionItem[] = [];
    const readOption = (opt: HTMLOptionElement, group: string, groupDisabled: boolean): SelectOptionItem => ({
      value: opt.getAttribute("value") !== null ? opt.value : (opt.textContent ?? "").trim(),
      label: (opt.textContent ?? "").trim(),
      description: opt.dataset.description ?? "",
      group,
      icon: opt.dataset.icon ?? "",
      count: opt.dataset.count?.trim() ? opt.dataset.count : undefined,
      disabled: opt.disabled || groupDisabled,
      selectedAttr: opt.hasAttribute("selected"),
    });
    for (const child of this.children) {
      if (child instanceof HTMLOptGroupElement) {
        const groupLabel = child.getAttribute("label") ?? "";
        const groupDisabled = child.hasAttribute("disabled");
        for (const sub of child.children) {
          if (sub instanceof HTMLOptionElement) out.push(readOption(sub, groupLabel, groupDisabled));
        }
      } else if (child instanceof HTMLOptionElement) {
        out.push(readOption(child, "", false));
      }
    }
    return out;
  }

  private defaultValue(): string {
    return this.getAttribute("value") ?? this.items.find((o) => o.selectedAttr)?.value ?? "";
  }

  private findIconTemplate(name: string): HTMLTemplateElement | null {
    if (!name) return null;
    for (const child of this.children) {
      if (child instanceof HTMLTemplateElement && child.getAttribute("data-icon") === name) {
        return child;
      }
    }
    return null;
  }

  private renderClonedIcon(name: string, cls: string): unknown {
    return guard([name, this.domVersion], () => {
      const tmpl = this.findIconTemplate(name);
      if (!tmpl) return nothing;
      return html`<span class=${cls} aria-hidden="true">${tmpl.content.cloneNode(true)}</span>`;
    });
  }

  override connectedCallback() {
    super.connectedCallback();
    if (!this.hasConnected) {
      this.hasConnected = true;
      if (!this.hasAttribute("value") && this.value === "") {
        const selected = this.items.find((o) => o.selectedAttr);
        if (selected) this.value = selected.value;
      }
    }
    this.watched.observe(this, {
      childList: true,
      subtree: true,
      characterData: true,
      attributes: true,
      attributeFilter: ["value", "label", "disabled", "selected", "data-description", "data-icon", "data-count"],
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
    if (DEV) {
      checkName(
        this,
        "give it a `label` or `aria-label`",
        () =>
          Boolean(
            this.label?.trim() ||
              this.getAttribute("aria-label")?.trim() ||
              (this.placeholder?.trim() && (this.hasAttribute("placeholder") || this.placeholder !== DEFAULT_PLACEHOLDER)),
          ),
      );
    }
  }

  protected override willUpdate(changed: PropertyValues) {
    super.willUpdate(changed);
    this.open = this.popupCtrl.syncExternalOpen(this.open, changed.has("open"));
  }

  /** Opens the option list or bottom sheet. */
  show() {
    this.popupCtrl.show();
  }

  /** Closes the option list or bottom sheet. */
  close(returnFocus = false) {
    this.popupCtrl.close(returnFocus);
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

  private applySelection(item: SelectOptionItem) {
    if (item.disabled || this.still) return;
    const prev = this.value;
    this.value = item.value;
    this.form.setValue(item.value);
    if (prev !== item.value) {
      this.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
      this.dispatchEvent(new Event("change", { bubbles: true, composed: true }));
    }
  }

  override render() {
    const all = this.items;
    const selected = this.value ? all.find((item) => item.value === this.value) : undefined;
    const placeholder = this.placeholder ?? DEFAULT_PLACEHOLDER;
    const note = this.error || this.hint;
    const said = note ? "note" : nothing;
    const wrong = this.error ? "true" : nothing;
    const ariaLabel = this.getAttribute("aria-label");
    const labelledBy = !ariaLabel && this.label ? "label" : nothing;
    const computedAriaLabel = ariaLabel || (!this.label ? placeholder : nothing);
    const off = this.disabled || this.form.disabled;
    const still = this.readonly || !!this.state;
    const mounted = this.popupCtrl.isMounted;
    const count = selected?.count;

    return html`<label class="field">${this.label ? html`<span class="label" id="label">${this.label}</span>` : nothing}<span class="box"><span class="target"></span><button
      part="field"
      class="control"
      type="button"
      role="combobox"
      aria-haspopup="listbox"
      aria-expanded=${this.open ? "true" : "false"}
      aria-controls=${mounted ? "listbox" : nothing}
      aria-labelledby=${labelledBy}
      aria-label=${computedAriaLabel}
      aria-describedby=${said}
      aria-invalid=${wrong}
      aria-required=${this.required ? "true" : nothing}
      aria-readonly=${still ? "true" : nothing}
      ?disabled=${off}
      @click=${this.popupCtrl.onTriggerClick}
      @keydown=${this.popupCtrl.onTriggerKeyDown}
    ><span class="value">${selected?.icon ? this.renderClonedIcon(selected.icon, "trigger-icon") : nothing}<span class=${selected ? "value-text" : "value-text is-placeholder"}>${selected ? selected.label : placeholder}</span>${count ? html`<span class="trigger-count">${count}</span>` : nothing}</span><span class="mark" aria-hidden="true">${CHEVRON}</span></button></span></label>${note ? html`<span class="note" id="note">${note}</span>` : nothing}${renderSelectPopup(this.popupCtrl)}`;
  }
}

defineElement("blazer-select", BlazerSelect);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-select": BlazerSelect;
  }
}
