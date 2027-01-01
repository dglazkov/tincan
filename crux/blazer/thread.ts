// The thread (crux#386): what is said in a conversation, one message after another, with who is there above it and a
// composer under it. Its messages are the page's own `blazer-message`s; the thread keeps the reader's place among them,
// tells a reader what comes in, and holds the words being written. Held to a height, its feed scrolls between the other
// two. Its look is thread.css, and src/lib.rs renders it on the server, as chip.ts says of the chip.

import { html, LitElement, nothing, type PropertyValues, unsafeCSS } from "lit";
import { announce } from "./announce.ts";
import "./badge.ts";
import type { BlazerBadge } from "./badge.ts";
import "./button.ts";
import { checkName, defineElement, DEV } from "./dev.ts";
import "./field.ts";
import type { BlazerField } from "./field.ts";
import "./message.ts";
import type { BlazerMessage } from "./message.ts";
import { hadFocus, takeOver } from "./taken.ts";
import css from "./thread.css";

/** What `send` says: the words, with no space around them. */
export interface ThreadSend {
  words: string;
}

/** How near the feed's end still counts as at it. */
const NEAR = 24;

const READONLY_NOTE = "You can read this thread, but you can't write in it.";

export class BlazerThread extends LitElement {
  static override styles = unsafeCSS(css);
  static override properties = {
    label: { reflect: true },
    who: { reflect: true },
    status: { reflect: true },
    statusKind: { attribute: "status-kind", reflect: true },
    empty: { reflect: true },
    working: { reflect: true },
    value: {},
    placeholder: { reflect: true },
    sending: { type: Boolean, reflect: true },
    error: { reflect: true },
    readonly: { type: Boolean, reflect: true },
    note: { reflect: true },
    fresh: { state: true },
    scrolls: { state: true },
  };

  /** What the thread is, over its messages and to a reader: "Pip's thread". */
  declare label: string | null;
  /** Who else is there, as the page names them: "Collaborator". */
  declare who: string | null;
  /** How it stands, in a badge: "Ready". With none, and something working, it says Working. */
  declare status: string | null;
  /** The badge's kind. */
  declare statusKind: BlazerBadge["kind"];
  /** What its feed says while it holds no message. */
  declare empty: string | null;
  /** What another is doing now, as a working message at the feed's end: "Collaborator is lifting the hood". */
  declare working: string | null;
  /** The words being written. They stay until the page takes them away. */
  declare value: string;
  /** What the composer is called, and shows with nothing in it. "Message" where it says none. */
  declare placeholder: string | null;
  /** Whether what was sent is still on its way: the words stay as they are, and nothing else is sent. */
  declare sending: boolean;
  /** Why what was sent was not kept, in the page's words. */
  declare error: string | null;
  /** Whether the person reading may not write in it. */
  declare readonly: boolean;
  /** What stands in the composer's place while they may not. */
  declare note: string | null;
  /** Whether a message came in under what is in view. */
  declare private fresh: boolean;
  /** Whether its feed is longer than its room. */
  declare private scrolls: boolean;

  /** Whether the feed keeps to its end as it grows: until the person scrolls up from it, and again once they are back. */
  private following = true;
  private top = 0;
  private last: Element | null = null;
  private count = 0;
  private readonly sized = new ResizeObserver(() => this.settle());

  constructor() {
    super();
    this.label = null;
    this.who = null;
    this.status = null;
    this.statusKind = null;
    this.empty = null;
    this.working = null;
    this.value = "";
    this.placeholder = null;
    this.sending = false;
    this.error = null;
    this.readonly = false;
    this.note = null;
    this.fresh = false;
    this.scrolls = false;
  }

  private get feed() {
    return this.renderRoot?.querySelector<HTMLElement>(".feed") ?? null;
  }

  private get field() {
    return this.renderRoot?.querySelector<BlazerField>(".field") ?? null;
  }

  /** The messages, and whatever else the page put among them. */
  private get messages() {
    return [...this.children].filter((child) => !child.slot);
  }

  /** Whether the focus is in the composer, or in what goes with the words. */
  private writing() {
    const root = this.getRootNode() as Document | ShadowRoot;
    return !!this.shadowRoot?.activeElement?.closest(".composer") || !!root.activeElement?.closest('blazer-thread > [slot="with"]');
  }

  private holds(name: "action" | "with") {
    return [...this.children].some((child) => child.slot === name);
  }

  override connectedCallback() {
    super.connectedCallback();
    if (this.hasUpdated) this.observe();
  }

  override disconnectedCallback() {
    super.disconnectedCallback();
    this.sized.disconnect();
  }

  /** What was typed before the script ran is the person's: the field within has it, as it was taken over first. */
  protected override createRenderRoot() {
    const typed = this.shadowRoot?.querySelector<BlazerField>(".field");
    const focused = !!typed && hadFocus.has(typed);
    takeOver(this, () => {
      if (!typed) return;
      this.value = typed.value;
      if (focused) return () => void this.field?.updateComplete.then(() => this.field?.focus());
    });
    return super.createRenderRoot();
  }

  protected override willUpdate(changed: PropertyValues) {
    // The composer goes while it can't be written in, and a focus in it goes to what is left to read.
    if (changed.has("readonly") && this.readonly && this.writing()) {
      void this.updateComplete.then(() => this.feed?.focus({ preventScroll: true }));
    }
  }

  protected override firstUpdated() {
    if (DEV) checkName(this, "give it a `label`", () => Boolean(this.label?.trim()));
    this.observe();
  }

  protected override updated(changed: PropertyValues) {
    // The line itself is busy, as what is being written is not read out before it is whole, so it is said once here.
    if (changed.has("working") && changed.get("working") !== undefined && this.working) announce(this.working);
  }

  override render() {
    const { label, who, status, working } = this;
    const badge = status || (working ? "Working" : "");
    const kind = this.statusKind ?? (status ? null : "robot");
    const action = this.holds("action");
    const held = Boolean(label || who || badge || action);
    const spoken = this.messages.length > 0;
    const empty = this.empty && !working && !spoken;
    const named = label || "Messages";
    return html`<section part="thread" class="thread" aria-label=${named}><div part="head" class="head" ?data-held=${held}><div class="named">${label ? html`<strong class="label">${label}</strong>` : nothing}${who ? html`<span class="who">${who}</span>` : nothing}</div>${badge ? html`<blazer-badge class="status" kind=${kind ?? nothing}>${badge}</blazer-badge>` : nothing}<slot name="action" @slotchange=${this.filled}></slot></div><div class="room"><div part="feed" class="feed" role="group" aria-label=${named} tabindex=${this.scrolls ? "0" : "-1"} @scroll=${this.scrolled}><div class="said"><div class="log" role="log" aria-label=${named} ?data-held=${spoken}><slot @slotchange=${this.came}></slot></div>${empty ? html`<p class="empty">${this.empty}</p>` : nothing}${working ? html`<blazer-message class="doing" working>${working}</blazer-message>` : nothing}</div></div>${this.fresh ? html`<blazer-button part="fresh" class="fresh" @click=${this.seen}>New messages</blazer-button>` : nothing}</div><div part="composer" class="composer">${this.readonly ? html`<p class="note">${this.note || READONLY_NOTE}</p>` : this.composer()}</div></section>`;
  }

  private composer() {
    return html`<div class="with" ?data-held=${this.holds("with")} ?inert=${this.sending}><slot name="with" @slotchange=${this.filled}></slot></div><div class="row"><blazer-field class="field" placeholder=${this.placeholder || "Message"} error=${this.error || nothing} rows=${1} ?readonly=${this.sending} .value=${this.value} @input=${this.typed} @keydown=${this.keyed}></blazer-field><blazer-button class="send" kind="primary" pending-announcement="Sending" ?disabled=${!this.sending && !this.value.trim()} ?pending=${this.sending} @click=${this.send}>Send</blazer-button></div>`;
  }

  private filled = () => this.requestUpdate();

  /** A message came in, or went. One's own takes them to it; another's, under what they are reading, waits for them. */
  private came = () => {
    const { messages } = this;
    const last = messages.at(-1) ?? null;
    const added = this.hasUpdated && messages.length > this.count && last !== this.last;
    this.count = messages.length;
    this.last = last;
    if (added && (last as Partial<BlazerMessage>).own) this.following = true;
    else if (added && !this.following) this.fresh = true;
    this.requestUpdate();
  };

  private observe() {
    for (const part of this.renderRoot.querySelectorAll(".feed, .said")) this.sized.observe(part);
  }

  /** The feed, or what it holds, changed its size. */
  private settle() {
    const { feed } = this;
    if (!feed?.clientHeight) return;
    this.scrolls = feed.scrollHeight > feed.clientHeight + 1;
    if (!this.following) return;
    feed.scrollTop = feed.scrollHeight;
    this.top = feed.scrollTop;
    this.fresh = false;
  }

  /** Only a scroll up stops it following: a scroll of its own can be heard once more has come in. */
  private scrolled = () => {
    const { feed } = this;
    if (!feed?.clientHeight) return;
    if (feed.scrollHeight - feed.scrollTop - feed.clientHeight <= NEAR) {
      this.following = true;
      this.fresh = false;
    } else if (feed.scrollTop < this.top - 1) {
      this.following = false;
    }
    this.top = feed.scrollTop;
  };

  /** Goes to the newest message. */
  toEnd() {
    this.following = true;
    this.settle();
  }

  private seen = () => {
    // The button goes as it is pressed.
    this.feed?.focus({ preventScroll: true });
    this.toEnd();
  };

  private typed = (event: Event) => {
    this.value = (event.currentTarget as BlazerField).value;
  };

  /** Enter sends, and Shift+Enter ends a line; a touch keyboard has no Shift to hold, so its Enter ends a line. */
  private keyed = (event: KeyboardEvent) => {
    if (event.key !== "Enter" || event.shiftKey || event.isComposing) return;
    if (matchMedia("(hover: none) and (pointer: coarse)").matches) return;
    event.preventDefault();
    this.send();
  };

  private send = () => {
    const words = this.value.trim();
    if (!words || this.sending || this.readonly) return;
    this.field?.focus();
    const detail: ThreadSend = { words };
    this.dispatchEvent(new CustomEvent("send", { detail, bubbles: true, composed: true }));
  };
}

defineElement("blazer-thread", BlazerThread);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-thread": BlazerThread;
  }
}
