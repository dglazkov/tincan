# Button

An action, in a word or two, with an icon before them where it has one. It is 32 high to look at and 48 to touch, and
higher where its label takes a second line.

Files: ../dev.ts, ../taken.ts, ../press.css, ../press.ts, ../announce.ts, ../action.css, ../action.ts, ../button.css, ../button.ts, ../src/lib.rs, ../blazer.js
Twin: Button.kt, Press.kt, Theme.kt

## Anatomy

    <blazer-button kind="primary">Send round</blazer-button>
    <blazer-button><svg slot="icon" ...></svg>Inbox</blazer-button>
    <blazer-button href="/log">Open the log</blazer-button>
    <form><blazer-button kind="primary" submit>Create</blazer-button></form>

- **Control**: a real button, or a real link with `href`; it holds still, so that a press leaves the reach of the next
  touch as it was. Its shadow part is `button`.
- **Target**: the control's reach, 48 each way around it, or as wide as the button where that is wider.
- **Face**: what is seen, and what moves: its fill, its edge, what it says.
- **Layer**: over the face, clipped to its corners: the hover and pressed tints and the ripple.
- **Icon**, the slot `icon`: a product's own, in the button's ink. It may be left out.
- **Label**, the default slot: one line wherever it fits. Where the button has all the width its place gives and the
  label is still longer, it wraps to a second line, both in the middle, and ends in an ellipsis past that. The button grows
  by that line, and its label is as far from its edges as one line is.
  That is for words alone: a label with an element of the page's own in it, as a playing card's face, stays on one line and
  its button as high as it says.

It says `click`, and the page does what it stands for. `disabled` takes no press, and one with an `href` goes nowhere
while it lasts. `pending` shows an in-flight async action: `run(task)` sets `pending` while a returned Promise is in flight
and clears it on settle (ignoring concurrent calls while pending). While `pending` is true, the control renders
`aria-busy="true"` and `aria-disabled="true"` without setting native `disabled` so keyboard focus stays put, ignores
repeat pointer or keyboard activations and blocks `href` navigation or `submit`, and centres a turning ring (using
`progress.css` geometry, standing still in `currentColor` under `prefers-reduced-motion`) over the hidden label and
icon (`visibility: hidden`) so the button keeps its width. If `pending` remains true for 1000 ms, a shared lazy polite
live region announces `pending-announcement` (`pendingAnnouncement`, `"Loading"` by default), cancelling the timer if it
clears or disconnects sooner. When slotted into `blazer-snackbar` (`slot="action"`), starting `pending` on click keeps
the snackbar open until the pending action settles. `href` goes somewhere, in the same tab or the `target` it names. `submit` sends the form it is in, by the
form's `requestSubmit`, so that the form's own check and `submit` run. `state="hover"`, `"focus"` or `"pressed"` draws
that state without being in it, for a gallery: never on a page.

`aria-label`, `aria-expanded`, `aria-haspopup`, `aria-current`, `aria-pressed` and `aria-keyshortcuts` on the element reach
its control, by attribute or property, as a reader meets that and not the element around it; the element keeps them, for a
page's own CSS. `Aria` says them to `blazer::button`. `aria-keyshortcuts` tells a reader the key, as `R` or `Control+K`: the
page listens for it (crux#795).

## Kinds

`kind` says which. With none, it is the first.

| Kind | Is |
| --- | --- |
| secondary | the plain one, edged: `--blazer-button-ink` on `--blazer-button-fill`, edged in `--blazer-button-line` |
| primary | the one thing to do next, filled in the accent, in the strong weight |
| subtle | what stands aside, as Cancel: no fill and no edge until it is hovered |
| danger | what cannot be undone, filled in `--blazer-color-bad-ink`, in the strong weight |

## Compose

Its twin, in the part `blazer-compose`, made to this spec:

    BlazerButton("Send round", onClick = { ... }, kind = ButtonKind.Primary)
    BlazerButton("Inbox", onClick = { ... }, icon = { Icon(...) })

`kind` is `ButtonKind`, by the same names. Its parameters are `ButtonParameters`, each named as its variable is,
`primary-fill` being `primaryFill`, given to one button as `parameters`, or to all inside by `LocalButton`. A colour left
unspecified is the theme's. `disabled`, `pending`, and `state = Shown.Hover`, `Focus` or `Pressed`, say what they do on a page: `pending` draws the
turning ring centred over the hidden label and icon without changing width and ignores clicks and keys while keeping
its full fill and opacity. A phone has no `href`, `target` or form: what goes somewhere or sends something does it in its `onClick`. What a page says by
`aria-` a screen says in `modifier`, by `Modifier.semantics`, as `contentDescription` and `expand`, which joins the control's own.
In a row with no end to it, a `horizontalScroll` or a `LazyRow`, it is as wide as its label. Its `height` is its least: a
phone's larger text may need more, and its label then keeps 3 above and below it, as a segmented control's does.

## Parameters

Each is a CSS variable, set on the button or on anything around it, and falls back on a project's value or on this spec.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-button-radius` | its corners, and its ring's | `--blazer-radius-chip` |
| `--blazer-button-height` | how high it is drawn with one line | 32px |
| `--blazer-button-target` | how far a touch reaches, each way | 48px |
| `--blazer-button-padding` | either side of what it says | 13px |
| `--blazer-button-gap` | between icon and word | 6px |
| `--blazer-button-icon` | its icon's size | 14px |
| `--blazer-button-font-size` | its word's size | `--blazer-type-size-label` |
| `--blazer-button-line-height` | its word's line | `--blazer-type-line-label` |
| `--blazer-button-weight` | its word's weight, secondary and subtle | `--blazer-type-weight-regular` |
| `--blazer-button-strong-weight` | its word's weight, primary and danger | `--blazer-type-weight-strong` |
| `--blazer-button-ring` | its focus ring | `--blazer-color-accent` |
| `--blazer-button-ink` | its word and icon | `--blazer-color-ink` |
| `--blazer-button-fill` | its ground | `--blazer-color-surface` |
| `--blazer-button-line` | its edge | `--blazer-color-line-strong` |
| `--blazer-button-hover-line` | its edge, hovered | `--blazer-color-ink-3` |
| `--blazer-button-primary-ink` | its word, primary | `--blazer-color-on-accent` |
| `--blazer-button-primary-fill` | its ground and edge, primary | `--blazer-color-accent-fill` |
| `--blazer-button-subtle-ink` | its word, subtle | `--blazer-color-ink-2` |
| `--blazer-button-subtle-hover-line` | its edge, subtle and hovered | `--blazer-color-line-strong` |
| `--blazer-button-danger-ink` | its word, danger | `--blazer-color-on-bad` |
| `--blazer-button-danger-fill` | its ground and edge, danger | `--blazer-color-bad-ink` |

## States

| State | How it looks |
| --- | --- |
| rest | its kind's ink on its kind's fill, edged in its kind's line |
| hover | the layer tinted in its ink by `--blazer-state-hover`, and its edge its kind's hovered one, only where there is a pointer that hovers |
| focus | a 2px ring in `--blazer-button-ring`, 2px off the button, shown to a keyboard and not to a press |
| pressed | the layer tinted by `--blazer-state-pressed`, the face at `--blazer-motion-press-button`, and a ripple |
| disabled | the face at `--blazer-state-disabled`, taking no press |
| pending | a turning ring in its ink centred over its hidden label and icon, keeping its width and focus while ignoring presses |

Every kind goes with each of them, and the gallery draws each.

## Motion

Full, Material's, by the project's named values:

- **Ripple**, from where it was pressed, or the button's nearest edge for a press in its margin, or its middle for a key:
  it grows to `--blazer-motion-ripple-scale` from `--blazer-motion-ripple-opacity` to none, over
  `--blazer-motion-duration-ripple`, on `--blazer-motion-easing-ripple`.
- **Spring**: the face goes to `--blazer-motion-press-button` and comes back as it is let go, over
  `--blazer-motion-duration-press`, on `--blazer-motion-easing-spring`.
- **Colours** change over `--blazer-motion-duration-state`.

Under `prefers-reduced-motion`, on Android its animator duration scale at nothing, none of it moves, and hover and pressed still show by their tints.

## When to use it

Use it for an action that goes somewhere or does something once. One primary for each thing at most: the rest are
secondary, or subtle where they only step back, as Cancel. Danger is for what cannot be undone, and asks before it does
it. A row of buttons keeps 8 between them, so that no button's touch reaches over another's.

Keep its label to a word or two: the second line is for a narrow place or a person's larger text, not for a sentence. In a
row, wrap the row before the label.

It is not for choosing among a few things in place: that is a chip. Nor for what stays on or off: that is a switch. Where
an icon says it all and there is no room for a word, it is an icon button; a screen's one main action, held over what
scrolls, is a floating action.

## Rules of use

- A button has a chip's corners, by the same value, so that the two side by side are one set. "Buttons and switch
  outlines have a different border radius than chips, looks ugly." (Dimitri, dglazkov/crux#153, on the page
  crux/146-144-blazer-gallery)
