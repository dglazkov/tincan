# Field

The text field: one line or several of what a person writes, its label above it and a hint or what is wrong below. Its box
is 38 high to look at and 48 to touch.

Files: ../dev.ts, ../taken.ts, ../form-internals.ts, ../field.css, ../field.ts, ../src/lib.rs, ../blazer.js
Twin: Field.kt, Theme.kt

## Anatomy

    <blazer-field label="Title" name="title" placeholder="A word or two" required></blazer-field>
    <blazer-field label="Why" name="why" rows="4" hint="Said on the card"></blazer-field>
    <blazer-field label="Address" value="me" error="That is no address"></blazer-field>
    <blazer-field label="Radius" type="number" min="2.5" max="4.5" step="0.25" value="3" default="4" value-text="3 m"></blazer-field>

- **Label**, the attribute `label`: one line above the box, ending in an ellipsis. Pressing it is pressing the box. With
  none, its `placeholder` is what a reader hears. `aria-label` on the element, by attribute or property, is what a reader
  hears in place of either, on the input they meet, where the label or placeholder alone would not say what it is for, as
  which issue a message is about; the element keeps it, for a page's own CSS. `aria_label` says it to `blazer::field`.
- **Box**: a real input, or a real textarea with `rows`, edged and filled. Its shadow part is `field`.
- **Target**: the box's reach, 48 high around it, as wide as it is.
- **Said**, over the box: a number's `value-text`, the page's words for it, shown while it is not typed in; with none,
  nothing.
- **Note**, below it: `error` where it has one, or else `hint`. A reader hears it with the box.

It holds `value`, an attribute as an input's is, what it starts with and what a form's reset goes back to, and a property,
what it holds now. It says `input` as it is typed in and `change` as it is left. It is a member of the form it is in, by
its `name`, and takes part in the form's check by `required` and its `type`; Enter in one line sends the form, by the
form's `requestSubmit`, as `blazer-button submit` does. A fieldset around it disables it. `type` and `autocomplete` are an
input's own, and so are `min`, `max` and `step`, the least, the most and the step of a number,
which the arrows keep to, a reader is told, and the form's check holds it to, as `<blazer-field type="number" min="60"
max="200">` for a tempo; `min`, `max` and `step` say them to `blazer::field`. `type` and the three mean nothing with `rows`.

A number keeps the rules of a number of a range, the slider's and the knob's, as they are its own. `default` is a number it
goes back to on a double-click, Delete or Backspace, saying `input` and `change`; Delete and Backspace do so only until a
key edits what it holds, after which they edit it, until it says `change` or is focused again; with no `default`, they do
what an input's do. A form's reset still goes back to the attribute `value`. `value-text`, `valueText` as a property, is
what it says in place of its number, in the page's words, as `3 m`: its box shows them while it is not typed in, and its
number while it is, and a reader hears them. The page sets them as the number moves. `default` and `value_text` say them
to `blazer::field`, and both mean nothing but of a number. `error` is the page's to set and take away, and it stops no form: a form
sent again is the way out of what the server refused. `state="hover"` or `"focus"` draws that state without being in it,
for a gallery: never on a page.

What is typed before the script has run stays, as the script takes over, with where the person was in it; a form sent
before then has nothing of it, as a button's `submit` does nothing until then.

## Compose

Its twin, in the part `blazer-compose`, made to this spec:

    BlazerField(title, { title = it }, label = "Title", placeholder = "A word or two")
    BlazerField(why, { why = it }, label = "Why", rows = 4, hint = "Said on the card")
    BlazerField(words, { words = it }, placeholder = "Your words", maxRows = 5, capitalization = KeyboardCapitalization.Sentences)
    BlazerField(address, { address = it }, label = "Address", error = "That is no address")

It says `onValueChange` as it is typed in, and the screen sets `value`, as with every control of Compose's; `onLeave` as it
is left; and `onSubmit` for the key that ends a line, in one line. Compose has no form: what a form does here, holding its
members, checking them and resetting them, the screen does. `type` is a `KeyboardType`, a password's hidden as an input's
is. `min`, `max` and `step` are not its own, as BasicTextField has none: the screen holds a number to its range, as
it is given in `onValueChange`. Nor has it `default` or `value-text` yet. `error` is a `String?` as `hint` is, the state being there or not. Its box has the tag `FIELD_BOX`.

A textarea can be dragged taller, and on a phone no one can, so `maxRows` grows the box with what is written instead: it
shows `rows` lines at the least and `maxRows` at the most, a line that wraps counting as what it comes to, more scroll, and
it comes back as they are taken away, at once, as the words being written move no box by any motion of its own. `maxRows`
falls back on `rows`, which is a box of `rows` lines however much it holds, and never holds it under `rows`. With `rows` or
`maxRows` above one it is a field of several lines, with `--blazer-field-lines-padding`: the key that ends a line ends a
line, and `onSubmit` is not said.

`capitalization` is a `KeyboardCapitalization`, what it asks of the keyboard: `Sentences` for what a person says, and it
falls back on none being asked, for names, addresses and what is typed to match. A keyboard is free not to do it, and what
it holds is never changed.

`contentDescription` is `aria-label`'s twin, a parameter as `modifier` does not reach the box.
Its parameters are `FieldParameters`, each named as its variable is, `hover-line` being `hoverLine`, given to one field as
`parameters`, or to all inside by `LocalField`.

## Parameters

Each is a CSS variable, set on the field or on anything around it, and falls back on a project's value or on this spec.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-field-radius` | its box's corners | `--blazer-radius-control` |
| `--blazer-field-height` | how high its box is drawn, or how low with `rows` | 38px |
| `--blazer-field-target` | how far a touch reaches, high | 48px |
| `--blazer-field-padding` | either side of what it holds | 10px |
| `--blazer-field-lines-padding` | above and below what it holds, with `rows` | `--blazer-space-2` |
| `--blazer-field-gap` | between its label, box and note | `--blazer-space-1` |
| `--blazer-field-font-size` | what it holds, its size | `--blazer-type-size-body` |
| `--blazer-field-line-height` | what it holds, its line | `--blazer-type-line-body` |
| `--blazer-field-ink` | what it holds | `--blazer-color-ink` |
| `--blazer-field-fill` | its box's ground | `--blazer-color-surface` |
| `--blazer-field-line` | its box's edge | `--blazer-color-line-strong` |
| `--blazer-field-hover-line` | its box's edge, hovered | `--blazer-color-ink-3` |
| `--blazer-field-placeholder` | its placeholder | `--blazer-color-ink-3` |
| `--blazer-field-ring` | its focus ring | `--blazer-color-accent` |
| `--blazer-field-readonly-fill` | its box's ground, read only | `--blazer-color-sunk` |
| `--blazer-field-error` | its edge, ring and note, with an error | `--blazer-color-bad-ink` |
| `--blazer-field-label-size` | its label's size | `--blazer-type-size-label` |
| `--blazer-field-label-line` | its label's line | `--blazer-type-line-label` |
| `--blazer-field-label-weight` | its label's weight | `--blazer-type-weight-strong` |
| `--blazer-field-label-ink` | its label | `--blazer-color-ink` |
| `--blazer-field-note-size` | its note's size | `--blazer-type-size-caption` |
| `--blazer-field-note-line` | its note's line | `--blazer-type-line-caption` |
| `--blazer-field-note-ink` | its hint | `--blazer-color-ink-3` |

## States

| State | How it looks |
| --- | --- |
| rest | what it holds, or its placeholder, on its fill, edged in its line |
| hover | its edge the hovered one, only where there is a pointer that hovers; an error's holds, as what is wrong stays said |
| focus | a 2px ring in `--blazer-field-ring`, 2px off the box, shown however it came, as writing needs to be seen |
| disabled | all of it at `--blazer-state-disabled`, taking nothing |
| readonly | on `--blazer-field-readonly-fill`, its edge not moved by a pointer: it can be read and copied, not changed |
| error | its edge, ring and note in `--blazer-field-error`, the note saying what is wrong |

Empty, holding words, with a hint and with several lines each go with the first four, and the gallery draws each.

## Motion

Full, Material's, by the project's named values, as far as a field has any: **colours** change over
`--blazer-motion-duration-state`. It has no ripple and no spring, as a box that moves under the words being written would
get in their way.

Under `prefers-reduced-motion` the change is at once.

## When to use it

Use it for words a person writes: one line where one will do, `rows` where they will say more. Every field has a label,
but one whose whole screen says what it is for, as a search. A placeholder shows what may go there, and is not a label: it
is gone once they write. A hint says what they need before they start; an error says what is wrong with what is there, and
what would mend it.

It is not for choosing among a few things: that is a chip. Nor for what stays on or off: that is a switch. Nor for a time
of the clock or a date: those are the time picker and the date picker.

## Rules of use

- A time of the clock or a date is never a field: a `type` of `time` is the time picker, and `date` or `datetime-local`
  the date picker, each the browser's own picker in a field, which `blazer check` counts as a piece. Left standing in the
  plan: "`blazer check` counts a browser's picker as a piece: an `input` or a `blazer-field` whose `type` is `time`, `date` or `datetime-local`. The field's spec stops offering those types." (s-held, dglazkov/crux#214, ask 2)
