# Message

One thing said in a thread: who said it and when, its words, and, where it has them, a caption for what goes with them and an
action. The person's own stands at the end and another's at the start, so that who says what is seen without reading a name.

Files: ../dev.ts, ../taken.ts, ../message.css, ../message.ts, ../src/lib.rs, ../blazer.js
Twin: Message.kt, Progress.kt, Theme.kt

## Anatomy

    <blazer-message who="You" when="10:36 AM" own>
      Can you lift the hood a little?
      <span slot="caption">Handoff: 2 knob tweaks on take a41f</span>
    </blazer-message>
    <blazer-message who="Collaborator" when="10:38 AM">
      <p>I raised the hood 4 cm.</p>
      <blazer-button slot="action" kind="secondary">View take b07c</blazer-button>
    </blazer-message>
    <blazer-message who="Collaborator" when="10:41 AM" working>Lightening the cloak</blazer-message>

- **Message**: all of it, as wide as what holds it, at its start, or at its end where it is `own`. To a reader it is an
  article named by its head, and busy while it is working. Its shadow part is `message`.
- **Head**: who said it, strong, and when, one line above its words. With neither, as in the second of two messages in a row
  by one person, it has none. Its shadow part is `head`.
- **Bubble**: its fill and its corners, as wide as its words, and at most `--blazer-message-width`. The corner toward whoever
  said it, at its top, is the small one. Its shadow part is `bubble`.
- **Ring**: before its words while it is working, a progress indicator's turning ring, which a reader hears as Working.
- **Words**, the default slot: text, or HTML the page made, its paragraphs `--blazer-message-gap` apart. The page keeps line
  breaks, where they are the person's, by its own `white-space` on an element around them.
- **Caption**, the slot `caption`: what goes with the words, under them, smaller and quieter. It may be left out.
- **Action**, the slot `action`: one `blazer-button`, secondary or subtle, under what is said. It may be left out.

`who` and `when` are the page's words, "You" and "10:38 AM". `own` says the person reading said it, and `working` that
another is still writing it: its words are what it is doing, or what it has written so far. One that is `own` is never
working. A page takes `working` away when the words are whole.

A message says nothing to a reader as it comes in: the thread around it is the live log that does.

## Compose

Its twin, in the part `blazer-compose`, made to this spec:

    BlazerMessage("Can you lift the hood a little?", who = "You", at = "10:36 AM", own = true,
        caption = { Text("Handoff: 2 knob tweaks on take a41f") })
    BlazerMessage("I raised the hood 4 cm.", who = "Collaborator", at = "10:38 AM",
        action = { BlazerButton("View take b07c", onClick = { open() }, kind = ButtonKind.Secondary) })

Words that are more than text, as Markdown, are a last argument that draws them, in the bubble's ink and type. Its parameters
are `MessageParameters`, each named as its variable is, `own-fill` being `ownFill`, given to one message as `parameters`, or
to all inside by `LocalMessage`; `width` is a fraction of what holds it. A colour left unspecified is the theme's.

## Parameters

Each is a CSS variable, set on the message or on anything around it, and falls back on a project's value or on this spec.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-message-radius` | its corners | `--blazer-radius-card` |
| `--blazer-message-corner` | the corner toward whoever said it | `--blazer-radius-badge` |
| `--blazer-message-padding-block` | above and below what its bubble holds | `--blazer-space-2` |
| `--blazer-message-padding-inline` | either side of what its bubble holds | `--blazer-space-3` |
| `--blazer-message-air` | between its head and its bubble, and its words and its caption | `--blazer-space-1` |
| `--blazer-message-gap` | between who and when, the ring and the words, paragraphs, and what is said and its action | `--blazer-space-2` |
| `--blazer-message-width` | how wide its bubble is at most | 82%, or 92% in less than 480 |
| `--blazer-message-font-size` | its words' size | `--blazer-type-size-body` |
| `--blazer-message-line-height` | its words' line | `--blazer-type-line-body` |
| `--blazer-message-caption-size` | its head's and its caption's size | `--blazer-type-size-caption` |
| `--blazer-message-caption-line` | its head's and its caption's line | `--blazer-type-line-caption` |
| `--blazer-message-caption-ink` | its caption | `--blazer-color-ink-2` |
| `--blazer-message-who-ink` | who said it | `--blazer-color-ink-2` |
| `--blazer-message-when-ink` | when | `--blazer-color-ink-3` |
| `--blazer-message-ink` | another's words | `--blazer-color-ink` |
| `--blazer-message-fill` | another's ground | `--blazer-color-sunk` |
| `--blazer-message-own-ink` | the person's own words | `--blazer-color-ink` |
| `--blazer-message-own-fill` | the person's own ground | `--blazer-color-accent-wash` |
| `--blazer-message-working-fill` | its ground, working | `--blazer-color-robot-wash` |
| `--blazer-message-ring` | the ring's turning quarter, and all of it, still | `--blazer-color-robot` |
| `--blazer-message-ring-track` | the rest of the ring | `--blazer-color-line-strong` |

The ring's size, its line and its turn are the progress indicator's parameters.

## States

| State | How it looks |
| --- | --- |
| rest | another's: at the start, its words on the sunk fill |
| own | the person's: at the end, its words on the accent's wash |
| working | another's still being written: at the start, the ring before its words, on the robot's wash |

It takes no press of its own, nor focus: what is pressed is its action and the links in its words, each in its own states.
The gallery draws each state alone, with a caption and with an action.

## Motion

It does not come or go by any motion of its own. Its colours change over `--blazer-motion-duration-state` as it is done
working. The ring turns once in the progress indicator's turn, at an even speed. Under `prefers-reduced-motion` the colours
change at once, and the ring stands still, all in `--blazer-message-ring`.

## When to use it

Use it for what is said in a conversation, by the person or to them, one after another in the order said: a thread with a
robot, a character's room, a reply on an issue.

It is not for a thing in a list that is opened or chosen, as a note or an issue, which is a list row. Nor for a page's state
that needs the person, which is a banner, nor for the result of what they just did, which is a snackbar. A card of a page's
own content is a surface.

## Rules of use

- A screen draws no bubble of its own for what is said: it is this one, whatever is in it. "I don't want to give the robots any ideas that they can just be free with creating their own UI. They need to all be using Blazer" (Dimitri, dglazkov/reverie#150, Nov 30, 2026)
- The person's own stands at the end on a quiet wash, another's at the start, and neither is a solid fill: links, code and buttons read on it with no colour of their own. Left standing: "Yours stand on the right in pale blue, as on nerd's board. Links, code, quotes, and buttons read on it with no color of their own." (Dimitri, crux#385, ask 1, Nov 30, 2026)
