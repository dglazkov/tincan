# Icon button

A button with no word: an action everyone knows by its icon, as back, a menu or send. It is 32 across to look at and 48 to
touch.

Files: ../dev.ts, ../taken.ts, ../press.css, ../press.ts, ../announce.ts, ../action.css, ../action.ts, ../icon-button.css, ../icon-button.ts, ../src/lib.rs, ../blazer.js
Twin: IconButton.kt, Press.kt, Theme.kt

## Anatomy

    <blazer-icon-button label="Search"><svg slot="icon" ...></svg></blazer-icon-button>
    <blazer-icon-button label="Send" kind="primary" submit><svg slot="icon" ...></svg></blazer-icon-button>
    <blazer-icon-button label="Back" kind="subtle" href="/"><svg slot="icon" ...></svg></blazer-icon-button>

- **Control**: a real button, or a real link with `href`; it holds still, so that a press leaves the reach of the next
  touch as it was. Its shadow part is `button`.
- **Target**: the control's reach, 48 each way around it.
- **Face**: what is seen, and what moves: its fill, its edge, its icon.
- **Layer**: over the face, clipped to its corners: the hover and pressed tints and the ripple.
- **Icon**, the slot `icon`: a product's own, in the icon button's ink.
- **Label**, the attribute `label`: what it is called, always given, as nothing else says it to one who cannot see the
  icon. It is the control's name, and what a pointer held over its face is told. `blazer mock` refuses one without it.

It says `click`, and the page does what it stands for. `disabled` takes no press, and one with an `href` goes nowhere
while it lasts. `pending` shows an in-flight async action: `run(task)` sets `pending` while a returned Promise is in flight
and clears it on settle (ignoring concurrent calls while pending). While `pending` is true, the control renders
`aria-busy="true"` and `aria-disabled="true"` without setting native `disabled` so keyboard focus stays put, ignores
repeat pointer or keyboard activations and blocks `href` navigation or `submit`, and centres a turning ring (using
`progress.css` geometry, standing still in `currentColor` under `prefers-reduced-motion`) over the hidden icon
(`visibility: hidden`). If `pending` remains true for 1000 ms, a shared lazy polite live region announces
`pending-announcement` (`pendingAnnouncement`, `"Loading"` by default), cancelling the timer if it clears or disconnects
sooner. `href` goes somewhere, in the same tab or the `target` it names. `submit` sends the form it is in, by the
form's `requestSubmit`, so that the form's own check and `submit` run. `state="hover"`, `"focus"` or `"pressed"` draws
that state without being in it, for a gallery: never on a page. `aria-label`, `aria-expanded`, `aria-haspopup`,
`aria-pressed` and `aria-keyshortcuts` on the element reach its control, as a button's do, the first in the place of its
label, and `Aria` says them to `blazer::icon_button`: a ⋯ that opens a menu says `aria-expanded` and `aria-haspopup`,
and its label is enough; a toggle, as Record, says `aria-pressed`, `true` while it is on (crux#188).

## Kinds

`kind` says which, each as a button's. With none, it is the first.

| Kind | Is |
| --- | --- |
| secondary | the plain one, edged: `--blazer-icon-button-ink` on `--blazer-icon-button-fill`, edged in `--blazer-icon-button-line` |
| primary | the one thing to do next, filled in the accent |
| subtle | what stands aside, as a bar's back or menu: no fill and no edge until it is hovered |
| danger | what cannot be undone, filled in `--blazer-color-bad-ink` |

## Compose

Its twin, in the part `blazer-compose`, made to this spec:

    BlazerIconButton("Search", onClick = { ... }) { Icon(Search, null) }
    BlazerIconButton("Send", onClick = { ... }, kind = IconButtonKind.Primary) { Icon(Send, null) }

The label is first, and it is what a screen reader says, so that the icon inside takes no description of its own. `kind` is
`IconButtonKind`, by the same names. Its parameters are `IconButtonParameters`, each named as its variable is,
`primary-fill` being `primaryFill`, given to one icon button as `parameters`, or to all inside by `LocalIconButton`. A
colour left unspecified is the theme's. `disabled`, `pending`, and `state = Shown.Hover`, `Focus` or `Pressed`, say what they do on a page: `pending` draws the
turning ring centred over the hidden icon and ignores clicks and keys while keeping its full fill and opacity. A phone
has no `href`, `target` or form: what goes somewhere or sends something does it in its `onClick`. Material's
`Icon` is 24 unless it is told otherwise and is held to `icon` here: a phone's bar, drawing them at 24, says so with
`IconButtonParameters(size = 40.dp, radius = 20.dp, icon = 24.dp)`.

## Parameters

Each is a CSS variable, set on the icon button or on anything around it, and falls back on a project's value or on this
spec.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-icon-button-radius` | its corners, and its ring's | `--blazer-radius-chip` |
| `--blazer-icon-button-size` | how high and wide it is drawn | 32px |
| `--blazer-icon-button-target` | how far a touch reaches, each way | 48px |
| `--blazer-icon-button-icon` | its icon's size | 16px |
| `--blazer-icon-button-ring` | its focus ring | `--blazer-color-accent` |
| `--blazer-icon-button-ink` | its icon | `--blazer-color-ink` |
| `--blazer-icon-button-fill` | its ground | `--blazer-color-surface` |
| `--blazer-icon-button-line` | its edge | `--blazer-color-line-strong` |
| `--blazer-icon-button-hover-line` | its edge, hovered | `--blazer-color-ink-3` |
| `--blazer-icon-button-primary-ink` | its icon, primary | `--blazer-color-on-accent` |
| `--blazer-icon-button-primary-fill` | its ground and edge, primary | `--blazer-color-accent-fill` |
| `--blazer-icon-button-subtle-ink` | its icon, subtle | `--blazer-color-ink-2` |
| `--blazer-icon-button-subtle-hover-line` | its edge, subtle and hovered | `--blazer-color-line-strong` |
| `--blazer-icon-button-danger-ink` | its icon, danger | `--blazer-color-on-bad` |
| `--blazer-icon-button-danger-fill` | its ground and edge, danger | `--blazer-color-bad-ink` |

## States

| State | How it looks |
| --- | --- |
| rest | its kind's ink on its kind's fill, edged in its kind's line |
| hover | the layer tinted in its ink by `--blazer-state-hover`, and its edge its kind's hovered one, only where there is a pointer that hovers |
| focus | a 2px ring in `--blazer-icon-button-ring`, 2px off it, shown to a keyboard and not to a press |
| pressed | the layer tinted by `--blazer-state-pressed`, the face at `--blazer-motion-press-button`, and a ripple |
| disabled | the face at `--blazer-state-disabled`, taking no press |
| pending | a turning ring in its ink centred over its hidden icon, keeping its size and focus while ignoring presses |

Every kind goes with each of them, and the gallery draws each.

## Motion

Full, Material's, as a button's, by the project's named values:

- **Ripple**, from where it was pressed, or its nearest edge for a press in its margin, or its middle for a key: it grows
  to `--blazer-motion-ripple-scale` from `--blazer-motion-ripple-opacity` to none, over `--blazer-motion-duration-ripple`, on
  `--blazer-motion-easing-ripple`.
- **Spring**: the face goes to `--blazer-motion-press-button` and comes back as it is let go, over
  `--blazer-motion-duration-press`, on `--blazer-motion-easing-spring`.
- **Colours** change over `--blazer-motion-duration-state`.

Under `prefers-reduced-motion`, on Android its animator duration scale at nothing, none of it moves, and hover and pressed
still show by their tints.

## When to use it

Use it where everyone knows the icon and there is no room for a word: a bar's back, search and menu, a field's send. An
icon that needs a word to be understood is a button with both. In a bar it is subtle; a send beside a field is primary, as
big as the field beside it, with `--blazer-icon-button-size` and a radius of half that, so that it stays round. Several in a
row keep 16 between them, so that no one's touch reaches over another's.

It is not for what stays on or off: that is a switch.

## Rules of use

- An icon button has a chip's corners, by the same value, so that it is round at its own size and one set with the rest.
  "Buttons and switch outlines have a different border radius than chips, looks ugly." (Dimitri, dglazkov/crux#153, on the
  page crux/146-144-blazer-gallery)
