# Segmented

One of a few, two to five, side by side with one always chosen, for two views of the same thing, or, with `optional`, none
chosen until a press chooses one. A single thumb slides behind the words. It is 32 high to look at and 48 to touch.

Files: ../dev.ts, ../taken.ts, ../press.css, ../press.ts, ../form-internals.ts, ../roving-focus.ts, ../layers.ts, ../modal.ts, ../position.ts, ../presence.ts, ../focus-recovery.ts, ../popup.ts, ../select-popup.css, ../select-popup.ts, ../overflow-select.ts, ../segmented.css, ../segmented.ts, ../src/lib.rs, ../blazer.js
Twin: Segmented.kt, OverflowSelect.kt, Select.kt, Press.kt, Theme.kt

## Anatomy

    <blazer-segmented value="task" aria-label="Issue type">
      <option value="task">Task</option>
      <option value="idea">Idea</option>
    </blazer-segmented>

- **Track**: what holds the rest, of role `radiogroup`, its corners the only ones that are said. Its shadow part is `segmented`.
- **Thumb**: the one thing that moves: behind the word chosen, and as wide as one choice. Its corners are the track's less
  the inset, whatever those are, so that the two are always concentric. With none chosen there is no thumb: the track and
  its words alone.
- **Choice**: a real button of role `radio`, one to each `<option>`, saying `aria-checked`. It holds still, as a press leaves
  the reach of the next touch as it was. Its shadow part is `choice`.
- **Target**: a choice's reach, 48 high around it, or as wide as the choice where that is wider.
- **Face**: the word's place in a choice.
- **Layer**: over a face, clipped to its corners: the hover and pressed tints.
- **Label**: the option's word, one line, in the middle of its choice, ending in an ellipsis inside what holds it.
- **Overflow trigger**: when the choices overflow available width, the control automatically morphs into a matched-shape
  `combobox` button (`32px` high via `--blazer-segmented-height`, pill radius `--blazer-segmented-radius`, sunk fill
  `--blazer-segmented-track`, 1px hairline, `--blazer-segmented-padding`, `--blazer-segmented-weight`,
  `--blazer-segmented-target` touch reach, `--blazer-segmented-ring` focus ring, and rotating chevron), displaying the
  chosen word or, with `optional` and nothing chosen, `aria-label` (or `"Choose an option"`) in muted ink until chosen.
- **Popover**: the floating panel (`popover="manual"`) in the top layer on desktop or modal bottom sheet on phones
  (`<= 600px`) opened by the morphed trigger. Its shadow part is `popover`.
- **Listbox**: the option list (`role="listbox"`) inside the popover or sheet when morphed. Its shadow part is `listbox`.

Each choice is as wide as the widest, and the track as wide as they make it, or as what it is given. So the thumb's place
is known from the number of choices and which is chosen alone: nothing is measured, and a page rendered on the server
has it in its place before the script has run.

A press or an arrow key chooses, as a radio does, and it says `change`; pressing the one chosen says nothing. `value` is an
attribute and a property, reflected: a page whose answer comes later sets it back, which says nothing. No value, or one
that is none of its choices, chooses the first, as one is always chosen. `disabled` takes no press.

`optional`, a boolean attribute, and `optional` of `blazer::Segmented`, lets it choose none (crux#224). With it, no value,
or one that is none of its choices, chooses none: `value` is then nothing and is not reflected, no thumb is drawn, every
choice says `aria-checked="false"`, and Tab and the element's focus reach the first. A press, or an arrow key from the
choice it is pressed on, chooses as it does without, and says `change`; the thumb then comes in at that choice, at once,
sliding from nowhere, and slides from there as it does without. A page sets `value` to nothing to choose none again,
which says nothing. With a value that names a choice, it is as it is without `optional`.

    <blazer-segmented optional aria-label="Side">
      <option value="explore">Explore</option>
      <option value="shape">Shape</option>
    </blazer-segmented> `state="hover"`,
`"focus"` or `"pressed"` draws that state without being in it, for a gallery: never on a page. Hover and pressed show on
what is not chosen, and focus on what Tab reaches: the one chosen, or the first where none is.

It always needs a name: `aria-label` on the element reaches its track (or its overflow trigger when morphed), as a reader
meets that and not the element around it. `aria-expanded`, `aria-haspopup`, `aria-current` and
`aria-keyshortcuts` go the same way. `Aria` says them to `blazer::segmented`.

Overflow is measured on the host's own allocated width using a zero-height, `aria-hidden` sizer when morphed (with 1px
hysteresis so flex rows and grids never oscillate), never morphing when empty, and morphing back inline as soon as
space opens up. When forced `state` is set and choices fit, it stays inline; when overflowing, it draws the morphed
trigger non-interactively (`disabled` or any forced `state` blocks menu open). Selecting an option from the menu updates
`value`, syncs the form, and emits `change` once only when the value changes.

A choice's own colours are the page's, by what it chooses. As `value` is reflected, and the track's two colours are read
each from one variable, a pair says which is which:

    blazer-segmented[value="task"] { --blazer-segmented-fill: var(--blazer-color-robot-fill); --blazer-segmented-ink: var(--blazer-color-brief-ink); }
    blazer-segmented[value="idea"] { --blazer-segmented-fill: var(--blazer-color-brief-fill); --blazer-segmented-ink: var(--blazer-color-robot-ink); }

## Compose

Its twin, in the part `blazer-compose`, made to this spec:

    BlazerSegmented(listOf("Task", "Idea"), selected = at, onSelect = { at = it }, label = "Issue type")

As every control of Compose's, it does not choose by itself: it says `onSelect` with the index it would choose, and the
screen sets `selected`. `selected` is an `Int?`: null chooses none, its `optional` with nothing chosen, as Compose has no
attributes: no thumb is drawn, no choice is selected, and a press says `onSelect` as it does with one chosen. The thumb then
comes in at its choice without sliding from the first. An index outside its choices chooses the nearest. `label` is what a reader is told it chooses among. Its parameters are `SegmentedParameters`, each
named as its variable is, `selected-ink` being `selectedInk`, given to one as `parameters`, or to all inside by `LocalSegmented`.
A colour left unspecified is the theme's, and a screen gives a choice its colours by giving `parameters` by what is chosen.
`disabled`, and `state = Shown.Hover`, `Focus` or `Pressed`, say what they do on a page. Its choices move by Compose's own
focus; it has no arrow keys of its own, as a phone has none. A `modifier` that gives it a width it fills, and otherwise it
is as wide as its words.

`height` is its least: at a phone's larger text it is as high as its words' line and the inset above and below it, side by
side or morphed, so that no word is cut, and its corners stay the same share of its height (crux#817).

When bounded width is narrower than the inline choices need (`OverflowSelectLayout`), it automatically morphs into a
matched-shape pill dropdown trigger (`OverflowTrigger`) of `parameters.height` (32dp default), `parameters.radius`,
`track` fill with a 1dp `c.line` hairline, `parameters.weight`, `fontSize`, `lineHeight`, `padding`, `ring`, and
`parameters.target` (48dp) touch reach. It shows the chosen label or `label.ifBlank { "Choose an option" }` when
`selected == null`, opens `BlazerSelectSheet` (reading `LocalSelect.current`), and calls `onSelect(index)` only when
the chosen index differs. When `disabled` or a forced `state` is set while overflowing, it draws non-interactively
without opening the sheet; widening past the measured requirement unmorphs back to inline.

Web only: `optional`. Compose says it by a null index, as the paragraph above says.

## Parameters

Each is a CSS variable, set on the element or on anything around it, and falls back on a project's value or on this spec.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-segmented-radius` | the track's corners, from which the thumb's are worked out | `--blazer-radius-chip` |
| `--blazer-segmented-height` | how high the track is drawn | 32px |
| `--blazer-segmented-target` | how far a touch reaches, each way | 48px |
| `--blazer-segmented-inset` | between thumb and track, all round | 3px |
| `--blazer-segmented-padding` | either side of a word | `--blazer-space-3` |
| `--blazer-segmented-font-size` | its words' size | `--blazer-type-size-label` |
| `--blazer-segmented-line-height` | its words' line | `--blazer-type-line-label` |
| `--blazer-segmented-weight` | its words' weight | `--blazer-type-weight-medium` |
| `--blazer-segmented-ink` | a word not chosen | `--blazer-color-ink-2` |
| `--blazer-segmented-track` | its track | `--blazer-color-sunk` |
| `--blazer-segmented-fill` | its thumb | `--blazer-color-ink` |
| `--blazer-segmented-selected-ink` | the word chosen | `--blazer-color-ground` |
| `--blazer-segmented-ring` | its focus ring | `--blazer-color-accent` |

## States

| State | How it looks |
| --- | --- |
| rest | the thumb behind the word chosen, in `--blazer-segmented-selected-ink`, the others in `--blazer-segmented-ink` |
| hover | a choice not chosen tinted in its ink by `--blazer-state-hover`, only where there is a pointer that hovers |
| focus | a 2px ring in `--blazer-segmented-ring`, 2px off the choice, shown to a keyboard and not to a press |
| pressed | a choice not chosen tinted by `--blazer-state-pressed` |
| disabled | thumb and faces at `--blazer-state-disabled`, taking no press |
| optional | with none chosen, the track and every word in `--blazer-segmented-ink`, no thumb, focus on the first |

## Motion

- **Slide**: the thumb goes to the choice, over `--blazer-motion-duration-slide`, on `--blazer-motion-easing-quick`. Not
  the set's spring: that goes 9.8% past its end, which on a thumb that travels 57 is 5.6 past it, and out of a track
  whose inset is 3.
- **Colours**: the thumb's colour changes over the same duration, and the words' over `--blazer-motion-duration-state`.
- **Coming in**: from none chosen, the thumb is drawn at its choice at once. It does not slide from the first, which was
  never chosen.

It has no ripple: the thumb is what answers a press.

Under `prefers-reduced-motion`, on Android its animator duration scale at nothing, none of it moves: the thumb is at its end at once.

## When to use it

Use it to choose one of two to five things that stay in view, where one is always chosen and it changes what is around it at once, as Task or Idea, or Kanban or List.

Use `optional` where none chosen is a state of its own, as a thread's two sides, Explore and Shape, neither on while it
builds.

It is not for filters, of which some may be off, or several on: those are chips, however few. Nor for something on or off:
that is a switch. Nor for more than five, or words too long to share a line.
Nor for the sections of a screen, each a different thing, as Threads and Ideas: those are tabs.

## Rules of use

- The thumb and the track are concentric: only the track's corners are said, by the chip's value at 32 high, and at another height the same share of it, as 20 at 40 high. "Current solution doesn't have the proper concentric border radius" (Dimitri, dglazkov/crux#171)
- One thumb moves between the choices, so that the eye sees one replace the other. "Current solution doesn't have the proper concentric border radius and no animation." (Dimitri, dglazkov/crux#171)
- Nothing chosen is for a control that sets something aside from what goes on by itself, as a thread that builds on its own until a press on Explore takes it back to the drawing board; never for a choice that must be made, which keeps one always chosen. "The two sides, neither on" (Dimitri, dglazkov/nerd#1408, ask 2)
- Task or Idea and Kanban or List are this. "Which controls should the new component replace?": "Task | Idea and Kanban | List" (Dimitri, dglazkov/crux#171, round 1)
- Auto-morph into a matched-shape 32 px pill dropdown trigger whenever choices overflow available width, and morph back automatically when space opens up. "Auto-morph both segmented controls and tabs into dropdowns by default whenever their labels no longer fit, and morph back automatically when space opens up" (Dimitri, dglazkov/crux#445, Dec 6, 2026)
- Style the morphed trigger to match the segmented pill shape and reuse blazer's top-layer desktop popover and phone bottom sheet. "Style morphed triggers with a matched shape instead of the taller default select box" (Dimitri, dglazkov/crux#445, Dec 6, 2026)
