// The date picker (crux#218): a field that holds a date, and a popover of one month to pick it from. It composes
// PickerController, FormInternalsController, and RovingFocusController, and its box is the field's own, a
// `blazer-field`'s, rendered by field.ts; its look is picker.css and date-picker.css, and src/lib.rs renders its field
// on the server, as the time picker's is, its popover being the script's alone.
//
// It holds `YYYY-MM-DD`, as an input of type date does, and says it with its year, as Mon, Nov 16, 2026, from what it holds
// alone: no clock decides what it says, so that the server and the script say the same. specs/date-picker.md says each kind
// of date in words, and each typed form with what it holds for a today its row names, in tables its tests and src/lib.rs's
// are read from. What is typed with no year is the next such date, today or after, by the page's clock.
//
// Its popover holds a month: its name and year, Previous month and Next month, the letters of the week from Sunday, and its
// dates, today ringed and the chosen one filled. `min` and `max` are dates: one outside them is dimmed, and takes no press,
// no key and no typing. The keys are W3C's date picker dialog's: the arrows move by a date or a row, Home and End to the
// ends of a row, Page Up and Page Down by a month, Enter or Space choose, and Escape closes it.
//
// With `yearless` (crux#230) it holds a month and a day, `MM-DD`, HTML's yearless date, for a day that comes every year, as a
// show's season of Nov 29 through Jan 14: Feb 29 is one of them. It says Nov 29, with no weekday and no year, and its popover
// shows a month under its name alone, its days seven to a row from the first, as a day with no year has no weekday, December
// turning round to January. Inside, each day is counted in a leap year, LEAP. `exclude` names what can't be chosen in either
// form, dimmed as a day outside `min` and `max` is, as a season that takes no Feb 29.

import { html, LitElement, nothing, type PropertyValues, unsafeCSS } from "lit";
import css from "./date-picker.css";
import { checkName, defineElement, DEV } from "./dev.ts";
import field from "./field.css";
import float from "./float.css";
import { FormInternalsController } from "./form-internals.ts";
import "./icon-button.ts";
import pickerCss from "./picker.css";
import { PICKER_PROPERTIES, PickerController } from "./picker.ts";
import { RovingFocusController, type RovingMove } from "./roving-focus.ts";
import { takeOver } from "./taken.ts";

const pad = (n: number) => String(n).padStart(2, "0");

const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const DAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/** How many dates a month has. */
const length = (y: number, m: number) => (m === 2 ? (y % 4 === 0 && (y % 100 !== 0 || y % 400 === 0) ? 29 : 28) : [4, 6, 9, 11].includes(m) ? 30 : 31);

/** The year, month and date of a date it can hold, `YYYY-MM-DD`, or null where it is none. */
const parts = (value: string): [number, number, number] | null => {
  const t = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value);
  if (!t) return null;
  const [y, m, d] = t.slice(1).map(Number) as [number, number, number];
  return y >= 1 && m >= 1 && m <= 12 && d >= 1 && d <= length(y, m) ? [y, m, d] : null;
};

const iso = (y: number, m: number, d: number) => `${String(y).padStart(4, "0")}-${pad(m)}-${pad(d)}`;

/** The year a yearless day is counted in: a leap year, so that Feb 29 is one of its days, as HTML's yearless date has it. */
const LEAP = 2000;

/** The month and day of a yearless date, `MM-DD`, or null where it is none. */
const day = (value: string): [number, number] | null => {
  const t = /^(\d{2})-(\d{2})$/.exec(value);
  if (!t) return null;
  const [m, d] = [Number(t[1]), Number(t[2])];
  return m >= 1 && m <= 12 && d >= 1 && d <= length(LEAP, m) ? [m, d] : null;
};

/** Days since 1970-01-01, by the proleptic Gregorian calendar, as Howard Hinnant's `days_from_civil`: no clock and no zone. */
const count = (y: number, m: number, d: number) => {
  const year = m <= 2 ? y - 1 : y;
  const era = Math.floor(year / 400);
  const of = year - era * 400;
  const day = Math.floor((153 * (m + (m > 2 ? -3 : 9)) + 2) / 5) + d - 1;
  return era * 146097 + of * 365 + Math.floor(of / 4) - Math.floor(of / 100) + day - 719468;
};

/** The date `n` days from 1970-01-01, as `civil_from_days`. */
const dated = (n: number) => {
  const z = n + 719468;
  const era = Math.floor(z / 146097);
  const doe = z - era * 146097;
  const yoe = Math.floor((doe - Math.floor(doe / 1460) + Math.floor(doe / 36524) - Math.floor(doe / 146096)) / 365);
  const doy = doe - (365 * yoe + Math.floor(yoe / 4) - Math.floor(yoe / 100));
  const mp = Math.floor((5 * doy + 2) / 153);
  const d = doy - Math.floor((153 * mp + 2) / 5) + 1;
  const m = mp < 10 ? mp + 3 : mp - 9;
  return iso(yoe + era * 400 + (m <= 2 ? 1 : 0), m, d);
};

/** Its day of the week, Sunday 0, as 1970-01-01 was a Thursday. */
const weekday = (y: number, m: number, d: number) => (((count(y, m, d) + 4) % 7) + 7) % 7;

/** What a date says in its box: 2026-11-16 as Mon, Nov 16, 2026; nothing where it is not a date. */
export const said = (value: string) => {
  const at = parts(value);
  if (!at) return "";
  const [y, m, d] = at;
  return `${DAYS[weekday(y, m, d)]!.slice(0, 3)}, ${MONTHS[m - 1]!.slice(0, 3)} ${d}, ${y}`;
};

/** What a date says to a reader, whole: Monday, November 16, 2026. */
export const whole = (value: string) => {
  const at = parts(value);
  if (!at) return "";
  const [y, m, d] = at;
  return `${DAYS[weekday(y, m, d)]}, ${MONTHS[m - 1]} ${d}, ${y}`;
};

/** What a yearless date says in its box: 11-29 as Nov 29; nothing where it is not one. */
export const daySaid = (value: string) => {
  const at = day(value);
  return at ? `${MONTHS[at[0] - 1]!.slice(0, 3)} ${at[1]}` : "";
};

/** What a yearless date says to a reader, whole: November 29. */
export const dayWhole = (value: string) => {
  const at = day(value);
  return at ? `${MONTHS[at[0] - 1]} ${at[1]}` : "";
};

/** A month by its name, or the first three letters of it or more, as nov, sept or november. */
const month = (word: string) => {
  const at = word.length >= 3 ? MONTHS.findIndex((name) => name.toLowerCase().startsWith(word)) : -1;
  return at < 0 ? null : at + 1;
};

/** What was typed, as a date: Nov 16, November 16, 16 Nov, 11/16, 11/16/2027, 11/16/27 and 2026-11-16 each say one, and
 * a day of the week before it is passed over, as what its box says is read again. With no year, it is the next such date,
 * `today` or after. Null where it says no date. */
export const read = (typed: string, today: string) => {
  const words = typed.trim().toLowerCase().replace(/^(sun|mon|tue|wed|thu|fri|sat)[a-z]*\.?,?\s+/, "");
  let y: number | null = null;
  let m: number | null = null;
  let d = 0;
  const year = (given: string | undefined) => (given === undefined ? null : given.length === 2 ? 2000 + Number(given) : Number(given));
  let t: RegExpExecArray | null;
  if ((t = /^(\d{4})-(\d{1,2})-(\d{1,2})$/.exec(words))) [y, m, d] = [Number(t[1]), Number(t[2]), Number(t[3])];
  else if ((t = /^(\d{1,2})\/(\d{1,2})(?:\/(\d{4}|\d{2}))?$/.exec(words))) [m, d, y] = [Number(t[1]), Number(t[2]), year(t[3])];
  else if ((t = /^([a-z]+)\.?\s*(\d{1,2})(?:st|nd|rd|th)?(?:,?\s+(\d{4}))?$/.exec(words))) [m, d, y] = [month(t[1]!), Number(t[2]), year(t[3])];
  else if ((t = /^(\d{1,2})(?:st|nd|rd|th)?\s+([a-z]+)\.?(?:,?\s+(\d{4}))?$/.exec(words))) [d, m, y] = [Number(t[1]), month(t[2]!), year(t[3])];
  if (!m || m > 12 || d < 1) return null;
  if (y !== null) return parts(iso(y, m, d)) ? iso(y, m, d) : null;
  const now = parts(today);
  if (!now) return null;
  // The next such date: this year's, or a later one's, as Feb 29 waits for a leap year.
  for (let at = now[0]; at <= now[0] + 8; at++) {
    const next = iso(at, m, d);
    if (parts(next) && next >= today) return next;
  }
  return null;
};

/** What was typed, as a yearless date: Nov 29, November 29, 29 Nov, 11/29 and 11-29 each say one, as does a date with its
 * year, which it puts aside. Null where it says none. */
export const readDay = (typed: string) => {
  const t = /^(\d{1,2})-(\d{1,2})$/.exec(typed.trim());
  if (t) {
    const value = `${pad(Number(t[1]))}-${pad(Number(t[2]))}`;
    return day(value) ? value : null;
  }
  // With no year, the next such date from the first of a leap year is that year's, Feb 29 among them.
  return read(typed, iso(LEAP, 1, 1))?.slice(5) ?? null;
};

/** The year and month `by` months from `m` of `y`. */
const shift = (y: number, m: number, by: number): [number, number] => {
  const at = y * 12 + (m - 1) + by;
  return [Math.floor(at / 12), (at % 12) + 1];
};

/** Today, by the page's clock, in its own zone. */
const today = () => {
  const now = new Date();
  return iso(now.getFullYear(), now.getMonth() + 1, now.getDate());
};

const CHEVRON = (d: string) =>
  html`<svg slot="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><path d=${d}></path></svg>`;
const DEFAULT_PLACEHOLDER = "Choose a date";

export class BlazerDatePicker extends LitElement {
  static formAssociated = true;
  static override shadowRootOptions = { ...LitElement.shadowRootOptions, delegatesFocus: true };
  static override styles = unsafeCSS(field + float + pickerCss + css);
  static override properties = {
    ...PICKER_PROPERTIES,
    min: {},
    max: {},
    yearless: { type: Boolean, reflect: true },
    exclude: {},
    page: { state: true },
    at: { state: true },
  };

  declare label: string | null;
  declare value: string;
  declare placeholder: string | null;
  declare hint: string | null;
  declare error: string | null;
  declare min: string | null;
  declare max: string | null;
  declare required: boolean;
  declare readonly: boolean;
  declare disabled: boolean;
  declare state: "hover" | "focus" | null;
  declare open: boolean;
  /** Whether it holds a month and a day, `MM-DD`, for a day that comes every year, and not a date (crux#230). */
  declare yearless: boolean;
  /** What can't be chosen, each of what it holds, apart by spaces or commas: dimmed, taking no press and no key, and
   * refused when typed. */
  declare exclude: string | null;

  /** The month its popover shows, `YYYY-MM`. */
  declare private page: string;
  /** The date Tab and the arrow keys are on. */
  declare private at: string;

  private readonly form = new FormInternalsController(this, {
    getValue: () => this.value,
    onReset: () => {
      this.value = this.getAttribute("value") ?? "";
      this.picker.reset();
    },
    onRestore: (state) => {
      if (typeof state === "string") this.value = state;
    },
    getValidity: () => {
      const input = this.picker.input;
      return input ? { flags: input.validity, message: input.validationMessage, anchor: input } : undefined;
    },
  });

  private readonly roving = new RovingFocusController(this, {
    container: () => this.renderRoot.querySelector<HTMLElement>(".days"),
    items: () => [...this.renderRoot.querySelectorAll<HTMLElement>(".days .cell")],
    orientation: "grid",
    columns: 7,
    wrap: false,
    activeIndex: () => this.reachedIndex(),
    onKey: (move, event) => {
      if (move.delta !== undefined || move.jump || move.key === "PageUp" || move.key === "PageDown") {
        void this.stepped(move, event);
        return true;
      }
      return false;
    },
  });

  private readonly picker = new PickerController(this, {
    form: this.form,
    said: (value) => (this.yearless ? daySaid(value) : said(value)),
    /** What was typed, where it says a date it can hold: one outside its range is refused. */
    read: (typed) => {
      const date = this.yearless ? readDay(typed) : read(typed, today());
      return date && this.within(this.full(date)) ? date : null;
    },
    holds: (value) => value === "" || this.valid(value),
    mark: () =>
      html`<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="5" width="17" height="15.5" rx="2.5"></rect><path d="M3.5 10h17M8 3v4M16 3v4"></path></svg>`,
    picks: () => this.picks(),
    chosen: () => this.renderRoot.querySelector<HTMLElement>('.days .cell[tabindex="0"]'),
  });

  constructor() {
    super();
    this.label = null;
    this.value = "";
    this.placeholder = "Choose a date";
    this.hint = null;
    this.error = null;
    this.min = null;
    this.max = null;
    this.required = false;
    this.readonly = false;
    this.disabled = false;
    this.state = null;
    this.open = false;
    this.yearless = false;
    this.exclude = null;
    this.page = "";
    this.at = "";
  }

  protected override createRenderRoot() {
    takeOver(this, () => this.picker.captureTyped());
    return super.createRenderRoot();
  }

  protected override firstUpdated() {
    if (DEV) checkName(this, "give it a `label` or `aria-label`", () => Boolean(this.label?.trim() || this.getAttribute("aria-label")?.trim() || (this.placeholder?.trim() && (this.hasAttribute("placeholder") || this.placeholder !== DEFAULT_PLACEHOLDER))));
  }

  /** Whether it is a value of its form: a date, or yearless a month and a day. */
  private valid(value: string) {
    return this.yearless ? !!day(value) : !!parts(value);
  }

  /** What it holds, as the date it is counted as inside: yearless, a day of LEAP. */
  private full(value: string) {
    return this.yearless ? `${LEAP}-${value}` : value;
  }

  /** A date counted inside, as what it holds: yearless, its month and day. */
  private own(date: string) {
    return this.yearless ? date.slice(5) : date;
  }

  /** A date counted inside, yearless brought back to LEAP, as a step past Dec 31 is Jan 1 of the same round. */
  private pinned(date: string) {
    return this.yearless ? `${LEAP}${date.slice(4)}` : date;
  }

  /** Today, as it is counted inside. */
  private get today() {
    return this.pinned(today());
  }

  /** As it opens: on the month of what it holds, or of today, the date it holds or today the one keys start from. */
  protected override willUpdate(changed: PropertyValues) {
    super.willUpdate(changed);
    // A form changed puts aside what it held of the other, as a value that is no date holds none.
    if (changed.has("yearless") && !this.valid(this.value)) this.value = "";
    this.picker.willUpdate(changed);
    if (changed.has("open") && this.open) this.go(this.clamp(this.value ? this.full(this.value) : this.today));
  }

  override render() {
    return this.picker.render();
  }

  show() {
    this.picker.show();
  }

  close() {
    this.picker.close();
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

  /** Its least and most, where each is of its form, counted inside. */
  private get bounds(): [string | null, string | null] {
    const [min, max] = [this.min ?? "", this.max ?? ""];
    return [this.valid(min) ? this.full(min) : null, this.valid(max) ? this.full(max) : null];
  }

  /** What can't be chosen, of its form. */
  private get excluded() {
    return (this.exclude ?? "").split(/[\s,]+/).filter((value) => this.valid(value));
  }

  /** Whether a date counted inside can be chosen: within its range and not excluded. */
  private within(date: string) {
    const [min, max] = this.bounds;
    return (!min || date >= min) && (!max || date <= max) && !this.excluded.includes(this.own(date));
  }

  /** The nearest date within its range. */
  private clamp(date: string) {
    const [min, max] = this.bounds;
    if (min && date < min) return min;
    if (max && date > max) return max;
    return date;
  }

  /** The keys are on `date`, and the month shown is its. */
  private go(date: string) {
    this.at = date;
    this.page = date.slice(0, 7);
  }

  private reachedFor(y: number, m: number) {
    const days = length(y, m);
    const dates = Array.from({ length: days }, (_, i) => iso(y, m, i + 1));
    return dates.includes(this.at) && this.within(this.at) ? this.at : dates.find((d) => this.within(d));
  }

  private reachedIndex() {
    if (!this.page) return -1;
    const [y, m] = this.page.split("-").map(Number) as [number, number];
    const reached = this.reachedFor(y, m);
    if (!reached) return -1;
    const own = this.own(reached);
    return [...this.renderRoot.querySelectorAll<HTMLElement>(".days .cell")].findIndex((cell) => cell.dataset.date === own);
  }

  private picks() {
    const [y, m] = this.page.split("-").map(Number) as [number, number];
    const days = length(y, m);
    const now = this.today;
    // The date Tab reaches: the one the keys are on where it is in this month and can be chosen, or else its first that can.
    const dates = Array.from({ length: days }, (_, i) => iso(y, m, i + 1));
    const reached = this.reachedFor(y, m);
    // Yearless, a day has no weekday: its days are seven to a row from the first, with no week above them.
    const cells: (string | null)[] = [...Array<null>(this.yearless ? 0 : weekday(y, m, 1)).fill(null), ...dates];
    while (cells.length % 7) cells.push(null);
    const weeks = Array.from({ length: cells.length / 7 }, (_, i) => cells.slice(i * 7, i * 7 + 7));
    return html`<div class="row"><span class="name" id="month" aria-live="polite">${this.yearless ? MONTHS[m - 1] : `${MONTHS[m - 1]} ${y}`}</span><blazer-icon-button kind="subtle" label="Previous month" @click=${() => this.turn(-1)}>${CHEVRON("M15 6l-6 6 6 6")}</blazer-icon-button><blazer-icon-button kind="subtle" label="Next month" @click=${() => this.turn(1)}>${CHEVRON("M9 6l6 6-6 6")}</blazer-icon-button></div><table class="days" aria-labelledby="month" @keydown=${this.roving.handleKeyDown}>${this.yearless ? nothing : html`<thead><tr>${DAYS.map((day) => html`<th scope="col" abbr=${day}>${day[0]}</th>`)}</tr></thead>`}<tbody>${weeks.map(
      (week) =>
        html`<tr>${week.map((date) =>
          date
            ? html`<td><button class=${date === now ? "cell today" : "cell"} type="button" data-date=${this.own(date)} tabindex=${date === reached ? 0 : -1} aria-label=${this.yearless ? dayWhole(this.own(date)) : whole(date)} aria-pressed=${this.own(date) === this.value ? "true" : "false"} aria-current=${date === now ? "date" : "false"} ?disabled=${!this.within(date)} @click=${() => this.choose(date)}>${Number(date.slice(8))}</button></td>`
            : html`<td></td>`,
        )}</tr>`,
    )}</tbody></table>`;
  }

  /** The month before or after the one shown, the keys on the same date of it, or its last where it has fewer. */
  private turn(by: number) {
    const [y, m] = this.page.split("-").map(Number) as [number, number];
    const [ny, nm] = shift(y, m, by);
    this.at = this.pinned(iso(ny, nm, Math.min(Number(this.at.slice(8)) || 1, length(ny, nm))));
    this.page = this.at.slice(0, 7);
  }

  private choose(date: string) {
    if (!this.within(date)) return;
    this.picker.pick(this.own(date));
    this.picker.picked();
  }

  /** The arrows move by a date or a row, Home and End to the ends of its row, and Page Up and Page Down by a month, each
   * kept within its range, the month shown following the keys. One excluded is passed over, on the way an arrow went, or
   * back to the one before it by Page Up and Page Down. */
  private async stepped(move: RovingMove, event: KeyboardEvent) {
    const from = (event.target as HTMLElement).dataset?.date;
    const was = from ? this.full(from) : "";
    const at = parts(was);
    if (!at) return;
    const [y, m, d] = at;
    // Yearless, a row is seven days from the first, as its days are drawn with no weekday.
    const column = this.yearless ? (d - 1) % 7 : weekday(y, m, d);
    let next: string | null = null;
    if (move.delta !== undefined) next = dated(count(y, m, d) + move.delta);
    else if (move.jump === "start") next = dated(count(y, m, d) - column);
    else if (move.jump === "end") next = this.yearless ? iso(y, m, Math.min(d + 6 - column, length(y, m))) : dated(count(y, m, d) + 6 - column);
    else if (move.key === "PageUp" || move.key === "PageDown") {
      const [ny, nm] = shift(y, m, move.key === "PageUp" ? -1 : 1);
      next = iso(ny, nm, Math.min(d, length(this.yearless ? LEAP : ny, nm)));
    }
    if (!next) return;
    event.preventDefault();
    // The way the key went, before a yearless step past the year's end is brought round; a month's key goes back, so that
    // it stays in the month it went to, as Jan 29 a month on is Feb 28 where Feb 29 is excluded.
    const by = move.key.startsWith("Page") || next < was ? -1 : 1;
    next = this.clamp(this.pinned(next));
    // One excluded is passed over a day at a time, on that way, and where none can be reached the keys stay.
    for (let tries = 0; next !== was && !this.within(next) && tries < 366; tries++) {
      const on = parts(next)!;
      const after = this.clamp(this.pinned(dated(count(...on) + by)));
      next = after === next ? was : after;
    }
    // The focus waits on the popover while the page turns, as the date it was on may be drawn no more, as Jan 31 is not in
    // February's five rows, and a focus lost would close it.
    this.renderRoot.querySelector<HTMLElement>(".popover")?.focus({ preventScroll: true });
    this.go(next);
    await this.updateComplete;
    this.renderRoot.querySelector<HTMLElement>(`.cell[data-date="${this.own(this.at)}"]`)?.focus();
  }
}

defineElement("blazer-date-picker", BlazerDatePicker);

declare global {
  interface HTMLElementTagNameMap {
    "blazer-date-picker": BlazerDatePicker;
  }
}
