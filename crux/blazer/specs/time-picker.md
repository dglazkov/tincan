# Time picker

A field that holds a time of the clock, and a popover to pick it from, with the hours and the minutes in view. Its box is
the text field's own, 38 high to look at and 48 to touch, with a clock mark at its end, and it says the time on the
12-hour clock, as 1:00 AM.

Files: ../dev.ts, ../taken.ts, ../form-internals.ts, ../roving-focus.ts, ../layers.ts, ../modal.ts, ../position.ts, ../presence.ts, ../focus-recovery.ts, ../popup.ts, ../field.css, ../field.ts, ../float.css, ../picker.css, ../picker.ts, ../time-picker.css, ../time-picker.ts, ../src/lib.rs, ../blazer.js
Twin: Field.kt, Picker.kt, TimePicker.kt, Theme.kt

## Anatomy

    <blazer-time-picker label="Starts at" name="from" value="01:00"></blazer-time-picker>
    <blazer-time-picker label="Every day at" name="time" required></blazer-time-picker>

- **Field**: the text field's own, by its code: its label, box, target and note, and `hint`, `error`, `placeholder`,
  `required`, `readonly`, `disabled`, `name`, `aria-label` and `state`, as the field's spec says them. Its box reads the
  field's parameters, `--blazer-field-…`, so that a page's rule that sizes a field sizes a picker. With no time, it says
  its placeholder, "Choose a time" where the page gives none. Its shadow part is `field`.
- **Mark**: a clock, at the box's end, in the field's placeholder ink. A press on it is a press on the box.
- **Popover**: a dialog named by the field's label, under the box, or above it where the window has no room below. It
  floats, in the top layer, so that no parent's `overflow` clips it. Its shadow part is `popover`.
- **AM or PM**: a `blazer-segmented` of the two, beside the caption **Hour**.
- **Hours**: 12 and 1 to 11, in 2 rows of 6, each a cell 36 across and round.
- **Minutes**: :00 to :55, five apart, in 2 rows of 6, under the caption **Minute**. A minute between them, as :37, is
  held and said, and fills no cell.

It holds `value`, `HH:MM` on the 24-hour clock, as an input of type time holds it: an attribute, what it starts with and
what a form's reset goes back to, and a property, what it holds now. One that is not a time holds none, as an input's own
does. It is a member of the form it is in, by its `name`, which gets it as it holds it. `type`, `min`, `max`, `step` and
`rows` are the field's and mean nothing here; it has no range of its own until a product needs one.

The box stays typed: the popover is a second way in. Enter, or leaving the box, takes what was typed, as `## Typed` reads
it. What says no time puts back what it held, and an emptied box holds no time.

The popover opens on a press of the box, and on the Down key, which takes the focus to the chosen hour. `show()` opens it,
`close()` closes it, and `open`, reflected, says whether it is open: a page may write it open, as the gallery does. A press
on an hour, or on AM or PM, sets the time and keeps it open. A press on a minute sets it and closes it, the focus back on
the box. With no time yet, the first press starts from 9:00 AM. Escape, a press outside it and the focus leaving it close
it, and keep what was set; Escape gives the focus back to the box. Read only, disabled, or drawn in a state, it does not
open.

In the popover, Tab goes from AM and PM to the hours, then to the minutes, then out. The arrow keys move among the hours,
or among the minutes, from one end round to the other, and Enter or Space chooses. A reader hears the box as having a
popup, the popover as a dialog named by the label, and each hour and minute as pressed or not.

It says `input` each time what it holds changes: at each press, and as what was typed is taken; and the box's own `input`
as it is typed in. It says `change` once, out of its shadow root, as its popover closes or the box is left, and only where
what it holds is not what it was as that began. So a page that writes on `change` writes a time once, and nothing remakes
the field under an open popover.

What the date picker shares with it are files of their own: `picker.ts`, the box with a mark at its end, the popover's
opening, closing, placing and float, and what it says, and `picker.css`, the mark's and the popover's look.

## Compose

Its twin, in the part `blazer-compose`, made to this spec, is the field's box on a phone, and Material's own clock face
for picking, in the project's values:

    BlazerTimePicker(from, { from = it }, "Starts at")
    BlazerTimePickerDialog("09:00", { at = it }, { picking = false }, confirm = "Until then", allowed = { later(it) })

`BlazerTimePicker` holds `value`, `HH:MM`, and says it as `## Said` does, by java.time's own formatter. Its box is the
field's own, by `FieldFrame` in `Field.kt` and the field's parameters, `FieldParameters`, given as `field`. It is pressed,
not typed in: a press opens `BlazerTimePickerDialog`, titled by its `label`, and **Set** says `onValueChange` with the
time chosen, `HH:MM`. **Cancel** and a press outside it say nothing. With no time, the dialog starts at 9:00 AM.
`disabled`, `readonly`, `error`, `hint` and `state` are the field's, and a box that is disabled, read only or drawn in a
state does not open. `open` opens the dialog at once, as the gallery draws it, and holds the box's ring while it is open.

`BlazerTimePickerDialog` can be called alone, as nerd's Later opens it after its calendar. It is Material's
`TimePickerDialog` and `TimePicker`, the clock face, with a switch to Material's `TimeInput`, its boxes for typing a
time. **Set** and **Cancel** are `BlazerButton`s. `confirm` names the first, and `allowed` says what the screen will
take: the first is off while it says no to the time shown. Material's own toggle names one mode and draws the other's
mark, so its switch is a `BlazerIconButton` with the mark of the mode it switches to.

Its colours are the theme's, `Blazer`. Where Material's default is no value of blazer's, as its tonal containers and the
tint that lifts a dialog's fill, `TimePickerDefaults.colors` and the dialog set them: the hand and the chosen hour are
`chosen-fill`, the boxes of the hour and minute being edited and AM or PM the accent's wash. Its parameters are
`TimePickerParameters`, each named as its variable is, given to one as `parameters`, or to all inside by `LocalTimePicker`.

Web only: `--blazer-time-picker-padding`, `--blazer-time-picker-offset`, `--blazer-time-picker-cell`,
`--blazer-time-picker-cell-gap`, `--blazer-time-picker-cell-hover`, `--blazer-time-picker-cell-ring`,
`--blazer-time-picker-caption-ink`. Material's dialog stands in the middle of the screen, sized and laid out by Material,
with no hover, and with no captions of **Hour** and **Minute**.

## Said

What each kind of time says in its box, as the element and `blazer::time_picker` say it. `(none)` is nothing: a box that
says nothing shows its placeholder.

| Kind | Holds | Says |
| --- | --- | --- |
| midnight | 00:00 | 12:00 AM |
| a minute after midnight | 00:30 | 12:30 AM |
| a one-digit hour | 01:00 | 1:00 AM |
| a padded minute | 09:05 | 9:05 AM |
| a two-digit hour | 11:59 | 11:59 AM |
| noon | 12:00 | 12:00 PM |
| a minute after noon | 12:45 | 12:45 PM |
| an hour after noon | 13:30 | 1:30 PM |
| the last minute | 23:59 | 11:59 PM |
| a minute between steps | 07:37 | 7:37 AM |
| no time | (none) | (none) |
| not a time | 7:00 | (none) |

## Typed

What is typed, taken as Enter is pressed or the box is left, by what it held before. With no AM or PM, an hour from 1 to
12 keeps the half of the day it held, and the morning where it held none.

| Typed | Held | Holds |
| --- | --- | --- |
| 1:30 | 09:00 | 01:30 |
| 1:30 | 15:00 | 13:30 |
| 130 | 09:00 | 01:30 |
| 1:30p | 09:00 | 13:30 |
| 1:30 PM | 09:00 | 13:30 |
| 1 pm | 09:00 | 13:00 |
| 1:30 a.m. | 15:00 | 01:30 |
| 13:30 | 09:00 | 13:30 |
| 0:15 | 15:00 | 00:15 |
| 9 | (none) | 09:00 |
| 12 | 09:00 | 00:00 |
| 12 pm | 09:00 | 12:00 |
| 12am | 15:00 | 00:00 |
| 25:00 | 09:00 | 09:00 |
| 1:60 | 09:00 | 09:00 |
| 13 pm | 09:00 | 09:00 |
| noon | 15:00 | 15:00 |
| (none) | 09:00 | (none) |

## Parameters

Each is a CSS variable, set on the element or on anything around it, and falls back on a project's value or on this spec.
Its box's are the field's, `--blazer-field-…`; these are its popover's and its cells' alone.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-time-picker-radius` | its popover's corners | `--blazer-radius-float` |
| `--blazer-time-picker-shadow` | its popover's shadow, what floats over the page | `--blazer-shadow-float` |
| `--blazer-time-picker-fill` | its popover's ground | `--blazer-color-surface` |
| `--blazer-time-picker-padding` | around what its popover holds | `--blazer-space-3` |
| `--blazer-time-picker-offset` | between its box and its popover | 6px |
| `--blazer-time-picker-cell` | each hour's and minute's size, across and high | 36px |
| `--blazer-time-picker-cell-gap` | between the cells | 6px |
| `--blazer-time-picker-cell-ink` | each hour and minute | `--blazer-color-ink` |
| `--blazer-time-picker-cell-hover` | a cell's ground, hovered | the ink at `--blazer-state-hover` |
| `--blazer-time-picker-cell-ring` | a cell's focus ring | `--blazer-color-accent` |
| `--blazer-time-picker-chosen-fill` | the chosen hour's and minute's ground | `--blazer-color-accent-fill` |
| `--blazer-time-picker-chosen-ink` | the chosen hour and minute | `--blazer-color-on-accent` |
| `--blazer-time-picker-caption-ink` | **Hour** and **Minute** | `--blazer-color-ink-3` |

## States

| State | How it looks |
| --- | --- |
| rest | the field's, what it holds said, or its placeholder, with its mark |
| hover | the field's edge, hovered; in the popover, a cell's ground |
| focus | the field's ring; in the popover, a cell's ring, by a key alone |
| disabled | the field's, taking nothing, and its popover does not open |
| readonly | the field's, read and not changed, and its popover does not open |
| error | the field's edge, ring and note |
| open | the field's ring held while its popover is open under it, its chosen hour and minute filled |

The gallery draws each, the popover open among them.

## Motion

- **Open**: the popover rises 4px to its place and fades in, over `--blazer-motion-duration-quick`, on
  `--blazer-motion-easing-quick`.
- **Close**: it goes at once.
- A cell's ground and ink change over `--blazer-motion-duration-quick`; the field's, as its spec says.

Under `prefers-reduced-motion` the popover appears at once, and nothing changes over time.

## When to use it

Use it for a time of the clock that a person sets: when quiet hours start, the time a trigger runs each day, the time an
item comes back. The box takes a time typed as a person says it, and the popover shows the hours and minutes to press.

It is not for a length of time, as 90 minutes: that is a field of a number. Nor for a date: that is the date picker.

## Rules of use

- A time of the clock that a person sets is a time picker, never the browser's own picker, which draws itself in each
  browser's colours, nor a field of words alone. "Let's add a well-designed time/date picker to blazer and teach nerd to use it" (Dimitri, dglazkov/crux#214, Nov 14, 2026)
- An `input` or a `blazer-field` whose `type` is `time`, `input[type=time]`, is the browser's own picker, and `blazer
  check` counts it as a piece of this one. Left standing in the plan: "`blazer check` counts a browser's picker as a piece: an `input` or a `blazer-field` whose `type` is `time`, `date` or `datetime-local`. The field's spec stops offering those types." (s-held, dglazkov/crux#214, ask 2)
