# Date picker

A field that holds a date, and a popover of one month to pick it from. Its box is the text field's own, 38 high to look at
and 48 to touch, with a calendar mark at its end, and it says the date with its year, as Mon, Nov 16, 2026.

Files: ../dev.ts, ../taken.ts, ../form-internals.ts, ../roving-focus.ts, ../layers.ts, ../modal.ts, ../position.ts, ../presence.ts, ../focus-recovery.ts, ../popup.ts, ../field.css, ../field.ts, ../float.css, ../picker.css, ../picker.ts, ../date-picker.css, ../date-picker.ts, ../src/lib.rs, ../blazer.js
Twin: Field.kt, Picker.kt, DatePicker.kt, Theme.kt

## Anatomy

    <blazer-date-picker label="Hide until" name="date" value="2026-11-16" min="2026-11-14"></blazer-date-picker>
    <blazer-date-picker label="Starts on" name="from" required></blazer-date-picker>

- **Field**: the text field's own, by its code: its label, box, target and note, and `hint`, `error`, `placeholder`,
  `required`, `readonly`, `disabled`, `name`, `aria-label` and `state`, as the field's spec says them. Its box reads the
  field's parameters, `--blazer-field-…`, so that a page's rule that sizes a field sizes a picker. With no date, it says
  its placeholder, "Choose a date" where the page gives none. Its shadow part is `field`.
- **Mark**: a calendar, at the box's end, in the field's placeholder ink. A press on it is a press on the box.
- **Popover**: a dialog named by the field's label, under the box, or above it where the window has no room below. It
  floats, in the top layer, so that no parent's `overflow` clips it. Its shadow part is `popover`.
- **Month**: the month's name and year, as November 2026, beside **Previous month** and **Next month**, each a subtle
  `blazer-icon-button`.
- **Week**: the letters of the days of the week, from Sunday, each its day's whole name to a reader.
- **Dates**: the month's dates, a week to a row, each a cell 36 across and round, the days before its first and after its
  last left empty. Today, by the page's clock, has a 1px ring in the accent. The chosen date is filled with the accent.

It holds `value`, `YYYY-MM-DD`, as an input of type date holds it: an attribute, what it starts with and what a form's
reset goes back to, and a property, what it holds now. One that is not a date holds none, as an input's own does. It is a
member of the form it is in, by its `name`, which gets it as it holds it. `min` and `max` are dates too: a date outside
them is dimmed, takes no press and no key, and is refused when typed. A date the page gives it outside them it holds, as an
input's own does. `type`, `step` and `rows` are the field's and mean nothing here.

What its box says is from what it holds alone: no clock decides it, so that the server and the script say the same.

`exclude` names dates it doesn't take, apart by spaces or commas: each is dimmed, takes no press and no key, and is refused
when typed, as one outside `min` and `max` is. The arrows pass over one, on the way they went, and Page Up and Page Down
go to the date before it, as Jan 29 a month on is Feb 28 where Feb 29 is excluded.

## Yearless

`yearless`, a boolean attribute, and `yearless` of `blazer::DatePicker`, holds a day that comes every year, as a season
from Nov 29 through Jan 14 (crux#230):

    <blazer-date-picker yearless label="Every year from" name="from" value="11-29" exclude="02-29"></blazer-date-picker>

- It holds a month and a day, `MM-DD`, HTML's yearless date, in which Feb 29 is a day. `min`, `max` and `exclude` are of
  that form too.
- Its box says the month and the day, as Nov 29, with no weekday and no year, as `## Said yearless` says each.
- What is typed is read as `## Typed yearless` says: a month and a day as a date's are typed, and a date with its year,
  whose year it puts aside. No clock decides it.
- Its popover shows a month under its name alone, as November. With no year, a day has no weekday: there is no week above
  the days, and they run seven to a row from the first. **Previous month** and **Next month** go round, from December to
  January and back. Today, by the page's clock, has its ring each year.
- The keys are a date's. Up and Down move by seven days, Home and End to the ends of a row of seven, and each goes round
  the year's end as the month's buttons do.
- A reader hears each day as November 29.

The box stays typed: the popover is a second way in. Enter, or leaving the box, takes what was typed, as `## Typed` reads
it. With no year, it is the next such date, today or after. What says no date, or one outside `min` and `max`, puts back
what it held, and an emptied box holds no date.

The popover opens on a press of the box, and on the Down key, which takes the focus to the chosen date. It opens on the
month of the date it holds, or of today where it holds none, the nearest date within `min` and `max` where that is outside
them. `show()` opens it, `close()` closes it, and `open`, reflected, says whether it is open: a page may write it open, as
the gallery does. **Previous month** and **Next month** turn the page of dates, and the name above says which it shows. A
press on a date sets it and closes the popover, the focus back on the box. Escape, a press outside it and the focus leaving
it close it; Escape gives the focus back to the box. Read only, disabled, or drawn in a state, it does not open.

The keys are those of W3C's date picker dialog. In the popover, Tab goes from **Previous month** to **Next month**, then
to one date, then out. On a date, Left and Right move by a date, Up and Down by a row, Home and End to the ends of its
row, and Page Up and Page Down to the same date of the month before or after, or its last where it has fewer. The page
of dates follows the keys from month to month, and none moves past `min` or `max`. Enter or Space chooses. Weeks start on
Sunday, with no attribute for another until a product needs one.

A reader hears the box as having a popup, the popover as a dialog named by the label, the month's name as it turns, and
each date whole, as Monday, November 16, 2026, as pressed or not, today as the current date, and one outside its range as
dimmed.

It says `input` each time what it holds changes: at a press on a date, and as what was typed is taken; and the box's own
`input` as it is typed in. It says `change` once, out of its shadow root, as its popover closes or the box is left, and
only where what it holds is not what it was as that began.

What it shares with the time picker are files of their own: `picker.ts`, the box with a mark at its end, the popover's
opening, closing, placing and float, and what it says, and `picker.css`, the mark's and the popover's look.

## Compose

Its twin, in the part `blazer-compose`, made to this spec, is the field's box on a phone, and Material's own calendar for
picking, in the project's values:

    BlazerDatePicker(day, { day = it }, "Hide until", min = today)
    BlazerDatePickerDialog("", { day = it; picking = 2 }, dismiss, min = today, confirm = "Next")

`BlazerDatePicker` holds `value`, `YYYY-MM-DD`, and says it as `## Said` does, by java.time's own formatter, from it
alone. Its box is the field's own, by `FieldFrame` in `Field.kt` and the field's parameters, `FieldParameters`, given as
`field`. It is pressed, not typed in: a press opens `BlazerDatePickerDialog`, titled by its `label`, and **Set** says
`onValueChange` with the date chosen, `YYYY-MM-DD`. **Cancel** and a press outside it say nothing. `min`, also
`YYYY-MM-DD`, dims every date before it, which can't be chosen. `max` is the web's alone until a product needs it.
`yearless` and `exclude` are the web's alone until a product needs them. `disabled`, `readonly`, `error`, `hint` and `state` are the field's, and a box that is disabled, read only or drawn in a
state does not open. `open` opens the dialog at once, as the gallery draws it, and holds the box's ring while it is open.

`BlazerDatePickerDialog` can be called alone, as nerd's Later opens it before its clock face. It is Material's
`DatePicker` in Material's `DatePickerDialog`, open on the month of the date it holds, or of today, or of `min` where
today is before it, with Material's own switch to a box for typing a date. **Set** and **Cancel** are `BlazerButton`s;
`confirm` names the first, which is off while no date is chosen. Its weeks start on the day the phone's language starts
them, Sunday in English.

Its colours are the theme's, `Blazer`. Where Material's default is no value of blazer's, `DatePickerDefaults.colors` and
the dialog set them: the chosen date is `chosen-fill`, today is ringed in `today-ring`, and the dialog's fill is not lifted
by a tone of the accent. Its parameters are `DatePickerParameters`, each named as its variable is, given to one as
`parameters`, or to all inside by `LocalDatePicker`.

Web only: `--blazer-date-picker-padding`, `--blazer-date-picker-offset`, `--blazer-date-picker-cell`,
`--blazer-date-picker-cell-gap`, `--blazer-date-picker-cell-hover`, `--blazer-date-picker-cell-ring`. Material's dialog
stands in the middle of the screen, sized and laid out by Material, with no hover.

## Said

What each kind of date says in its box, as the element and `blazer::date_picker` say it. `(none)` is nothing: a box that
says nothing shows its placeholder.

| Kind | Holds | Says |
| --- | --- | --- |
| a date | 2026-11-16 | Mon, Nov 16, 2026 |
| a one-digit date | 2026-11-01 | Sun, Nov 1, 2026 |
| the first of a year | 2027-01-01 | Fri, Jan 1, 2027 |
| the last of a year | 2026-12-31 | Thu, Dec 31, 2026 |
| a leap day | 2028-02-29 | Tue, Feb 29, 2028 |
| a long month's name | 2026-09-08 | Tue, Sep 8, 2026 |
| a year gone by | 1999-12-31 | Fri, Dec 31, 1999 |
| a century's leap day | 2000-02-29 | Tue, Feb 29, 2000 |
| a century with none | 2100-03-01 | Mon, Mar 1, 2100 |
| no date | (none) | (none) |
| no such leap day | 2027-02-29 | (none) |
| no such month | 2026-13-01 | (none) |
| a date and a time | 2026-11-16T09:00 | (none) |
| not padded | 2026-1-5 | (none) |

## Typed

What is typed, taken as Enter is pressed or the box is left, on the day the row names as today, by what it held before.

| Typed | Today | Held | Holds |
| --- | --- | --- | --- |
| Nov 16 | 2026-11-14 | (none) | 2026-11-16 |
| November 16 | 2026-11-14 | (none) | 2026-11-16 |
| nov 16 | 2026-11-14 | 2026-12-01 | 2026-11-16 |
| 16 Nov | 2026-11-14 | (none) | 2026-11-16 |
| 11/16 | 2026-11-14 | (none) | 2026-11-16 |
| 11/16/2027 | 2026-11-14 | (none) | 2027-11-16 |
| 11/16/27 | 2026-11-14 | (none) | 2027-11-16 |
| 2026-11-16 | 2026-11-14 | (none) | 2026-11-16 |
| Mon, Nov 16, 2026 | 2026-11-14 | 2026-12-01 | 2026-11-16 |
| December 31, 2026 | 2026-11-14 | (none) | 2026-12-31 |
| Nov 14 | 2026-11-14 | (none) | 2026-11-14 |
| Nov 13 | 2026-11-14 | (none) | 2027-11-13 |
| 1/2 | 2026-11-14 | (none) | 2027-01-02 |
| Sept 8 | 2026-11-14 | (none) | 2027-09-08 |
| Feb 29 | 2026-11-14 | (none) | 2028-02-29 |
| Nov 16 | 2027-03-01 | (none) | 2027-11-16 |
| Nov 31 | 2026-11-14 | 2026-11-16 | 2026-11-16 |
| 13/1 | 2026-11-14 | 2026-11-16 | 2026-11-16 |
| Feb 29, 2027 | 2026-11-14 | 2026-11-16 | 2026-11-16 |
| tomorrow | 2026-11-14 | 2026-11-16 | 2026-11-16 |
| Ju 4 | 2026-11-14 | (none) | (none) |
| (none) | 2026-11-14 | 2026-11-16 | (none) |

## Said yearless

What each kind of yearless date says in its box, with `yearless`, as the element and `blazer::day_said` say it.

| Kind | Holds | Says |
| --- | --- | --- |
| a day | 11-29 | Nov 29 |
| a one-digit day | 01-04 | Jan 4 |
| the first of a year | 01-01 | Jan 1 |
| the last of a year | 12-31 | Dec 31 |
| a leap day | 02-29 | Feb 29 |
| no date | (none) | (none) |
| no such day | 02-30 | (none) |
| no such month | 13-01 | (none) |
| a date with its year | 2026-11-29 | (none) |
| not padded | 1-4 | (none) |

## Typed yearless

What is typed, with `yearless`, taken as Enter is pressed or the box is left, by what it held before. No today decides it.

| Typed | Held | Holds |
| --- | --- | --- |
| Nov 29 | (none) | 11-29 |
| November 29 | (none) | 11-29 |
| nov 29 | 01-14 | 11-29 |
| 29 Nov | (none) | 11-29 |
| 11/29 | (none) | 11-29 |
| 11-29 | (none) | 11-29 |
| 1/4 | (none) | 01-04 |
| Feb 29 | (none) | 02-29 |
| Nov 29, 2026 | (none) | 11-29 |
| 2026-11-29 | (none) | 11-29 |
| Feb 29, 2027 | 11-29 | 11-29 |
| Nov 31 | 11-29 | 11-29 |
| 13/1 | 11-29 | 11-29 |
| 2-30 | 11-29 | 11-29 |
| tomorrow | 11-29 | 11-29 |
| (none) | 11-29 | (none) |

## Parameters

Each is a CSS variable, set on the element or on anything around it, and falls back on a project's value or on this spec.
Its box's are the field's, `--blazer-field-…`; these are its popover's and its dates' alone.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-date-picker-radius` | its popover's corners | `--blazer-radius-float` |
| `--blazer-date-picker-shadow` | its popover's shadow, what floats over the page | `--blazer-shadow-float` |
| `--blazer-date-picker-fill` | its popover's ground | `--blazer-color-surface` |
| `--blazer-date-picker-padding` | around what its popover holds | `--blazer-space-3` |
| `--blazer-date-picker-offset` | between its box and its popover | 6px |
| `--blazer-date-picker-cell` | each date's size, across and high | 36px |
| `--blazer-date-picker-cell-gap` | between the dates | 2px |
| `--blazer-date-picker-cell-ink` | each date | `--blazer-color-ink` |
| `--blazer-date-picker-cell-hover` | a date's ground, hovered | the ink at `--blazer-state-hover` |
| `--blazer-date-picker-cell-ring` | a date's focus ring | `--blazer-color-accent` |
| `--blazer-date-picker-chosen-fill` | the chosen date's ground | `--blazer-color-accent-fill` |
| `--blazer-date-picker-chosen-ink` | the chosen date | `--blazer-color-on-accent` |
| `--blazer-date-picker-today-ring` | today's ring | `--blazer-color-accent` |
| `--blazer-date-picker-today-ink` | today, where it is not chosen | `--blazer-color-accent-ink` |
| `--blazer-date-picker-caption-ink` | the letters of the week | `--blazer-color-ink-3` |
| `--blazer-date-picker-dimmed` | the opacity of a date outside `min` and `max` | `--blazer-state-disabled` |

## States

| State | How it looks |
| --- | --- |
| rest | the field's, what it holds said, or its placeholder, with its mark |
| hover | the field's edge, hovered; in the popover, a date's ground |
| focus | the field's ring; in the popover, a date's ring, by a key alone |
| disabled | the field's, taking nothing, and its popover does not open |
| readonly | the field's, read and not changed, and its popover does not open |
| error | the field's edge, ring and note |
| open | the field's ring held while its popover is open under it, today ringed and its chosen date filled |

The gallery draws each, the popover open among them.

## Motion

- **Open**: the popover rises 4px to its place and fades in, over `--blazer-motion-duration-quick`, on
  `--blazer-motion-easing-quick`.
- **Close**: it goes at once.
- **Turn**: a month gives way to the next at once.
- A date's ground and ink change over `--blazer-motion-duration-quick`; the field's, as its spec says.

Under `prefers-reduced-motion` the popover appears at once, and nothing changes over time.

## When to use it

Use it for a date that a person sets: the day an item comes back, the day a plan starts. Use it `yearless` for a day that
comes every year, as the ends of a season: a weekday and a year would say what it does not mean. The box takes a date typed as a
person says it, and the popover shows a month of dates to press.

A date and a time are two pickers side by side, the date first, as Later is: a date picker, then a time picker. It is not
for a length of time, as 3 days, nor for a time of the clock: that is the time picker.

## Rules of use

- A date that a person sets is a date picker, never the browser's own picker, which draws itself in each browser's
  colours, nor a field of words alone. "Let's add a well-designed time/date picker to blazer and teach nerd to use it" (Dimitri, dglazkov/crux#214, Nov 14, 2026)
- A date and a time are the two pickers side by side, the date first, never one field of both. Left standing in the plan:
  "On the board, Later takes a date and a time as two fields, and the time starts at 9:00 AM." (s-later, dglazkov/crux#214, ask 1)
- An `input` or a `blazer-field` whose `type` is `date` or `datetime-local`, `input[type=date]` and
  `input[type=datetime-local]`, is the browser's own picker, and `blazer check` counts it as a piece of this one, a date
  and a time being the two pickers side by side. Left standing in the plan: "`blazer check` counts a browser's picker as a piece: an `input` or a `blazer-field` whose `type` is `time`, `date` or `datetime-local`. The field's spec stops offering those types." (s-held, dglazkov/crux#214, ask 2)
