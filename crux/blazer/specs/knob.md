# Knob

One number of a range turned on a dial, where many numbers stand close, as an instrument's panel: dragged up or down,
turned with the wheel or the arrow keys, or typed. Its dial is 32, 40 or 56 across to look at, and 48 to touch.

Files: ../dev.ts, ../taken.ts, ../form-internals.ts, ../range.ts, ../typed.ts, ../typed.css, ../knob.css, ../knob.ts, ../src/lib.rs, ../blazer.js

## Anatomy

    <blazer-knob label="Resonance" value="62" default="20" value-text="62%"></blazer-knob>
    <blazer-knob label="Pan" min="-100" max="100" value="0" default="0" value-text="C" bipolar></blazer-knob>
    <blazer-knob label="Cutoff" min="20" max="20000" step="any" value="1200" size="large" readout="swap"></blazer-knob>
    <blazer-knob aria-label="Drive" size="small"></blazer-knob>

- **Dial**: an arc of 270 degrees, from its least at the lower left to its most at the lower right, filled from its start to
  the number it holds; with `bipolar`, from 12 o'clock, as a pan's, whose rest is its middle. On it a **cap**, and a
  **pointer** from the cap's middle toward the number, drawn by where its end is. The **halo** over the cap is its hover
  and pressed tint, and the **ring** around it its focus. `size` is `small`, `medium` or `large`: a dial of 32, 40 or 56,
  medium where none is given, each in a reach at least 48 across.
- **Control**: a real range input, over the whole reach, drawn by nothing of its own, so that a reader and the form are the
  browser's own. Its shadow part is `knob`.
- **Label**, the attribute `label`: one line under the dial. With none, the element's `aria-label` names it to a reader;
  `aria_label` says it to `blazer::knob`.
- **Value**: the number it holds, under its label. `value-text`, `valueText` as a property, is what it says in place of that
  number, in the page's words, as `62%`; a reader hears it too. The page sets it again on each `input`. With
  `readout="swap"` and a label, it shows its label alone, and its value in the label's place while it is pointed at, turned
  or focused, as on a dense panel.

It is a number of a range, and keeps the rules every one keeps, as the set's rules say. It holds `value`, a number: an
attribute, what it starts with and what a form's reset goes back to, and a property, what it holds now. `min`, `max` and
`step` are numbers, 0, 100 and 1 where none is given. What it holds is always a whole number of steps from `min`, between
`min` and `max`, the nearest to what it was given; with no `value`, the middle of its range. Where `step` is `any`, it holds
any number of its range, as it was given.

A drag up or down turns it: 200 px is its whole sweep, and 2000 px with Shift, anchored again where Shift is pressed or let
go. A press alone moves nothing. An arrow key, or a notch of the wheel, moves a hundredth of its range in whole steps, and
with Shift one step; where `step` is `any`, with Shift a thousandth. Page Up and Page Down move a tenth, and Home and End go
to its ends. A turn of the wheel that begins over it turns it, with no press first, until the wheel has rested 250 ms, and a
scroll that began elsewhere on the page passes over it. A wheel turns it by how far it went, however many moves said it: a
notch is 100 px, or three lines, so that a trackpad's swipe of many small moves turns it as far as a mouse's wheel turned
as far, and a swipe that turns back starts its notch again.

It says `input` as it moves and `change` as it is let go, each with `value` already the new one; a key or a notch of the
wheel says both. A page setting `value` says neither.

`default` is a number it goes back to on a double-click, Delete or Backspace, saying `input` and `change`; with none, they
do nothing. A form's reset still goes back to the attribute `value`. Its value is always one a person can type: a press on
it, or Enter, puts a box where it stands, its words selected. Enter or leaving the box keeps what was typed, held as any
value is, and Escape leaves it as it was. Typed words are a number by `parseFloat`, or by the property `parse`, a page's
function from the words to a number or NaN, so that a cutoff takes "2.5k".

It is a member of the form it is in, by its `name`, and a fieldset around it disables it. `disabled` takes no press nor
key. `state="hover"`, `"focus"`, `"pressed"` or `"typing"` draws that state without being in it, for a gallery: never on a
page. Where it was moved to before the script has run stays, as the script takes over.

## Parameters

Each is a CSS variable, set on the knob or on anything around it, and falls back on a project's value or on this spec. A
page gives a knob another fill by `--blazer-knob-fill`, as an instrument's second colour for what modulates.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-knob-size` | its dial, across, medium | 40px |
| `--blazer-knob-size-small` | its dial, across, small | 32px |
| `--blazer-knob-size-large` | its dial, across, large | 56px |
| `--blazer-knob-target` | how far a touch reaches, across and high | 48px |
| `--blazer-knob-gap` | between its dial and its words | `--blazer-space-1` |
| `--blazer-knob-track` | its arc, and the cap's edge | `--blazer-color-line-strong` |
| `--blazer-knob-fill` | its arc, up to its number | `--blazer-color-accent-fill` |
| `--blazer-knob-cap` | its cap | `--blazer-color-surface` |
| `--blazer-knob-pointer` | its pointer, and its halo | `--blazer-color-ink` |
| `--blazer-knob-ring` | its focus ring, and the ring of its box | `--blazer-color-accent` |
| `--blazer-knob-label-size` | its label's size | `--blazer-type-size-caption` |
| `--blazer-knob-label-line` | its label's line | `--blazer-type-line-caption` |
| `--blazer-knob-label-weight` | its label's weight | `--blazer-type-weight-strong` |
| `--blazer-knob-label-ink` | its label | `--blazer-color-ink` |
| `--blazer-knob-value-size` | its value's size | `--blazer-type-size-caption` |
| `--blazer-knob-value-line` | its value's line | `--blazer-type-line-caption` |
| `--blazer-knob-value-ink` | its value | `--blazer-color-ink-2` |

## States

| State | How it looks |
| --- | --- |
| rest | its arc filled to its number, its pointer at it, its label and its value |
| hover | the halo over its cap at `--blazer-state-hover`, only where there is a pointer that hovers |
| focus | a 1.5 ring in `--blazer-knob-ring` around its cap, shown to a keyboard and not to a press |
| pressed | the halo at `--blazer-state-pressed`, while it is dragged |
| disabled | all of it at `--blazer-state-disabled`, taking no press |
| typing | a box where its value stands, in its value's size, ringed in `--blazer-knob-ring` |

With a label, with `readout="swap"` and with no label each go with every state, and the gallery draws each. With
`readout="swap"`, hover, focus, pressed and the state of being dragged show its value in its label's place.

## Motion

- **Halo**: comes and goes over `--blazer-motion-duration-state`.

Its arc and pointer move at once, as a dial that lags is not under the finger. It has no ripple. Under
`prefers-reduced-motion` the halo is there at once.

## When to use it

Use it for a number between two ends, where many such numbers stand close together and each is found by trying, as an
instrument's cutoff, resonance and mix on one panel: a knob takes 48 across where a slider takes a line. What it changes
shows as it turns, on `input`, and is kept once it is let go, on `change`.

Where a number has a screen's width to itself, as a tower's radius, that is the slider. Where a person knows the number
and would type it, with no need to try it, that is a field of type `number`. Nor is it for one of a few, each with a word:
that is the segmented control.

## Rules of use

- A dial is this knob, never one a screen draws of its own, which `blazer check` counts as the piece `[role=slider]` where a
  screen writes it by hand; a real range input is the slider's piece. "Keep three, share rules" (Dimitri, Dec 11, 2026, on
  Explore of dglazkov/crux#484)
- A turn of the wheel that begins over a knob turns it until the wheel has rested 250 ms, and a scroll that began elsewhere
  on the page passes over every knob it meets: a page never takes the wheel from a knob, nor gives it one. "Keep new wheel
  rule" (Dimitri, Dec 11, 2026, 10:48 PM, on Explore of dglazkov/crux#484)
