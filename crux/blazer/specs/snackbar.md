# Snackbar

The result of what the person just did, in one line of words on the inverse surface, with at most one action and a close
button. A done one goes by itself after 6 seconds; a failed one has a red mark before its words and stays until it is
closed. It floats where the page puts it, and moves nothing of the page.

Files: ../dev.ts, ../taken.ts, ../float.css, ../time.ts, ../layers.ts, ../presence.ts, ../snackbar.css, ../snackbar.ts, ../src/lib.rs, ../blazer.js
Twin: Snackbar.kt, Theme.kt

## Anatomy

    <blazer-snackbar></blazer-snackbar>

    snackbar.show("Done with #876.", { action: "Open #876" });
    snackbar.show("Couldn't mark #876 done: nerd's store didn't answer.", { kind: "failed", action: "Try again" });

Or written open, as a page rendered on the server has it after what was done:

    <blazer-snackbar open>Created task #988.<blazer-button slot="action" kind="subtle" href="#988">Open #988</blazer-button></blazer-snackbar>

- **Snackbar**: its fill, its corners and its shadow, as wide as what it says up to its most. Its shadow is the set's one for
  what floats, `--blazer-shadow-float`, as the floating action's is. Its shadow part is `snackbar`.
- **Mark**: a failed one's red mark, before its words. None on a done one.
- **Words**, the default slot: what came of what the person did. They wrap where the snackbar is at its most, and are never
  cut short. They are a live region: of role `status` on a done one, which a reader says when it has a moment, and of role
  `alert` on a failed one, which a reader says at once.
- **Action**, the slot `action`: at most one `blazer-button` of kind `subtle`, in a lighter ink of the accent.
- **Close**: a subtle icon button labelled **Close**, in the snackbar's ink. Its shadow part is `close`.

`show(words, {kind, action})` puts a message in it and shows it: its words, its kind, `done` where it says none, and an
action's word, where it has one, as a subtle button with `slot="action"`. One element shows one message at a time: a
`show` while one is showing replaces it, and its time starts again. `close()` takes it away. `open` is an attribute and a
property, reflected, and `kind` is too: a page may write it open in its HTML, with its words and its action as children.

A done one goes once its time has passed since it was shown, by the page's own clock, `setTimeout`, so that a test that
gives the page a clock gives it one. A failed one has no time: it stays until **Close**, its action, or `close()`.

It says `close` as it goes, its detail's `why` saying why: `time`, `close` for **Close**, `action`, or `page` for `close()`.
It says `action` as its action is pressed, after it has gone, so that the page's answer, as Try again, may show another.
A `show` that replaces one says nothing. Both events bubble, and leave the shadow root.

Where it sits is the page's: it has no position of its own. The board floats it just above the bar at its foot, and at the
bottom left where a screen has none.

A page has one `<blazer-snackbar>`, as it has one message showing at most. Each of its screens only places it, by a rule of
its own, and none writes another. As the page changes screen, it closes what the snackbar shows, by `close()`: a failed one
would otherwise stay, and come back as a state of the screen when the person returns to it. `blazer mock` writes the one, after
its screens, and closes it as the walk moves, and refuses a screen that writes its own.

    <style>blazer-snackbar { position: fixed; inset-inline-start: var(--blazer-space-4); inset-block-end: var(--blazer-space-4); }</style>

## Kinds

`kind` says which. With none, it is the first.

| Kind | Is |
| --- | --- |
| done | what went as the person asked: it goes by itself after `--blazer-snackbar-time` |
| failed | what did not: its mark before its words, in `--blazer-snackbar-bad`, and it stays until it is closed |

## Compose

Its twin, in the part `blazer-compose`, made to this spec:

    var said by remember { mutableStateOf<String?>(null) }
    said?.let { BlazerSnackbar(it, onClose = { said = null }, action = "Open #876", onAction = { open(876) }) }

As every view of Compose's, it does not show or hide itself: the screen draws it while it has something to say, and it
says `onClose` with why it would go, `SnackbarGone.Time`, `Close` or `Action`, as the screen takes it away. A done one's
time starts as it is first drawn, and again where its words, kind or action change; a screen that says the same words again
draws it in a `key` of its own. `onAction` is said as its action is pressed, after `onClose`. Its parameters are
`SnackbarParameters`, each named as its variable is, `action-ink` being `actionInk`, given to one as `parameters`, or to all
inside by `LocalSnackbar`. A colour left unspecified is the theme's. Where it sits is the screen's, as a `Scaffold`'s
`snackbarHost` places it.

## Parameters

Each is a CSS variable, set on the element or on anything around it, and falls back on a project's value or on this spec.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-snackbar-time` | how long a done one shows | 6s |
| `--blazer-snackbar-radius` | its corners | `--blazer-radius-float` |
| `--blazer-snackbar-fill` | its fill, the inverse surface | `--blazer-color-ink` |
| `--blazer-snackbar-ink` | its words and its close button | `--blazer-color-ground` |
| `--blazer-snackbar-action-ink` | its action's word | the ground's ink with 35% of the accent |
| `--blazer-snackbar-bad` | a failed one's mark | `--blazer-color-bad` |
| `--blazer-snackbar-shadow` | its shadow, what floats over the page | `--blazer-shadow-float` |
| `--blazer-snackbar-padding` | before its words | `--blazer-space-4` |
| `--blazer-snackbar-inset` | after its close button, above and below | `--blazer-space-1` |
| `--blazer-snackbar-gap` | between its mark, words, action and close button | `--blazer-space-2` |
| `--blazer-snackbar-max-width` | its most | 560px |
| `--blazer-snackbar-font-size` | its words' size | `--blazer-type-size-label` |
| `--blazer-snackbar-line-height` | its words' line | `--blazer-type-line-label` |
| `--blazer-snackbar-icon` | its mark's size | 16px |

## States

| State | How it looks |
| --- | --- |
| rest | its words in `--blazer-snackbar-ink` on `--blazer-snackbar-fill`, its corners and its shadow, a failed one's mark before them |

It takes no press of its own: its action and **Close** are a button and an icon button, with their own states. Closed, it
draws nothing. The gallery draws each kind, with an action and without.

## Motion

- **Arrive**: as it opens, it fades in and rises 8px to its place, over `--blazer-motion-duration-state`, on
  `--blazer-motion-easing-quick`. A `show` that replaces one moves nothing: the new words are there at once.
- **Go**: on the web, as it closes, it fades out and drops 8px over `--blazer-motion-duration-state`, on
  `--blazer-motion-easing-quick`, while `show` replacing a visible message updates at once; on Android, the screen takes
  it away at once.

Under `prefers-reduced-motion`, on Android its animator duration scale at nothing, it appears and goes at once.

## When to use it

Use it to say what came of what the person just did: a task created, an issue marked done, a switch that could not be
turned on. A failure says why, and offers Try again where trying again could help.

It is not for a state of the page that needs the person, as the machine being away: that is a banner, which stays in the
page. Nor for what is wrong with what was written in a field: that is the field's message, under it. Nor for what is
always so: that is helper text.

## Rules of use

- Each kind of message has one place and one look, and nothing moves the page: the snackbar floats over it, and never
  pushes what is under it. "One place and one look for each kind of message, and nothing that moves the page." (Dimitri chose it, dglazkov/nerd#987, round 1)
- The result of what the person just did is a snackbar, never a line inside the page, and never a state of the page,
  which is a banner. "The result of what you just did appears in a snackbar, not in a line inside the page." (Dimitri, dglazkov/nerd#987, round 1)
- One at a time: a new message replaces the one showing, and two never stand at once, as a page has one snackbar. "One
  message for one event. Sending a round, or creating an issue, shows one message, not a banner and a toast." (s-one, as the
  plan dglazkov/nerd#999 keeps it, from nerd's `round.js` and `issues.js`)
- It floats just above the bar at the foot of the screen, or at the bottom left where a screen has none: the page places
  it, and it has no place of its own. "The snackbar floats just above the bar at the bottom of the screen: the New issue box in a room, or the foot of an issue. On a screen with no bottom bar, it sits at the bottom left." (Dimitri chose it, dglazkov/nerd#987, round 2)
