# Floating action

A screen's one main action, a word or two with an icon before them, held over what scrolls. It is 56 high, and as round as a chip: its corners are
a chip's to its height, 28 to a chip's 16, so that a project's chips and this one change together.

Files: ../dev.ts, ../taken.ts, ../press.css, ../press.ts, ../announce.ts, ../action.css, ../action.ts, ../float.css, ../floating-action.css, ../floating-action.ts, ../src/lib.rs, ../blazer.js
Twin: FloatingAction.kt, Press.kt, Theme.kt

## Anatomy

    <blazer-floating-action href="/new"><svg slot="icon" ...></svg>New issue</blazer-floating-action>

- **Control**: a real button, or a real link with `href`; it holds still, so that a press leaves the reach of the next
  touch as it was. Its shadow part is `button`.
- **Target**: the control's reach, as wide and high as it is, or 48 each way where it has been made smaller.
- **Face**: what is seen, and what moves: its fill, its shadow, what it says. Its shadow is the set's one for what floats,
  `--blazer-shadow-float`, as the snackbar's is. Its fill hides what passes under it, so a
  value given it is opaque in both themes, as a wash is not.
- **Layer**: over the face, clipped to its corners: the hover and pressed tints and the ripple.
- **Icon**, the slot `icon`: a product's own, in its ink.
- **Label**, the default slot: one line, ending in an ellipsis as it nears the window's width, wherever it stands.

It floats by itself: `position: fixed`, `--blazer-space-4` from the window's foot and end, and further where a phone's safe
area asks. A page gives what scrolls under it room at its foot, so that the last of it can be read. A page that wants it
elsewhere says `position`, `inset-block-end` and `inset-inline-end` on the element, which a host's own rules give way to,
as the gallery's `position: static` does.

It says `click`, and the page does what it stands for. `disabled` takes no press, and one with an `href` goes nowhere
while it lasts. `pending` shows an in-flight async action: `run(task)` sets `pending` while a returned Promise is in flight
and clears it on settle (ignoring concurrent calls while pending). While `pending` is true, the control renders
`aria-busy="true"` and `aria-disabled="true"` without setting native `disabled` so keyboard focus stays put, ignores
repeat pointer or keyboard activations and blocks `href` navigation or `submit`, and centres a turning ring (using
`progress.css` geometry, standing still in `currentColor` under `prefers-reduced-motion`) over the hidden label and
icon (`visibility: hidden`) so the control keeps its width. If `pending` remains true for 1000 ms, a shared lazy polite
live region announces `pending-announcement` (`pendingAnnouncement`, `"Loading"` by default), cancelling the timer if it
clears or disconnects sooner. `href` goes somewhere, in the same tab or the `target` it names. `submit` sends the form it is in, by the
form's `requestSubmit`, so that the form's own check and `submit` run. `state="hover"`, `"focus"` or `"pressed"` draws
that state without being in it, for a gallery: never on a page. `aria-label`, `aria-expanded`, `aria-haspopup`,
`aria-pressed` and `aria-keyshortcuts` on the element reach its control, as a button's do, and `Aria` says them to
`blazer::floating_action`.

## Compose

Its twin, in the part `blazer-compose`, made to this spec:

    Scaffold(floatingActionButton = { BlazerFloatingAction("New issue", onClick = { ... }, icon = { Icon(Add, null) }) }) { ... }

A `Scaffold` places it, as a screen's slot does on a phone, so it is drawn where it is put, and floats only there. Its
parameters are `FloatingActionParameters`, each named as its variable is, `font-size` being `fontSize`, given to one as
`parameters`, or to all inside by `LocalFloatingAction`. A colour left unspecified is the theme's. `disabled`, `pending`, and `state = Shown.Hover`, `Focus` or `Pressed`, say what they do on a page: `pending` draws the
turning ring centred over the hidden label and icon without changing width and ignores clicks and keys while keeping
its full fill, opacity, and shadow. A phone has no `href`, `target` or form: what goes somewhere or sends something does it in its `onClick`.

## Parameters

Each is a CSS variable, set on it or on anything around it, and falls back on a project's value or on this spec.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-floating-action-radius` | its corners, and its ring's | 1.75 × `--blazer-radius-chip`, 56 to a chip's 32 |
| `--blazer-floating-action-height` | how high it is drawn | 56px |
| `--blazer-floating-action-target` | how far a touch reaches, each way | 48px |
| `--blazer-floating-action-padding` | either side of what it says | 20px |
| `--blazer-floating-action-gap` | between icon and word | 10px |
| `--blazer-floating-action-icon` | its icon's size | 20px |
| `--blazer-floating-action-shadow` | its shadow, what floats over the page | `--blazer-shadow-float` |
| `--blazer-floating-action-font-size` | its word's size | `--blazer-type-size-body` |
| `--blazer-floating-action-line-height` | its word's line | `--blazer-type-line-body` |
| `--blazer-floating-action-weight` | its word's weight | `--blazer-type-weight-strong` |
| `--blazer-floating-action-ring` | its focus ring | `--blazer-color-accent` |
| `--blazer-floating-action-ink` | its word and icon | `--blazer-color-on-accent` |
| `--blazer-floating-action-fill` | its ground | `--blazer-color-accent-fill` |

## States

| State | How it looks |
| --- | --- |
| rest | its ink on its fill, with its shadow |
| hover | the layer tinted in its ink by `--blazer-state-hover`, only where there is a pointer that hovers |
| focus | a 2px ring in `--blazer-floating-action-ring`, 2px off it, shown to a keyboard and not to a press |
| pressed | the layer tinted by `--blazer-state-pressed`, the face at `--blazer-motion-press-button`, and a ripple |
| disabled | the face at `--blazer-state-disabled`, flat, with no shadow, taking no press |
| pending | a turning ring in its ink centred over its hidden label and icon, keeping its width, shadow, and focus while ignoring presses |

## Motion

Full, Material's, as a button's, by the project's named values:

- **Ripple**, from where it was pressed, or its middle for a key: it grows to `--blazer-motion-ripple-scale` from
  `--blazer-motion-ripple-opacity` to none, over `--blazer-motion-duration-ripple`, on `--blazer-motion-easing-ripple`.
- **Spring**: the face goes to `--blazer-motion-press-button` and comes back as it is let go, over
  `--blazer-motion-duration-press`, on `--blazer-motion-easing-spring`.
- **Colours** change over `--blazer-motion-duration-state`.

Under `prefers-reduced-motion`, on Android its animator duration scale at nothing, none of it moves, and hover and pressed
still show by their tints.

## When to use it

Use it for the one thing a screen of a long list is for, as a new issue, on a phone above all, where a thumb is at the
foot of the screen and a bar's action is far. One to a screen at most, and it stays as the list scrolls.

It is not for what a form's end says, Send or Save: that is a primary button, in its place. Nor for what stands beside
others of its worth: those are buttons in a row.

## Rules of use

- A screen's one main action floats, and does not go in its bar as a primary button: it stays under the thumb as a long list
  scrolls. "It floats over the list" (Dimitri, dglazkov/crux#160, of the page crux/160-gallery)
- It has the shape of the set's other pressed things, not only their number: the same 16 on 56 is a box where on 32 it is a
  pill. "The floating button radius should match the radius of rest of the elements" (Dimitri, dglazkov/crux#170)
