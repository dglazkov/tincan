# Badge

A word or two that say what something is, with nothing to press. It is 16 high, with the small corners of a label, and
sits beside what it names.

Files: ../dev.ts, ../taken.ts, ../badge.css, ../badge.ts, ../src/lib.rs, ../blazer.js
Twin: Badge.kt, Theme.kt

## Anatomy

    <blazer-badge>Draft</blazer-badge>
    <blazer-badge kind="warn">Needs your input</blazer-badge>

- **Badge**: its fill, its corners and what it says. Its shadow part is `badge`.
- **Label**, the default slot: one line, ending in an ellipsis inside what holds it.

It has no target, no focus and no event. It takes no press, so nothing is hidden behind one: what it says is all it says.

## Kinds

`kind` says which. With none, it is the first.

| Kind | Is |
| --- | --- |
| neutral | what is only so: `--blazer-badge-ink` on `--blazer-badge-fill` |
| accent | what is going on now, in the accent's ink on its wash |
| good | what went well, in the good ink on its wash |
| warn | what waits on someone, in the warn ink on its wash |
| bad | what failed, in the bad ink on its wash |
| robot | what is the robot's, in its purple on its wash |
| brief | what came of the morning brief, filled in its magenta |

## Compose

Its twin, in the part `blazer-compose`, made to this spec:

    BlazerBadge("Draft")
    BlazerBadge("Needs your input", kind = BadgeKind.Warn)

Its parameters are `BadgeParameters`, each named as its variable is, `accent-ink` being `accentInk`, given to one badge as
`parameters`, or to all inside by `LocalBadge`.

## Parameters

Each is a CSS variable, set on the badge or on anything around it, and falls back on a project's value or on this spec.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-badge-radius` | its corners | `--blazer-radius-badge` |
| `--blazer-badge-padding` | either side of what it says | 6px |
| `--blazer-badge-font-size` | its word's size | `--blazer-type-size-badge` |
| `--blazer-badge-line-height` | its word's line, which is how high it is | `--blazer-type-line-badge` |
| `--blazer-badge-weight` | its word's weight | `--blazer-type-weight-strong` |
| `--blazer-badge-ink` | its word, neutral | `--blazer-color-ink-3` |
| `--blazer-badge-fill` | its ground, neutral | `--blazer-color-sunk` |
| `--blazer-badge-accent-ink` | its word, accent | `--blazer-color-accent-ink` |
| `--blazer-badge-accent-fill` | its ground, accent | `--blazer-color-accent-wash` |
| `--blazer-badge-good-ink` | its word, good | `--blazer-color-good-ink` |
| `--blazer-badge-good-fill` | its ground, good | `--blazer-color-good-wash` |
| `--blazer-badge-warn-ink` | its word, warn | `--blazer-color-warn-ink` |
| `--blazer-badge-warn-fill` | its ground, warn | `--blazer-color-warn-wash` |
| `--blazer-badge-bad-ink` | its word, bad | `--blazer-color-bad-ink` |
| `--blazer-badge-bad-fill` | its ground, bad | `--blazer-color-bad-wash` |
| `--blazer-badge-robot-ink` | its word, robot | `--blazer-color-robot-ink` |
| `--blazer-badge-robot-fill` | its ground, robot | `--blazer-color-robot-wash` |
| `--blazer-badge-brief-ink` | its word, brief | `--blazer-color-on-brief` |
| `--blazer-badge-brief-fill` | its ground, brief | `--blazer-color-brief-fill` |

## States

| State | How it looks |
| --- | --- |
| rest | its kind's ink on its kind's fill |

It is pressed by no one and takes no focus, so it has no other. The gallery draws each kind.

## Motion

Its colours change over `--blazer-motion-duration-state` where a page changes its kind. It has no ripple and no spring, as
nothing presses it. Under `prefers-reduced-motion` the change is at once.

## When to use it

Use it to say how something stands, or what it is, beside its name: a row's state, a run's end. One or two at most on
anything, each of a word or two.

It is not for choosing or filtering: that is a chip. Nor for an action: that is a button.

## Rules of use

- A label beside a thing is this badge, 16 high with corners of 4, never a pill and never as high as a control. "the
  round radius of the labels ... is wrong and they are too big" (Dimitri, dglazkov/nerd#708, on the page nerd/708-mock)
