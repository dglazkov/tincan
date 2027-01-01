// Shared link-or-button rendering and async pending state (crux#160, crux#278, crux#285): the button, the icon button,
// the floating action, and the list row. With an `href` it is a real link; with `submit` it sends the form it is in.

import { html, nothing, type PropertyDeclarations, type ReactiveControllerHost, type TemplateResult } from "lit";
import { PendingAnnouncer } from "./announce.ts";
import type { PressController } from "./press.ts";

const ALLOWED_SCHEMES = new Set(["http", "https", "mailto", "tel"]);

/** Returns a trimmed `href` when its scheme is allowed or relative, or `null` for disallowed/control-char URLs. */
export function safeHref(href: string | null | undefined): string | null {
  if (href == null) return null;
  const trimmed = href.replace(/^[ \t\n\r\f]+|[ \t\n\r\f]+$/g, "");
  if (!trimmed || /[\x00-\x1f\x7f]/.test(trimmed)) return null;
  if (trimmed.startsWith("//") || trimmed.startsWith("/\\") || trimmed.startsWith("\\")) return null;
  const delim = trimmed.search(/[/?#\\]/);
  const beforeDelim = delim >= 0 ? trimmed.slice(0, delim) : trimmed;
  const colon = beforeDelim.indexOf(":");
  if (colon >= 0 && !ALLOWED_SCHEMES.has(beforeDelim.slice(0, colon).toLowerCase())) return null;
  return trimmed;
}

export const LINK_PROPERTIES: PropertyDeclarations = {
  href: { reflect: true },
  target: { reflect: true },
};

export const ACTION_PROPERTIES: PropertyDeclarations = {
  ...LINK_PROPERTIES,
  submit: { type: Boolean, reflect: true },
  pending: { type: Boolean, reflect: true },
  pendingAnnouncement: { attribute: "pending-announcement", reflect: true },
};

export interface PendingActionHost extends ReactiveControllerHost, HTMLElement {
  pending: boolean;
  pendingAnnouncement: string | null;
}

function isPromiseLike(value: unknown): value is PromiseLike<unknown> {
  return (
    value !== null &&
    (typeof value === "object" || typeof value === "function") &&
    typeof (value as PromiseLike<unknown>).then === "function"
  );
}

/** Tracks an in-flight async action on a blazer action control and manages its delayed polite announcement. */
export class PendingActionController {
  private readonly host: PendingActionHost;
  private readonly announcer: PendingAnnouncer;

  constructor(host: PendingActionHost) {
    this.host = host;
    this.announcer = new PendingAnnouncer(
      host,
      () => host.pending,
      () => host.pendingAnnouncement,
    );
    host.addEventListener("click", this.blockClick, true);
  }

  private blockClick = (event: Event) => {
    if (!this.host.pending) return;
    event.preventDefault();
    event.stopImmediatePropagation();
  };

  /** Runs `task`, setting `pending = true` while a returned Promise is in flight and ignoring concurrent calls. */
  async run(task: () => unknown) {
    if (this.host.pending) return undefined;
    const result = task();
    if (!isPromiseLike(result)) return result;
    this.host.pending = true;
    this.announcer.sync();
    try {
      return await result;
    } finally {
      this.host.pending = false;
      this.announcer.sync();
    }
  }
}

/** Renders the centered turning ring while an action control is pending. */
export function pendingRing(pending: boolean) {
  return pending ? html`<span class="spinner" aria-hidden="true"><span class="ring"></span></span>` : nothing;
}

export interface ActionRenderOptions {
  part: "button" | "row";
  href: string | null;
  target: string | null;
  disabled: boolean;
  pending?: boolean;
  submit?: boolean;
  press: PressController;
  host: HTMLElement;
  content: TemplateResult;
}

/** Renders either a real link (`<a>`) or a real `<button>`, sharing ripple handlers, pending guards, and form submission. */
export function renderAction({
  part,
  href,
  target,
  disabled,
  pending = false,
  submit,
  press,
  host,
  content,
}: ActionRenderOptions): TemplateResult {
  const validHref = safeHref(href);
  const isLink = validHref !== null && !disabled;
  const onKeyDown = (event: KeyboardEvent) => {
    if (pending && (event.key === "Enter" || (event.key === " " && !isLink))) {
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    press.keyed(event);
  };
  const onKeyUp = pending
    ? (event: KeyboardEvent) => {
        if (event.key === " " && !isLink) {
          event.preventDefault();
          event.stopPropagation();
        }
      }
    : nothing;
  /** A button in a shadow root sends no form of its own, so it asks the form to. */
  const clicked = (event: MouseEvent) => {
    if (pending || disabled) {
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    if (submit) host.closest("form")?.requestSubmit();
  };
  const busy = pending ? "true" : nothing;
  // Static branches keep attribute order (`part` before `class`) identical to server-rendered HTML.
  if (isLink) {
    return part === "row"
      ? html`<a part="row" class="control" href=${validHref} target=${target ?? nothing} aria-busy=${busy} aria-disabled=${busy} @pointerdown=${press.pointed} @keydown=${onKeyDown} @click=${clicked}>${content}</a>`
      : html`<a part="button" class="control" href=${validHref} target=${target ?? nothing} aria-busy=${busy} aria-disabled=${busy} @pointerdown=${press.pointed} @keydown=${onKeyDown} @click=${clicked}>${content}</a>`;
  }
  // Disabled, it goes nowhere: a link has no such state.
  return part === "row"
    ? html`<button part="row" class="control" type="button" ?disabled=${disabled} aria-busy=${busy} aria-disabled=${busy} @pointerdown=${press.pointed} @keydown=${onKeyDown} @keyup=${onKeyUp} @click=${clicked}>${content}</button>`
    : html`<button part="button" class="control" type="button" ?disabled=${disabled} aria-busy=${busy} aria-disabled=${busy} @pointerdown=${press.pointed} @keydown=${onKeyDown} @keyup=${onKeyUp} @click=${clicked}>${content}</button>`;
}
