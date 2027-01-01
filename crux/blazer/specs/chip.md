# Chip

A word, with an icon before it where it has one, pressed to choose. It is 32 high to look at and 48 to touch.

Files: ../dev.ts, ../taken.ts, ../press.css, ../press.ts, ../chip.css, ../chip.ts, ../src/lib.rs, ../blazer.js
Twin: Chip.kt, Press.kt, Theme.kt

## Anatomy

    <blazer-chip selected>All · 8</blazer-chip>
    <blazer-chip><svg slot="icon" ...></svg>Needs you · 3</blazer-chip>

- **Button**: holds still, so that a press leaves the reach of the next touch as it was. Its shadow part is `chip`.
- **Target**: the button's reach, 48 each way around it, or as wide as the chip where that is wider.
- **Face**: what is seen, and what moves: its fill, its edge, what it says. It is as wide as its word, or fills what the
  chip is given, a width, a flex row's room or a grid's cell, with its word in the middle, as a pair of halves has it.
- **Layer**: over the face, clipped to its corners: the hover and pressed tints and the ripple.
- **Icon**, the slot `icon`: a product's own, in the chip's ink. It may be left out.
- **Label**, the default slot: one line, ending in an ellipsis inside what holds it.

A page sets `selected`, an attribute and a property. The chip does not choose itself: it says `click`, and the page
sets it, as only the page knows whether one or several are chosen. `disabled` takes no press. `state="hover"`,
`"focus"` or `"pressed"` draws that state without being in it, for a gallery: never on a page.

`aria-label`, `aria-expanded`, `aria-haspopup`, `aria-current` and `aria-keyshortcuts` on the element reach its button, by
attribute or property, as a reader meets that and not the element around it; the element keeps them, for a page's own CSS.
`Aria` says them to `blazer::chip`.
Its button's `aria-pressed` is its `selected`, whatever the page says of the element.

## Compose

Its twin, in the part `blazer-compose`, made to this spec:

    BlazerChip("All · 8", onClick = { ... }, selected = true)
    BlazerChip("Needs you · 3", onClick = { ... }, icon = { Icon(...) })

It says `onClick`, and the screen sets `selected`, as on a page. Its parameters are `ChipParameters`, each named as its
variable is, `selected-ink` being `selectedInk`, given to one chip as `parameters`, or to all inside by `LocalChip`.
A colour left unspecified is the theme's. `disabled`, and `state = Shown.Hover`, `Focus` or `Pressed`, say what they do
on a page. Its reach is Compose's own touch target, which gives a touch between two chips to the nearer. A `modifier` that
gives it a width, or `weight`, it fills, its word in the middle. What a page says by `aria-` a screen says in `modifier`, by
`Modifier.semantics`, as `contentDescription` and `expand`, which joins the control's own.
In a row with no end to it, a `horizontalScroll` or a `LazyRow`, it is as wide as its label.

## Parameters

Each is a CSS variable, set on the chip or on anything around it, and falls back on a project's value or on this spec.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-chip-radius` | its corners | `--blazer-radius-chip` |
| `--blazer-chip-height` | how high it is drawn | 32px |
| `--blazer-chip-target` | how far a touch reaches, each way | 48px |
| `--blazer-chip-padding` | either side of what it says | `--blazer-space-3` |
| `--blazer-chip-gap` | between icon and word | `--blazer-space-1` |
| `--blazer-chip-icon` | its icon's size | 16px |
| `--blazer-chip-font-size` | its word's size | `--blazer-type-size-label` |
| `--blazer-chip-line-height` | its word's line | `--blazer-type-line-label` |
| `--blazer-chip-weight` | its word's weight | `--blazer-type-weight-medium` |
| `--blazer-chip-ink` | its word and icon | `--blazer-color-ink-2` |
| `--blazer-chip-fill` | its ground | transparent |
| `--blazer-chip-line` | its edge | `--blazer-color-line-strong` |
| `--blazer-chip-selected-ink` | its word, selected | `--blazer-color-ground` |
| `--blazer-chip-selected-fill` | its ground and edge, selected | `--blazer-color-ink` |
| `--blazer-chip-ring` | its focus ring | `--blazer-color-accent` |

## States

| State | How it looks |
| --- | --- |
| rest | `--blazer-chip-ink` on `--blazer-chip-fill`, edged in `--blazer-chip-line` |
| hover | the layer tinted in the chip's ink by `--blazer-state-hover`, only where there is a pointer that hovers |
| focus | a 2px ring in `--blazer-chip-ring`, 2px off the chip, shown to a keyboard and not to a press |
| pressed | the layer tinted by `--blazer-state-pressed`, the face at `--blazer-motion-press-chip`, and a ripple |
| selected | `--blazer-chip-selected-ink` on `--blazer-chip-selected-fill`, and its edge the same |
| disabled | the face at `--blazer-state-disabled`, taking no press |

Selected goes with each of the others, and the gallery draws each of them both ways.

## Motion

Full, Material's, by the project's named values:

- **Ripple**, from where it was pressed, or the chip's nearest edge for a press in its margin, or its middle for a key:
  it grows to `--blazer-motion-ripple-scale` from `--blazer-motion-ripple-opacity` to none, over
  `--blazer-motion-duration-ripple`, on `--blazer-motion-easing-ripple`.
- **Spring**: the face goes to `--blazer-motion-press-chip` and comes back as it is let go, over
  `--blazer-motion-duration-press`, on `--blazer-motion-easing-spring`.
- **Colours** change over `--blazer-motion-duration-state`.

Under `prefers-reduced-motion`, on Android its animator duration scale at nothing, none of it moves, and hover and pressed still show by their tints.

## When to use it

Use it to choose among a few things in place, as a row of filters, where what is chosen stays in view. A row keeps 8
between chips, across and down, so that no chip's touch reaches over another's, and a row that scrolls has 8 above and
below it, or the scrolling clips what can be touched. A row of filters hides one that has nothing, rather than disabling
it, where it can.

It is not for an action that goes somewhere or does something once: that is a button. Nor for saying what something is,
with nothing to press: that is a badge. Nor for one of a few where one is always chosen, as two views of a thing: that is the
segmented control. Nor for the sections of a screen: those are tabs.

## Rules of use

- Every filter on every screen is this chip, so that the same job looks the same everywhere. "filter controls are not
  consistent with the rest of the UI on the phone. make them match filter controls on project pages" (Dimitri,
  dglazkov/nerd#495, from the phone's project view of nerd, Oct 25, 2026)
- A filter is a chip, not a button. "don't match the rest of the style. Can they be tidy little chips?" (Dimitri,
  dglazkov/nerd#279, on the page nerd/254-nerd254-review, of the project filters on What's new)
