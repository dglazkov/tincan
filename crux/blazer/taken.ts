// What every component shares (crux#147): what the server rendered taken over, whether it is pressed or not.

import type { LitElement } from "lit";

/** What takes the focus: its control, or the checkbox a label of a control holds (crux#209). */
const FOCUSED = '.control:not(label, [tabindex="-1"]), label.control input';

/** The elements that held the focus as they were taken over, for one that holds them in its own shadow root and takes that
 * over after them (crux#386). */
export const hadFocus = new WeakSet<LitElement>();

/** Clears server-rendered shadow children before Lit renders, preserving focus and any pre-upgrade state from `before`. */
export function takeOver(host: LitElement, before?: () => (() => void) | void) {
  const after = before?.();
  const focused = !!host.shadowRoot?.activeElement;
  if (focused) hadFocus.add(host);
  host.shadowRoot?.replaceChildren();
  if (after || focused) {
    void host.updateComplete.then(() => {
      after?.();
      if (focused) host.renderRoot.querySelector<HTMLElement>(FOCUSED)?.focus();
    });
  }
}
