// Form association (crux#278): wraps ElementInternals value syncing, reset, disabled, state restore, and validity
// syncing for form-associated custom elements (field, switch, checkbox, segmented, and pickers).

import type { ReactiveController, ReactiveControllerHost } from "lit";

export interface FormValidity {
  flags?: ValidityStateFlags;
  message?: string;
  anchor?: HTMLElement;
}

export interface FormInternalsOptions {
  /** Current value submitted to FormData (`null` omits the control). */
  getValue: () => File | string | FormData | null;
  /** Called by `formResetCallback` to restore the default value or checkedness. */
  onReset: () => void;
  /** Called by `formStateRestoreCallback` when the browser restores form state. */
  onRestore?: (state: File | string | FormData | null) => void;
  /** Optional native constraint validation source (e.g. an inner `<input>` or `<textarea>`). */
  getValidity?: () => FormValidity | undefined;
}

/** Whether an ancestor `<fieldset disabled>` disables `host` (exempting its first `<legend>` child). */
function disabledByFieldset(host: HTMLElement): boolean {
  for (let el = host.parentElement; el; el = el.parentElement) {
    if (el instanceof HTMLFieldSetElement && el.disabled) {
      const legend = [...el.children].find((child) => child instanceof HTMLLegendElement);
      if (!legend || !legend.contains(host)) return true;
    }
  }
  return false;
}

export class FormInternalsController implements ReactiveController {
  readonly internals: ElementInternals;
  /** Disabled by an ancestor `<fieldset disabled>`, independent of the element's own `disabled` property. */
  disabled = false;

  private readonly host: ReactiveControllerHost & HTMLElement;
  private readonly options: FormInternalsOptions;

  constructor(host: ReactiveControllerHost & HTMLElement, options: FormInternalsOptions) {
    this.host = host;
    this.options = options;
    this.internals = host.attachInternals();
    host.addController(this);
  }

  hostUpdated() {
    this.sync();
    // An element enabled again inside a fieldset already disabled is told nothing, as it was disabled all along: what fences
    // it is read again as its own `disabled` is reflected (crux#485).
    const fenced = disabledByFieldset(this.host);
    if (fenced !== this.disabled) {
      this.disabled = fenced;
      queueMicrotask(() => this.host.requestUpdate());
    }
  }

  /** Syncs the current form value and constraint validity to `ElementInternals`. */
  sync() {
    this.internals.setFormValue(this.options.getValue());
    const validity = this.options.getValidity?.();
    if (validity) {
      this.internals.setValidity(validity.flags ?? {}, validity.message, validity.anchor);
    }
  }

  /** Sets an immediate form value before the next update (for synchronous `requestSubmit()`). */
  setValue(value: File | string | FormData | null) {
    this.internals.setFormValue(value);
  }

  /** Submits the associated form, if any. */
  submit() {
    this.internals.form?.requestSubmit();
  }

  reset() {
    this.options.onReset();
  }

  /** Tracks fieldset-driven disabling only; own `[disabled]` reflection runs after render() and would lag behind `host.disabled`. */
  setDisabled(disabled: boolean) {
    const next = disabled && disabledByFieldset(this.host);
    if (next === this.disabled) return;
    this.disabled = next;
    if ((this.host as { isUpdatePending?: boolean }).isUpdatePending) {
      queueMicrotask(() => this.host.requestUpdate());
    } else {
      this.host.requestUpdate();
    }
  }

  restore(state: File | string | FormData | null) {
    this.options.onRestore?.(state);
  }
}
