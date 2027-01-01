// What a picker is (crux#217): a controller for a field that holds what is picked from a popover under it, the time
// picker's, and the date picker's after it (crux#218). Its box is the field's own, by renderField in field.ts and its
// parameters, with a mark at its end; it stays typed, its popover a second way in. Its look is picker.css.
//
// What it holds is `value`, as an input's own: the attribute what it starts with and what a form's reset goes back to, and
// the property what it holds now. Its box says it in words, and takes what is typed as Enter is pressed or the box is left.
// Its popover opens on a press of the box and on the Down key, and closes on Escape, a press outside, or the focus leaving
// it, as each picker's own choices say. It is drawn in the top layer, as a popover, so that no parent's `overflow` clips
// it, and placed under the box, or above it where the window has no room below.
//
// It says `input` as what it holds changes, and `change` once, as its popover closes or it is left, where what it holds is
// not what it was as that began: a page that writes on `change` writes once.

import { html, nothing, type PropertyDeclarations, type PropertyValues, type ReactiveController, type ReactiveControllerHost, type TemplateResult } from "lit";
import { FIELD_PROPERTIES, renderField } from "./field.ts";
import type { FormInternalsController } from "./form-internals.ts";
import { PopupController } from "./popup.ts";

export const PICKER_PROPERTIES: PropertyDeclarations = {
  ...FIELD_PROPERTIES,
  open: { type: Boolean, reflect: true },
};

export interface PickerHost extends ReactiveControllerHost, HTMLElement {
  readonly hasUpdated: boolean;
  readonly updateComplete: Promise<boolean>;
  readonly renderRoot: HTMLElement | DocumentFragment;
  label: string | null;
  value: string;
  placeholder: string | null;
  hint: string | null;
  error: string | null;
  required: boolean;
  readonly: boolean;
  disabled: boolean;
  state: "hover" | "focus" | null;
  open: boolean;
}

export interface PickerOptions {
  form: FormInternalsController;
  /** What a value it holds says in its box. */
  said: (value: string) => string;
  /** What was typed, as a value it holds, or null where it says none. */
  read: (typed: string) => string | null;
  /** Whether a value is one it can hold: one that is not holds nothing, as an input's own does. */
  holds: (value: string) => boolean;
  /** The mark at its box's end. */
  mark: () => TemplateResult;
  /** What its popover holds. */
  picks: () => TemplateResult;
  /** What the focus goes to as the Down key opens it. */
  chosen: () => HTMLElement | null;
}

export class PickerController implements ReactiveController {
  private readonly host: PickerHost;
  private readonly options: PickerOptions;
  private readonly popup: PopupController;

  /** What was typed and is not yet taken, shown as it is, as a render under the person's fingers would put back what it holds. */
  private draft: string | null = null;
  /** What it held as the person came to it, or as its popover opened, which `change` is said against. */
  private began: string | null = null;
  private listeners?: AbortController;

  constructor(host: PickerHost, options: PickerOptions) {
    this.host = host;
    this.options = options;
    host.addController(this);
    this.popup = new PopupController(host, {
      isOpen: () => this.host.open,
      content: () => this.floating,
      anchor: () => this.input ?? null,
      trigger: () => this.input ?? null,
      position: {
        side: "bottom",
        align: "start",
        sideOffset: (el) => parseFloat(getComputedStyle(el).getPropertyValue("--_offset")) || 0,
        collisionPadding: 8,
        flip: true,
        shift: true,
      },
      closeOnEscape: true,
      closeOnOutsideClick: true,
      closeOnFocusOut: true,
      onRequestClose: (reason) => {
        if (reason === "focus") {
          this.left();
          return;
        }
        this.host.open = false;
        if (reason === "outside" && !this.host.matches(":focus-within")) this.take();
        this.settle(reason === "escape" || this.host.matches(":focus-within"));
      },
    });
  }

  get input() {
    return this.host.renderRoot?.querySelector<HTMLInputElement>("input.control") ?? undefined;
  }

  /** What the server rendered says what it holds in words: what is in the box as the script takes over is what was typed
   * before it ran only where the person changed it. */
  captureTyped() {
    const box = this.host.shadowRoot?.querySelector<HTMLInputElement>("input.control");
    this.draft = box && box.value !== box.defaultValue ? box.value : null;
  }

  /** Normalizes invalid values and clears any unsubmitted draft when `value` is changed programmatically. */
  willUpdate(changed: PropertyValues) {
    if (changed.has("value")) {
      if (!this.options.holds(this.host.value)) this.host.value = "";
      // A page that sets what it holds puts aside what was typed; what was typed before the script ran is kept.
      if (this.host.hasUpdated) this.draft = null;
    }
  }

  hostConnected() {
    this.listeners?.abort();
    this.listeners = new AbortController();
    const { signal } = this.listeners;
    const root = this.host.renderRoot;
    root.addEventListener("focusin", () => (this.began ??= this.host.value), { signal });
    root.addEventListener(
      "focusout",
      (event) => {
        if (this.host.open) return;
        const next = (event as FocusEvent).relatedTarget as Node | null;
        if (!next || !root.contains(next)) this.left();
      },
      { signal },
    );
    root.addEventListener(
      "click",
      (event) => {
        if ((event.target as Element).closest?.(".box")) this.show();
      },
      { signal },
    );
  }

  hostDisconnected() {
    this.listeners?.abort();
    this.listeners = undefined;
  }

  /** Opens its popover, where it can be changed. */
  show() {
    if (this.host.open || this.still) return;
    this.began ??= this.host.value;
    this.popup.show();
    this.host.open = true;
  }

  /** Closes its popover, where the focus stays: a press outside it takes the focus where it was pressed. */
  close() {
    this.closed(false);
  }

  /** Clears transient draft and open state on form reset. */
  reset() {
    this.draft = null;
    this.host.open = false;
  }

  /** Sets what it holds, from its popover or what was typed, and says `input` where that changed it. */
  pick(value: string) {
    this.draft = null;
    if (value === this.host.value) return;
    this.host.value = value;
    // A form sent at once, as Enter sends it, has it.
    this.options.form.setValue(value);
    this.host.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
  }

  /** Closes its popover from a choice in it, which is the end of picking. */
  picked() {
    this.closed(true);
  }

  render() {
    const host = this.host;
    const named = host.getAttribute("aria-label") || host.label || host.placeholder || nothing;
    return renderField({
      label: host.label,
      placeholder: host.placeholder,
      hint: host.hint,
      error: host.error,
      ariaLabel: host.getAttribute("aria-label"),
      required: host.required,
      readonly: host.readonly,
      disabled: host.disabled || this.options.form.disabled,
      state: host.state,
      value: this.draft ?? this.options.said(host.value),
      autocomplete: "off",
      popup: "dialog",
      expanded: host.open,
      onInput: this.typed,
      onKeyDown: this.keyed,
      end: html`<span class="mark" aria-hidden="true">${this.options.mark()}</span>`,
      trailing: host.open || this.popup.isMounted
        ? html`<div part="popover" class="popover" role="dialog" aria-label=${named} tabindex="-1" popover="manual">${this.options.picks()}</div>`
        : nothing,
    });
  }

  private get still() {
    return this.host.disabled || this.options.form.disabled || this.host.readonly || !!this.host.state;
  }

  private get floating() {
    return this.host.renderRoot?.querySelector<HTMLElement>(".popover") ?? null;
  }

  private typed = (event: Event) => {
    this.draft = (event.target as HTMLInputElement).value;
  };

  private keyed = (event: KeyboardEvent) => {
    if (event.isComposing || this.host.state) return;
    if (event.key === "ArrowDown" && !this.still) {
      event.preventDefault();
      this.take();
      this.show();
      void this.host.updateComplete.then(() => this.options.chosen()?.focus());
    } else if (event.key === "Enter") {
      this.take();
      if (this.host.open) this.closed(true);
      else this.options.form.submit();
    }
  };

  /** What was typed, where it says a value; or else what it held is shown again. Emptied, it holds nothing. */
  private take() {
    if (this.draft === null) return;
    const typed = this.draft.trim();
    const read = typed ? this.options.read(typed) : "";
    this.draft = null;
    if (read !== null) this.pick(read);
    this.host.requestUpdate();
  }

  private closed(back: boolean) {
    if (!this.host.open) return;
    this.popup.close({ returnFocus: back });
    this.host.open = false;
    this.settle(back || this.host.matches(":focus-within"));
  }

  /** The focus has left it: what was typed is taken, its popover closes, and what changed is said. */
  private left() {
    this.take();
    this.popup.close({ returnFocus: false });
    this.host.open = false;
    this.settle(false);
  }

  /** Says `change` where what it holds is not what it was as this began, and begins again where the person is still in it. */
  private settle(here: boolean) {
    if (this.began !== null && this.began !== this.host.value) {
      this.host.dispatchEvent(new Event("change", { bubbles: true, composed: true }));
    }
    this.began = here ? this.host.value : null;
  }
}
