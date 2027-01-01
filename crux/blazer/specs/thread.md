# Thread

What is said in a conversation, one message after another: who is there and whether they are working, a feed of messages
that keeps the person's place, and a composer. It draws no box: it stands in a page, or alone on a surface, which it fills.

Files: ../dev.ts, ../taken.ts, ../announce.ts, ../thread.css, ../thread.ts, ../src/lib.rs, ../blazer.js
Twin: Thread.kt, Message.kt, Badge.kt, Button.kt, Field.kt, Theme.kt

## Anatomy

    <blazer-thread label="Pip's thread" who="Collaborator" working="Collaborator is lifting the hood"
        empty="No messages yet" placeholder="Message Pip's thread">
      <blazer-button slot="action" kind="subtle">Collapse</blazer-button>
      <blazer-message who="You" when="10:36 AM" own>Can you lift the hood a little?</blazer-message>
      <span slot="with">Includes 2 knob tweaks</span>
      <blazer-button slot="with" kind="subtle">Clear</blazer-button>
    </blazer-thread>

- **Thread**: all of it, as wide as what holds it. Its shadow part is `thread`.
- **Head**: `label`, what the thread is, strong; `who`, who else is there; a badge that says `status`, of the badge's kind
  `status-kind`; and, at its end, the slot `action`, one or two buttons. With no `status` and something `working`, the badge
  says Working, in the robot's kind. With nothing to say, there is no head. Its shadow part is `head`.
- **Feed**, the default slot: `blazer-message`s, in the order they were said. Its shadow part is `feed`.
- **Empty**: the words of `empty`, where the feed holds no message and nothing is working.
- **Working line**: the words of `working`, in a working message at the feed's end. The page takes it away as the answer
  comes in. A page that has part of the answer draws it as a `blazer-message working` of its own, and leaves this out.
- **New messages**: a button over the feed's end while a message waits under what is in view. Its shadow part is `fresh`.
- **Composer**: the slot `with`, what goes with the words and what takes it away; a text field whose box grows with what is
  written; and **Send**. Its shadow part is `composer`.

**Its place.** Where the page gives it a `height` or a `max-height`, its feed scrolls, and its head and its composer stay. It
opens at the newest message. While the person is at the feed's end, within 24px of it, the feed stays at its end as a message
comes in, as one grows, and as the composer or the window takes room from it. Once they scroll up it stays where they are, and
a message that comes in shows **New messages**, which goes to the end; scrolling to the end takes it away. A message of their
own, `own`, takes them to the end wherever they are. With no height, all of it is laid out in the page, and it never scrolls
the page.

**What a reader is told.** It is a region named by its `label`, or Messages. Its messages are a live log, so each that comes
in is read out as it comes, politely, and nothing is read as it opens. A message that is `working` is busy, so it is read once
it is whole. The working line is said once as it begins and as its words change. The status is not read out by itself, as the
working line says it. A feed that scrolls takes the focus, so that the keys scroll it.

**Writing.** `value` holds the words, and `input` says each change. Enter and **Send** say `send`, with
`detail.words`, the words with no space around them, and only where there are any. Shift+Enter ends a line, as Enter does on
a touch keyboard, and while an input method is composing Enter is its own. The words stay until the page takes them away, by
`value = ""`, once they are kept, so that nothing written is lost. The focus stays in the field. The composer is the same
while another is working. `toEnd()` goes to the newest message.

**Where it can't be written in.** While `sending`, the words stay and can be read, not changed, what goes with them is dimmed
and takes nothing, **Send** turns a ring, and nothing else is sent. With `error`, what went wrong is said under the words, which are there to send again. With `readonly`,
as for a person who may only view it, there is no field and no **Send**, and what goes with the words is not drawn: `note`
stands in their place, "You can read this thread, but you can't write in it." where the page says none. What was being
written is kept, and is back with the field; a focus that was in the composer goes to the feed.

**On a surface.** Alone in a `blazer-surface`'s body, it fills it edge to edge. The surface's height is then what holds it,
and its feed scrolls in the body's place. Its own head and composer are the header and the footer.

## Compose

Its twin, in the part `blazer-compose`, made to this spec:

    BlazerThread(draft, { draft = it }, onSend = { send(it) }, label = "Pip's thread", who = "Collaborator",
        working = doing, placeholder = "Message Pip's thread",
        with = { Text("Includes 2 knob tweaks") }) {
        for (said in messages) key(said.id) { BlazerMessage(said.words, who = said.who, own = said.own) }
    }

The screen holds the draft, as with a field, and takes it away once it is kept. `with` and `action` are drawn in a row, and
while `sending` the screen disables what `with` has to press. Enter
ends a line, as on any touch keyboard. Held to a height, by what it is in, its feed scrolls; in what scrolls already, it is
laid out whole. `empty` is a `String?`, and shows while no `BlazerMessage` is in it. A message is known as new by coming into
the composition, so the screen gives each a `key`. Its parameters are `ThreadParameters`, each named as its variable is,
`note-size` being `noteSize`, given to one thread as `parameters`, or to all inside by `LocalThread`.

Web only: `--blazer-thread-ring`

## Parameters

Each is a CSS variable, set on the thread or on anything around it, and falls back on a project's value or on this spec.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-thread-padding` | either side of its head, its feed and its composer | `--blazer-space-4` |
| `--blazer-thread-air` | above and below what its head and its composer hold | `--blazer-space-3` |
| `--blazer-thread-gap` | between messages, and above and below them all | `--blazer-space-4` |
| `--blazer-thread-inset` | between the things in its head and in its composer | `--blazer-space-2` |
| `--blazer-thread-line` | under its head and over its composer | `--blazer-color-line` |
| `--blazer-thread-ring` | its feed's focus ring | `--blazer-color-accent` |
| `--blazer-thread-font-size` | its label's size | `--blazer-type-size-body` |
| `--blazer-thread-line-height` | its label's line | `--blazer-type-line-body` |
| `--blazer-thread-weight` | its label's weight | `--blazer-type-weight-strong` |
| `--blazer-thread-ink` | its label | `--blazer-color-ink` |
| `--blazer-thread-note-size` | the size of who is there, of what it says empty or read only, and of what goes with the words | `--blazer-type-size-caption` |
| `--blazer-thread-note-line` | their line | `--blazer-type-line-caption` |
| `--blazer-thread-note-ink` | their ink | `--blazer-color-ink-2` |
| `--blazer-thread-lines` | how many lines its field grows to | 8 |

Its messages, field, buttons and badge are theirs, by their own parameters.

## States

| State | How it looks |
| --- | --- |
| rest | its messages, under its head and over its composer |
| empty | `empty`'s words, in the middle of the feed's width |
| working | the working line at the feed's end, and the badge Working where the page says no status |
| sending | the words read only, what goes with them dimmed, and **Send** turning a ring |
| error | what went wrong, under the words, the field's own error |
| readonly | `note` in the composer's place |

What is pressed and written in is the set's own, each in its own states.

## Motion

It has none of its own. Its feed goes to its end at once, as a feed that slides under a person who reads is a feed they lose
their place in; so nothing changes under `prefers-reduced-motion`. Its messages, field and buttons move as theirs do.

## When to use it

Use it for a conversation the person reads and takes part in: a thread with a robot, a character's room, an issue's
replies.

It is not for a list of things to open, which is a list view, nor for what a page says once, which is a banner or a snackbar.
For one message to send and nothing to read, use a field and a button.

## Rules of use

- A screen draws no feed, working line or composer of its own for a conversation: it is this one, holding `blazer-message`s. "I don't want to give the robots any ideas that they can just be free with creating their own UI. They need to all be using Blazer" (Dimitri, dglazkov/reverie#150, Nov 30, 2026)
