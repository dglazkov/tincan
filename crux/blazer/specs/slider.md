# Slider

One number of a range, where how it looks or feels matters more than the number itself, as a tower's radius: dragged, or
stepped with the arrow keys. Its track is 30 high to look at and 48 to touch.

Files: ../dev.ts, ../taken.ts, ../form-internals.ts, ../range.ts, ../typed.ts, ../typed.css, ../slider.css, ../slider.ts, ../src/lib.rs, ../blazer.js
Twin: Slider.kt, Press.kt, Theme.kt

## Anatomy

    <blazer-slider label="Radius" min="2.5" max="4.5" step="0.25" value="3"></blazer-slider>
    <blazer-slider label="Radius" min="2.5" max="4.5" step="0.25" value="3" value-text="3 m"></blazer-slider>
    <blazer-slider aria-label="Animation phase" max="1" step="0.005" value="0"></blazer-slider>
    <blazer-slider label="Cutoff" min="20" max="20000" step="any" value="1200" default="1200" typed></blazer-slider>

- **Label**, the attribute `label`: one line above the track, ending in an ellipsis. With none, the track and the value
  share a line, and the element's `aria-label` names it. `aria-label` is what a reader hears in place of a label too, on the
  input they meet; `aria_label` says it to `blazer::slider`.
- **Value**: the number it holds, at the end of the label's line, or of the track's where it has no label. `value-text`,
  `valueText` as a property, is what it says in place of that number, in the page's words, as `3 m`; a reader hears it too.
  The page sets it again on each `input`, as it says what it said until then.
- **Control**: a real range input, over the whole track and 48 high, drawn by nothing of its own, so that a drag, a press
  on the track, the arrow keys, Page Up, Page Down, Home, End and a reader are the browser's own. Its shadow part is `slider`.
- **Track**: as wide as what holds the slider, filled from its start to the thumb. Right to left, its start is the right.
- **Thumb**: a circle at the number it holds. The **halo** around it is its hover and pressed tint.

It is a number of a range, and keeps the rules every one keeps, as the set's rules say. It holds `value`, a number: an
attribute, what it starts with and what a form's reset goes back to, and a property, what it holds now. `min`, `max` and
`step` are numbers, 0, 100 and 1 where none is given. What it holds is always one a range input could: between `min` and
`max`, and a whole number of steps from `min`, the nearest to what it was given; with no `value`, the middle of its range.
A `max` that is no whole number of steps from `min` is never reached. Where `step` is `any`, it holds any number of its
range, as it was given.

It says `input` as it moves and `change` as it is let go, each with `value` already the new one; a key says both. A page
setting `value` says neither.

`default` is a number it goes back to on a double-click, Delete or Backspace, saying `input` and `change`; with none, they
do nothing. A form's reset still goes back to the attribute `value`. `typed` lets a person type its number: a press on its
value, or Enter, puts a box where the value stands, its words selected. Enter or leaving the box keeps what was typed, held
as any value is, and Escape leaves it as it was. Typed words are a number by `parseFloat`, or by the property `parse`, a
page's function from the words to a number or NaN, so that a cutoff takes "2.5k". With neither `default` nor `typed`, these
keys and presses do what a range input's do, which is nothing. It is a member of the form it is in, by its `name`, and a fieldset around it disables it.
`disabled` takes no press nor key. `state="hover"`, `"focus"`, `"pressed"` or `"typing"` draws that state without being in it, for a
gallery: never on a page. Where it was moved to before the script has run stays, as the script takes over.

## Compose

Its twin, in the part `blazer-compose`, made to this spec:

    BlazerSlider(radius, { radius = it }, label = "Radius", min = 2.5f, max = 4.5f, step = 0.25f, valueText = "$radius m")

It says `onValueChange` as it moves, and the screen sets `value`, as with every control of Compose's; and `onChange` as it
is let go. With no label, a screen names it by `contentDescription`. Its drag, its keys and what TalkBack steps it by are
Material's Slider's, its track and thumb the spec's. Its parameters are `SliderParameters`, each named as its variable is,
`thumb-size` being `thumbSize`, given to one slider as `parameters`, or to all inside by `LocalSlider`. A colour left
unspecified is the theme's. `disabled`, and `state = Shown.Hover`, `Focus` or `Pressed`, say what they do on a page. Its
range ends at the last of its steps. Compose has no form, so it has no name.

    BlazerSlider(cutoff, { cutoff = it }, label = "Cutoff", min = 20f, max = 20000f, default = 1200f, typed = true)

`default` is what a double-tap, Delete or Backspace take it back to, and TalkBack's **Reset**, saying `onValueChange` and
`onChange`; with none, they do nothing. With `typed`, a press on its value, Enter, or TalkBack's **Type a value** puts a box
where its value stands, its words selected, on a keyboard of numbers, signed where its range goes below 0. Done, Enter or
leaving the box keeps what was typed, held as any value is; Escape leaves it as it was. Typed words are a number by
`parseNumber`, as `parseFloat` reads them, or by `parse`, which asks for a keyboard of letters. `typing` draws the box
without its being typed in, as `state` draws the others.

## Parameters

Each is a CSS variable, set on the slider or on anything around it, and falls back on a project's value or on this spec.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-slider-height` | how high the track's line is | 30px |
| `--blazer-slider-target` | how far a touch reaches, high | 48px |
| `--blazer-slider-gap` | between its label or its track, and its value | `--blazer-space-2` |
| `--blazer-slider-track` | how thick its track is | 4px |
| `--blazer-slider-off` | its track | `--blazer-color-line-strong` |
| `--blazer-slider-on` | its track, up to the thumb | `--blazer-color-accent-fill` |
| `--blazer-slider-thumb-size` | its thumb, across | 18px |
| `--blazer-slider-thumb` | its thumb, and its halo | `--blazer-color-accent-fill` |
| `--blazer-slider-halo` | its halo, across | 30px |
| `--blazer-slider-ring` | its focus ring | `--blazer-color-accent` |
| `--blazer-slider-label-size` | its label's size | `--blazer-type-size-label` |
| `--blazer-slider-label-line` | its label's line | `--blazer-type-line-label` |
| `--blazer-slider-label-weight` | its label's weight | `--blazer-type-weight-strong` |
| `--blazer-slider-label-ink` | its label | `--blazer-color-ink` |
| `--blazer-slider-value-size` | its value's size | `--blazer-type-size-label` |
| `--blazer-slider-value-line` | its value's line | `--blazer-type-line-label` |
| `--blazer-slider-value-ink` | its value | `--blazer-color-ink-2` |

## States

| State | How it looks |
| --- | --- |
| rest | its track filled to its thumb, its label and its value |
| hover | the halo around its thumb at `--blazer-state-hover`, only where there is a pointer that hovers |
| focus | a 2px ring in `--blazer-slider-ring`, 2px off the thumb, shown to a keyboard and not to a press |
| pressed | the halo at `--blazer-state-pressed`, and the thumb grown by `--blazer-motion-press-thumb` |
| disabled | all of it at `--blazer-state-disabled`, taking no press |
| typing | a box where its value stands, in its value's size, ringed in `--blazer-slider-ring`, with `typed` |

With a label, in the page's words and with no label each go with every state, and the gallery draws each.

## Motion

- **Thumb**: grows as it is pressed, over `--blazer-motion-duration-press` on `--blazer-motion-easing-spring`.
- **Halo**: comes and goes over `--blazer-motion-duration-state`.

Where it stands moves at once, as a thumb that lags is not under the finger. It has no ripple: the thumb is what answers a
press. Under `prefers-reduced-motion` the thumb does not grow and the halo is there at once.

## When to use it

Use it for a number between two ends that a person finds by trying, as what they see changes while it moves: a radius, an
age, how strong a wind is. What it changes shows as it moves, on `input`, and is kept once it is let go, on `change`.

It is not for a number a person knows and would type: that is a field of type `number`. Nor for one of a few, each with a
word: that is the segmented control. Nor for how far something has come: that is the progress indicator.

## Rules of use

- A dial is this slider, never a range input of the screen's own, which `blazer check` counts as the piece
  `input[type=range]`, and as `blazer-field[type=range]` in a field. "Are we using Blazer to build the bench?" (Dimitri, dglazkov/reverie#175)
