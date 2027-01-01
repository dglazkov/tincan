# Progress

An action under way, in the place of what started it, until it ends. It is a ring 16 across that turns, a quarter of it
in the accent on the rest in the accent's ring, and says nothing of how far the action has come.

Files: ../dev.ts, ../taken.ts, ../progress.css, ../progress.ts, ../src/lib.rs, ../blazer.js
Twin: Progress.kt, Theme.kt

## Anatomy

    <blazer-progress label="Rebooting giffin-srv"></blazer-progress>

- **Progress**: its box, a progress bar to a reader, named by `label`, with no value, as how far the action has come is
  not known. Its shadow part is `progress`.
- **Ring**: its track all round, in `--blazer-progress-track`, and its arc, the top quarter, in `--blazer-progress-arc`.
  The ring is what turns.

It has no target, no focus and no event: nothing presses it. Its `label` is what is under way, as "Rebooting giffin-srv",
and a page gives it one always, as a reader is told nothing else of it.

## Compose

Its twin, in the part `blazer-compose`, made to this spec:

    BlazerProgress("Rebooting giffin-srv")

It is a progress bar to TalkBack, indeterminate, named by its label. Its parameters are `ProgressParameters`, each named
as its variable is, given to one indicator as `parameters`, or to all inside by `LocalProgress`; `turn` is in
milliseconds.

## Parameters

Each is a CSS variable, set on the indicator or on anything around it, and falls back on a project's value or on this
spec.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-progress-size` | how wide and high it is | 16px |
| `--blazer-progress-stroke` | how thick its ring is | 2px |
| `--blazer-progress-track` | its ring, all round | `--blazer-color-accent-ring` |
| `--blazer-progress-arc` | the quarter of its ring that leads | `--blazer-color-accent` |
| `--blazer-progress-turn` | how long one turn takes | 900ms |

## States

| State | How it looks |
| --- | --- |
| rest | its arc in the accent on its track, turning |

It is pressed by no one and takes no focus, so it has no other. Where the action ends, the page takes it away and puts back
what it stood for, or what came of it.

## Motion

It turns once every `--blazer-progress-turn`, at an even speed, for as long as it is shown. It has no ripple and no spring.
Under `prefers-reduced-motion` it stands still, and its whole ring is in the arc's colour, so that a still quarter is not
read as a stuck one.

## When to use it

Use it where an action the person started is under way and its end will come by itself: a box rebooting, a deploy, a
save. Put it where the control that started it was, at that control's size or beside its word, so that nothing can be
pressed again until the action ends.

It is not for a page or a list loading: draw what is there, and what is not yet there as nothing. Nor for an action that
needs the person: that is a banner. Nor for how an action ended: that is a snackbar.

## Rules of use

- An action that is under way takes away the control that started it, and this indicator stands in its place until it
  ends, so that nothing asks to be pressed again and something says it is going on. "I have no clue what's happening while
  the server is being rebooted, and the notice is stuck with the Reboot button, beckoning me to click it again." (Dimitri,
  dglazkov/nerd#1393)
