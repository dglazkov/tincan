# Switch

On or off, its word beside it, for what stays as it was left. It is 30 high to look at and 48 to touch.

Files: ../dev.ts, ../taken.ts, ../press.css, ../press.ts, ../form-internals.ts, ../switch.css, ../switch.ts, ../src/lib.rs, ../blazer.js
Twin: Switch.kt, Press.kt, Theme.kt

## Anatomy

    <blazer-switch checked>Robot</blazer-switch>

- **Control**: a real button of role `switch`, saying `aria-checked`; it holds still, so that a press leaves the reach of
  the next touch as it was. Its shadow part is `switch`.
- **Target**: the control's reach, 48 each way around it, or as wide as the switch where that is wider.
- **Face**: the word and the track, together.
- **Layer**: over the face, clipped to its corners: the hover and pressed tints.
- **Label**, the default slot: one line, before the track, ending in an ellipsis inside what holds it.
- **Track**: the 36 by 20 the thumb moves along, in `--blazer-switch-off` or `--blazer-switch-on`.
- **Thumb**: what moves: at the track's left end off, at its right end on.

A press turns it over, as a checkbox's does, and it says `change`. `checked` is an attribute and a property: a page whose
answer comes later sets it back where the answer is no. `disabled` takes no press. `state="hover"`, `"focus"` or
`"pressed"` draws that state without being in it, for a gallery: never on a page.

`aria-label`, `aria-expanded`, `aria-haspopup`, `aria-current` and `aria-keyshortcuts` on the element reach its control, by
attribute or property, as a reader meets that and not the element around it; the element keeps them, for a page's own CSS.
`Aria` says them to `blazer::switch`.
`aria-pressed` it does not say: its state is `checked`.

## Compose

Its twin, in the part `blazer-compose`, made to this spec:

    BlazerSwitch("Robot", checked = on, onChange = { on = it })

As every control of Compose's, it does not turn itself over: it says `onChange` with what it would turn over to, and the
screen sets `checked`. Its parameters are `SwitchParameters`, each named as its variable is, `track-height` being
`trackHeight`, given to one switch as `parameters`, or to all inside by `LocalSwitch`. A colour left unspecified is the
theme's. `disabled`, and `state = Shown.Hover`, `Focus` or `Pressed`, say what they do on a page. Material's own switch
is 52 by 32, and takes no size: this is the spec's, drawn by hand. What a page says by `aria-` a screen says in `modifier`,
by `Modifier.semantics`, as `contentDescription` and `expand`, which joins the control's own.
In a row with no end to it, a `horizontalScroll` or a `LazyRow`, it is as wide as its label.

## Parameters

Each is a CSS variable, set on the switch or on anything around it, and falls back on a project's value or on this spec.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-switch-radius` | the corners of its layer, and its ring's | `--blazer-radius-chip` |
| `--blazer-switch-height` | how high it is drawn | 30px |
| `--blazer-switch-target` | how far a touch reaches, each way | 48px |
| `--blazer-switch-padding` | before its word | 10px |
| `--blazer-switch-gap` | between word and track | `--blazer-space-2` |
| `--blazer-switch-font-size` | its word's size | `--blazer-type-size-label` |
| `--blazer-switch-line-height` | its word's line | `--blazer-type-line-label` |
| `--blazer-switch-weight` | its word's weight | `--blazer-type-weight-regular` |
| `--blazer-switch-ink` | its word | `--blazer-color-ink-2` |
| `--blazer-switch-ring` | its focus ring | `--blazer-color-accent` |
| `--blazer-switch-off` | its track, off | `--blazer-color-line-strong` |
| `--blazer-switch-on` | its track, on | `--blazer-color-robot` |
| `--blazer-switch-thumb` | its thumb | `--blazer-color-thumb` |
| `--blazer-switch-width` | its track's width | 36px |
| `--blazer-switch-track-height` | its track's height | 20px |
| `--blazer-switch-inset` | between thumb and track | 2px |

## States

| State | How it looks |
| --- | --- |
| rest | its thumb at the left, on `--blazer-switch-off` |
| hover | the layer tinted in its ink by `--blazer-state-hover`, only where there is a pointer that hovers |
| focus | a 2px ring in `--blazer-switch-ring`, 2px off the switch, shown to a keyboard and not to a press |
| pressed | the layer tinted by `--blazer-state-pressed`, the thumb at `--blazer-motion-press-thumb` |
| checked | its thumb at the right, on `--blazer-switch-on` |
| disabled | the face at `--blazer-state-disabled`, taking no press |

Checked goes with each of the others, and the gallery draws each of them both ways.

## Motion

Full, Material's, by the project's named values:

- **Spring**: the thumb goes to the other end, and grows to `--blazer-motion-press-thumb` while it is pressed, over
  `--blazer-motion-duration-press`, on `--blazer-motion-easing-spring`.
- **Colours**: the track changes over `--blazer-motion-duration-state`.

It has no ripple: the thumb is what answers a press, as Full's switch has it.

Under `prefers-reduced-motion`, on Android its animator duration scale at nothing, none of it moves: the thumb is at its end at once, and hover and pressed still show by
their tints.

## When to use it

Use it for what stays on or off until it is turned over, where it takes effect at once, as a project's robot. Its word
says what is on, not what a press will do.

It is not for an action done once: that is a button. Nor for choosing among a few things: that is a chip, or the segmented control where one is always chosen.

## Rules of use

- A switch's hover, press and ring have a chip's corners, by the same value, so that it sits with the rest of the set.
  "Buttons and switch outlines have a different border radius than chips, looks ugly." (Dimitri, dglazkov/crux#153, on the page crux/146-144-blazer-gallery)
