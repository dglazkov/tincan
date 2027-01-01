# Checkbox

One of many, ticked to be acted on together, as ideas picked to shape at once; or a thing done, ticked as it is done, as a
step of a checklist. A ring of 22, filled and ticked when it is ticked. It is 30 high to look at and 48 to touch.

Files: ../dev.ts, ../taken.ts, ../press.css, ../press.ts, ../form-internals.ts, ../checkbox.css, ../checkbox.ts, ../src/lib.rs, ../blazer.js
Twin: Checkbox.kt, Press.kt, Theme.kt

## Anatomy

    <blazer-checkbox checked>Shape together</blazer-checkbox>
    <blazer-checkbox aria-label="#1166"></blazer-checkbox>

- **Control**: a label, holding a real checkbox laid over all it reaches, drawn by nothing of its own, so that a press,
  Space and a reader are the browser's own; it holds still, so that a press leaves the reach of the next touch as it was.
  Its shadow part is `checkbox`.
- **Target**: the checkbox itself, 48 each way around the control, or as wide as the control where that is wider.
- **Face**: the box and the word, together.
- **Layer**: over the face, clipped to its corners: the hover and pressed tints.
- **Box**: the ring of 22, its line 2 in `--blazer-checkbox-off`; ticked, filled with `--blazer-checkbox-on`.
- **Tick**: in the box, in `--blazer-checkbox-tick`, shown only when ticked.
- **Label**, the default slot: one line, after the box, ending in an ellipsis inside what holds it. With none, the face is
  the box and its inset alone, 30 across, and the element's `aria-label` names it.

A press or Space ticks it, or takes the tick away, and it says `change`; Enter does nothing, as a checkbox's. `checked` is
an attribute and a property: a page whose answer comes later sets it back. `disabled` takes no press. `state="hover"`,
`"focus"` or `"pressed"` draws that state without being in it, for a gallery: never on a page.

`aria-label`, `aria-expanded`, `aria-haspopup`, `aria-current` and `aria-keyshortcuts` on the element reach its checkbox, by
attribute or property, as a reader meets that and not the element around it; the element keeps them, for a page's own CSS.
`Aria` says them to `blazer::checkbox`. `aria-pressed` it does not say: its state is `checked`.

## Compose

Its twin, in the part `blazer-compose`, made to this spec:

    BlazerCheckbox(checked = picked, onChange = { picked = it }, label = "Shape together")

As every control of Compose's, it does not turn itself over: it says `onChange` with what it would turn over to, and the
screen sets `checked`. With no label, a screen names it in `modifier`, by `Modifier.semantics { contentDescription = … }`,
as a page does by `aria-label`. Its parameters are `CheckboxParameters`, each named as its variable is, `font-size` being
`fontSize`, given to one checkbox as `parameters`, or to all inside by `LocalCheckbox`. A colour left unspecified is the
theme's. `disabled`, and `state = Shown.Hover`, `Focus` or `Pressed`, say what they do on a page. Material's own checkbox
is a square of 18, and takes no size: this is the spec's, drawn by hand.

## Parameters

Each is a CSS variable, set on the checkbox or on anything around it, and falls back on a project's value or on this spec.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-checkbox-radius` | the corners of its layer, and its ring's | `--blazer-radius-chip` |
| `--blazer-checkbox-height` | how high it is drawn | 30px |
| `--blazer-checkbox-target` | how far a touch reaches, each way | 48px |
| `--blazer-checkbox-inset` | before its box, and after it where it has no word | 4px |
| `--blazer-checkbox-padding` | after its word | 10px |
| `--blazer-checkbox-gap` | between box and word | `--blazer-space-2` |
| `--blazer-checkbox-font-size` | its word's size | `--blazer-type-size-label` |
| `--blazer-checkbox-line-height` | its word's line | `--blazer-type-line-label` |
| `--blazer-checkbox-weight` | its word's weight | `--blazer-type-weight-regular` |
| `--blazer-checkbox-ink` | its word | `--blazer-color-ink-2` |
| `--blazer-checkbox-ring` | its focus ring | `--blazer-color-accent` |
| `--blazer-checkbox-box` | its box, across | 22px |
| `--blazer-checkbox-line` | its box's line | 2px |
| `--blazer-checkbox-off` | its box's line, not ticked | `--blazer-color-line-strong` |
| `--blazer-checkbox-on` | its box, ticked | `--blazer-color-accent-fill` |
| `--blazer-checkbox-tick` | its tick | `--blazer-color-on-accent` |

## States

| State | How it looks |
| --- | --- |
| rest | an empty ring in `--blazer-checkbox-off` |
| hover | the layer tinted in its ink by `--blazer-state-hover`, only where there is a pointer that hovers |
| focus | a 2px ring in `--blazer-checkbox-ring`, 2px off the checkbox, shown to a keyboard and not to a press |
| pressed | the layer tinted by `--blazer-state-pressed` |
| checked | its box filled with `--blazer-checkbox-on`, the tick in it |
| disabled | the face at `--blazer-state-disabled`, taking no press |

Checked goes with each of the others, and the gallery draws each of them both ways.

## Motion

- **Colours**: the box fills, and its tick shows, over `--blazer-motion-duration-state`.

It has no ripple and no spring: the tick is what answers a press. Under `prefers-reduced-motion`, on Android its animator
duration scale at nothing, the tick is there at once.

## When to use it

Use it to pick one or more of many to act on together, as the ideas of a list picked to shape at once, its action
elsewhere, in a bar that counts them. Picking does nothing by itself until that action is pressed.

Use it too for a thing a person has done, ticked as it is done, as each step of a checklist: one with no word, named by its
`aria-label`, beside the step's own words. Unlike a pick, that tick records the thing done at once, and needs no action
after it; the last tick of a list may itself be the answer the list was asked for.

It is not for what is on or off and takes effect at once: that is a switch; a thing done is not on or off, it is done.
Nor for choosing what a list shows: that is a chip. Nor for one of a few, one always chosen: that is the segmented control.

## Rules of use

- A check picks one of many to act on together; a switch turns something on. "Let's allow me to click on several ideas at
  once to combine them into one shaping." (Dimitri, dglazkov/nerd#1345)
- A thing a person has done is ticked, not pressed: a step of a checklist is a checkbox, never a **Done** button. "there
  should not be a "done" button -- IT LOOKS LIKE A BUTTON, but rather a checkbox-style UX" (Dimitri, dglazkov/nerd#1460)
