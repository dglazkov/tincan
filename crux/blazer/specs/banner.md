# Banner

A state of the page that needs the person, or that blocks what they do there: an icon, a line or two of words, and at most
two actions, on a tinted fill. It sits in the page's flow at the top of what it is about, and stays until the page's state
changes.

Files: ../dev.ts, ../taken.ts, ../banner.css, ../banner.ts, ../src/lib.rs, ../blazer.js
Twin: Banner.kt, Theme.kt

## Anatomy

    <blazer-banner>The old service is still in the lab project, at its old address.</blazer-banner>
    <blazer-banner kind="bad">
      The last deploy failed: Cloud Run refused the new revision.
      <blazer-button slot="action" kind="subtle" href="#deploy">See why</blazer-button>
      <blazer-button slot="action" kind="subtle">Deploy again</blazer-button>
    </blazer-banner>

- **Banner**: its fill and its corners, of role `status`, so that a reader is told what it says. Its shadow part is `banner`.
- **Icon**: its kind's, before its words, in its words' ink: a warning's triangle, a failure's circle with a mark, or a
  note's circle with an i. It is the set's own, and says nothing to a reader, as the words say it all.
- **Words**, the default slot: a line or two, wrapping inside it.
- **Actions**, the slot `action`: at most two, each a `blazer-button`, subtle by the look of the mock, after its words. Where
  it is narrower than 480, they go under its words, at its end, as a phone's do.

It has no close of its own: it goes when the page's state changes. Where the person may put it away, the page gives that as
an action.

A press of an action is the button's own, its `href` or its page's listener, and the banner says `action` too, a
`CustomEvent` whose `detail` is `{ index, action }`: the place among its actions of the one pressed, 0 or 1, and the element.
A disabled action says nothing.

## Kinds

`kind` says which. With none, it is the first.

| Kind | Is |
| --- | --- |
| warn | a state that needs the person, in the warn's deep ink on its wash, with the warning's triangle |
| bad | something that failed and stays failed, in the bad ink on its wash, with the failure's circle |
| info | a state that says what is so, in the accent's ink on its wash, with the note's circle |

## Compose

Its twin, in the part `blazer-compose`, made to this spec:

    BlazerBanner("The old service is still in the lab project, at its old address.")
    BlazerBanner("The last deploy failed.", kind = BannerKind.Bad) {
        BlazerButton("See why", onClick = { see() }, kind = ButtonKind.Subtle)
    }

Its actions are what its last argument draws, a row of buttons, each with its own `onClick`, which is how a screen hears
which was pressed. Its parameters are `BannerParameters`, each named as its variable is, `warn-ink` being `warnInk`, given to
one banner as `parameters`, or to all inside by `LocalBanner`. A colour left unspecified is the theme's. It is drawn where it
is put, as wide as what holds it, and its actions go under its words where it is narrower than 480.

## Parameters

Each is a CSS variable, set on the banner or on anything around it, and falls back on a project's value or on this spec.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-banner-radius` | its corners | `--blazer-radius-well` |
| `--blazer-banner-padding-block` | above and below what it holds | `--blazer-space-3` |
| `--blazer-banner-padding-inline` | either side of what it holds | `--blazer-space-4` |
| `--blazer-banner-gap` | between its icon and its words, and its words and its actions | `--blazer-space-3` |
| `--blazer-banner-font-size` | its words' size | `--blazer-type-size-label` |
| `--blazer-banner-line-height` | its words' line | `--blazer-type-line-label` |
| `--blazer-banner-icon-size` | its icon, across and high | 18px |
| `--blazer-banner-warn-ink` | its words and icon, warn | `--blazer-color-warn-deep` |
| `--blazer-banner-warn-fill` | its ground, warn | `--blazer-color-warn-wash` |
| `--blazer-banner-bad-ink` | its words and icon, bad | `--blazer-color-bad-ink` |
| `--blazer-banner-bad-fill` | its ground, bad | `--blazer-color-bad-wash` |
| `--blazer-banner-info-ink` | its words and icon, info | `--blazer-color-accent-ink` |
| `--blazer-banner-info-fill` | its ground, info | `--blazer-color-accent-wash` |

## States

| State | How it looks |
| --- | --- |
| rest | its kind's icon and words on its kind's fill |

It takes no press of its own, nor focus: what is pressed is its actions, each in its own states. The gallery draws each
kind, with no action, with one and with two, and at a phone's width.

## Motion

It does not come or go by any motion of its own: it is there with the page's state, and gone with it. Its colours change
over `--blazer-motion-duration-state` where a page changes its kind. Under `prefers-reduced-motion` the change is at once.

## When to use it

Use it for a state of the page that needs the person, or blocks what they do there, as a service left behind at an old
address, a sign-in that has run out, or a deploy that failed and stays failed. At most one to a page, at the top of what it
is about.

It is not for the result of something the person just did, which is a snackbar, however it went. Nor for a thing's own state
on a tile, a row or a badge, which stays where that thing is. Nor for what is wrong with what was typed, which is the field's
error under it, nor for help that is always there, which is helper text.

## Rules of use

- A banner says a state of the page that needs the person; the result of what they just did is a snackbar, never a banner. Left standing: "Four kinds of message: a snackbar for the result of what you did, a banner for a page's state that needs you, a field message under a field, and helper text that's always there." (Dimitri, dglazkov/nerd#987, round 1)
- At most one banner to a page, at the top of what it is about, in one look: a kind's fill, its icon, its words. "One place and one look for each kind of message, and nothing that moves the page." (Dimitri, dglazkov/nerd#987, round 1)
- A banner is in its place when the page is drawn with its state, and goes when the state does: never a line slipped into what the person is reading. "I see several different shapes, from a snackbar at top to a floating bar at the bottom to various hints that get inserted right into the page (and shift the layout)." (Dimitri, dglazkov/nerd#986)
