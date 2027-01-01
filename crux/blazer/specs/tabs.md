# Tabs

The sections of a screen, side by side, one always chosen. A line under the chosen tab's words slides to the tab pressed. It is 48 high, to look at and to touch.

Files: ../dev.ts, ../taken.ts, ../press.css, ../press.ts, ../roving-focus.ts, ../layers.ts, ../modal.ts, ../position.ts, ../presence.ts, ../focus-recovery.ts, ../popup.ts, ../select-popup.css, ../select-popup.ts, ../overflow-select.ts, ../tabs.css, ../tabs.ts, ../src/lib.rs, ../blazer.js
Twin: Tabs.kt, OverflowSelect.kt, Select.kt, Press.kt, Theme.kt

## Anatomy

    <blazer-tabs value="threads" aria-label="What the room lists">
      <option value="threads">Threads</option>
      <option value="ideas" data-count="2">Ideas</option>
    </blazer-tabs>

- **List**: what holds the tabs, of role `tablist`, with a line along its foot, the divider. Its shadow part is `tabs`.
- **Tab**: a real button of role `tab`, one to each `<option>`, saying `aria-selected`. Its shadow part is `tab`.
- **Target**: a tab's reach, 48 high, or as wide as the tab where that is wider.
- **Face**: the words' place in a tab, with the padding either side of them.
- **Layer**: the hover and pressed tints, and the focus ring inside them: a pill as high as a chip, centred on the words,
  4 in from either side of the tab, 8 clear of the line under the tabs and 8 below the tab's top.
- **Word**: the option's word, one line. The chosen tab's is stronger, and every tab is as wide as its word would be chosen,
  so that choosing one moves nothing beside it.
- **Count**: an option's `data-count`, beside its word, smaller and in a quieter ink, as Ideas 2. None where it says none.
- **Indicator**: a line along the foot of the chosen tab, as wide as its word and its count, rounded on top. Each tab has
  its own, and the chosen tab's is the one shown, so that a page rendered on the server has it in its place before the
  script has run, measured from nothing.
- **Overflow trigger**: when the tabs overflow available width, the control automatically morphs into a matched-shape
  flat `combobox` bar (`48px` high via `--blazer-tabs-height`, bottom 1px hairline via `--blazer-tabs-divider`,
  `--blazer-tabs-padding`, `--blazer-tabs-selected-weight`, `--blazer-tabs-selected-ink`, chosen tab's `data-count` in
  `--blazer-tabs-count-ink` at `--blazer-tabs-count-font-size` spaced by `--blazer-tabs-gap`, `--blazer-tabs-target`
  touch reach, `--blazer-tabs-ring` focus ring, and rotating chevron).
- **Popover**: the floating panel (`popover="manual"`) in the top layer on desktop or modal bottom sheet on phones
  (`<= 600px`) opened by the morphed trigger. Its shadow part is `popover`.
- **Listbox**: the option list (`role="listbox"`) inside the popover or sheet when morphed, preserving each tab's
  `data-count` in muted ink beside its label. Its shadow part is `listbox`.

The tabs are as wide as their words from the start. Given a width, as `display: flex` or a `width` on the element, they share
it equally, each as wide as its words at the least.

A press, an arrow key, Home or End chooses, and it says `change`; pressing the tab chosen says nothing. As the Tabs pattern
of W3C's ARIA Authoring Practices has it, Tab reaches the chosen tab alone; the left and right arrows go to the tab beside it
and choose it, round from either end; Home and End go to the first and the last. `value` is an attribute and a property,
reflected: a page whose answer comes later sets it back, which says nothing. No value, or one that is none of its tabs,
chooses the first, as one is always chosen. A tab or a count the page changes on an option is drawn as it changes.
`disabled` takes no press. `state="hover"`, `"focus"` or `"pressed"` draws that state without being in it, for a gallery:
never on a page. Hover and pressed show on what is not chosen, and focus on what is, as Tab reaches only that.

It always needs a name: `aria-label` on the element reaches its tablist (or its overflow trigger when morphed), as a reader
meets that and not the element around it. `aria-expanded`, `aria-haspopup`, `aria-current` and
`aria-keyshortcuts` go the same way. `Aria` says them to `blazer::tabs`. What each tab shows is the page's, beside it:
the tabs choose, and the page shows what is chosen.

Overflow is measured on the host's own allocated width using a zero-height, `aria-hidden` sizer when morphed (with 1px
hysteresis so flex rows and grids never oscillate), never morphing when empty, and morphing back inline as soon as
space opens up. When forced `state` is set and tabs fit, it stays inline; when overflowing, it draws the morphed
trigger non-interactively (`disabled` or any forced `state` blocks menu open). Selecting a tab from the menu emits
`change` once only when the value changes.

A tab's own colours are the page's, by what is chosen. As `value` is reflected, a rule says which:

    blazer-tabs[value="ideas"] { --blazer-tabs-indicator: var(--blazer-color-brief-fill); --blazer-tabs-selected-ink: var(--blazer-color-brief-fill); }

## Compose

Its twin, in the part `blazer-compose`, made to this spec:

    BlazerTabs(listOf("Threads", "Ideas"), selected = at, onSelect = { at = it }, label = "What the room lists", counts = listOf(null, "2"))

As every control of Compose's, it does not choose by itself: it says `onSelect` with the index it would choose, and the
screen sets `selected`. `label` is what a reader is told it chooses among, and `counts` the count beside each word, by
its place, null or left out where a tab has none. Its parameters are `TabsParameters`, each named as
its variable is, `selected-ink` being `selectedInk`, given to one as `parameters`, or to all inside by `LocalTabs`. A colour
left unspecified is the theme's, and a screen gives a tab its colours by giving `parameters` by what is chosen. `disabled`,
and `state = Shown.Hover`, `Focus` or `Pressed`, say what they do on a page. Its tabs move by Compose's own focus; it has no
arrow keys of its own, as a phone has none. A `modifier` that gives it a width, as `fillMaxWidth()`, has the tabs share it
equally, and otherwise each is as wide as its words.

When bounded width is narrower than the inline tabs need (`OverflowSelectLayout`), it automatically morphs into a
matched-shape flat bar dropdown trigger (`OverflowTrigger`) of `parameters.height` (48dp default) with a bottom 1dp
`divider` hairline, `parameters.selectedWeight`, `fontSize`, `lineHeight`, `padding`, `ring`, and `parameters.target`
touch reach. It shows the chosen tab's label and optional `count` in `countInk` at `parameters.countFontSize` spaced by
`parameters.gap`, opens `BlazerSelectSheet` (reading `LocalSelect.current`) with all tab labels and counts, and calls
`onSelect(index)` only when the chosen index differs. When `disabled` or a forced `state` is set while overflowing, it
draws non-interactively without opening the sheet; widening past the measured requirement unmorphs back to inline.

## Parameters

Each is a CSS variable, set on the element or on anything around it, and falls back on a project's value or on this spec.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-tabs-height` | how high a tab is drawn | 48px |
| `--blazer-tabs-target` | how far a touch reaches, each way | 48px |
| `--blazer-tabs-radius` | the corners of a tab's tints, which its focus ring follows | `--blazer-radius-chip` |
| `--blazer-tabs-tint-height` | how high a tab's tints and its focus ring are, centred on its words | 32px |
| `--blazer-tabs-tint-inset` | how far in from either side of a tab its tints and its focus ring are | `--blazer-space-1` |
| `--blazer-tabs-padding` | either side of a tab's words | `--blazer-space-3` |
| `--blazer-tabs-gap` | between a word and its count | `--blazer-space-1` |
| `--blazer-tabs-font-size` | its words' size | `--blazer-type-size-label` |
| `--blazer-tabs-line-height` | its words' line | `--blazer-type-line-label` |
| `--blazer-tabs-weight` | a word not chosen, and a count | `--blazer-type-weight-regular` |
| `--blazer-tabs-selected-weight` | the word chosen | `--blazer-type-weight-strong` |
| `--blazer-tabs-ink` | a word not chosen | `--blazer-color-ink-2` |
| `--blazer-tabs-selected-ink` | the word chosen | `--blazer-color-ink` |
| `--blazer-tabs-count-ink` | a count | `--blazer-color-ink-3` |
| `--blazer-tabs-count-font-size` | a count's size | `--blazer-type-size-badge` |
| `--blazer-tabs-indicator` | the indicator | `--blazer-color-ink` |
| `--blazer-tabs-indicator-height` | how high the indicator is | 3px |
| `--blazer-tabs-indicator-radius` | the indicator's two top corners | `--blazer-radius-mark` |
| `--blazer-tabs-divider` | the line along the list's foot | `--blazer-color-line` |
| `--blazer-tabs-ring` | its focus ring | `--blazer-color-accent` |

## States

| State | How it looks |
| --- | --- |
| rest | the indicator under the chosen tab's words, which are in `--blazer-tabs-selected-ink` and its weight, the others in `--blazer-tabs-ink` |
| hover | a tab not chosen tinted in its ink by `--blazer-state-hover`, a pill `--blazer-tabs-tint-height` high on its words, only where there is a pointer that hovers |
| focus | a 2px ring in `--blazer-tabs-ring`, inside the chosen tab's pill, where its tint would be, shown to a keyboard and not to a press |
| pressed | a tab not chosen tinted by `--blazer-state-pressed`, in the same pill as its hover |
| disabled | every tab and the indicator at `--blazer-state-disabled`, taking no press |

## Motion

- **Slide**: the indicator goes from where it was to the tab chosen, and from the width it had to its new tab's, over
  `--blazer-motion-duration-slide`, on `--blazer-motion-easing-quick`: the segmented control's Slide. Not the set's spring,
  which would go past the word it slides to, and out of it. A choice made while it slides starts from where it is.
- **Colours**: the indicator's colour changes over the same duration, and the words' over `--blazer-motion-duration-state`.

It has no ripple: the indicator is what answers a press.

Under `prefers-reduced-motion`, on Android its animator duration scale at nothing, none of it moves: the indicator is at its
end at once.

## When to use it

Use it to switch between the sections of a screen, each a different thing, as a project's Threads and Ideas, or Overview,
Robot, Ideas and Other.

It is not for two to four views of one thing, as Task or Idea, or Kanban or List: that is the segmented control. Nor for
filters, of which some may be off, as Open, Shaped and Discarded: those are chips. Nor for going between the places of an
app, as its foot's bar does.

## Rules of use

- One component draws the tabs of the board and of the phone, with its Compose twin. "Which of nerd's tabs should become blazer's tabs component?": "The board's room tabs and the phone's project tabs: one component, with its Compose twin" (Dimitri, dglazkov/crux#181, round 1)
- The chosen tab is shown by a 3px line as wide as its word, rounded on top, that slides to the tab pressed. "How should blazer's tabs show the one chosen?": "Sliding indicator" (Dimitri, dglazkov/crux#181, round 1)
- Tabs switch between the sections of a screen; the segmented control between views of one thing; chips filter. Left standing in both rounds: "Tabs, segmented and chips each have a use" (Dimitri, dglazkov/crux#181, rounds 1 and 2)
- A tab's tints and its ring have the chip's corners, so that they round as every press in the set does, and not as a field's box. "The border radius of the hover looks wrong compared to the rest of the design system." (Dimitri, dglazkov/crux#186)
- A tab's tints and its ring are a pill as high as a chip, centred on its words, with 8 of air between them and the line under the tabs; the tab stays 48 high to touch. "the bubble around it is too big -- it touches the top of the tab line. That just feels wrong." (Dimitri, dglazkov/crux#203)
- A tab's tints and its ring are 4 in from either side of the tab, so that a pill never meets the edge of the tabs nor its neighbour's. "blazer's tab highlight pills butt against the borders of the tab space. Add padding there" (Dimitri, dglazkov/crux#221)
- Auto-morph into a matched-shape 48 px flat bottom-hairline dropdown trigger whenever tabs overflow available width, preserving tab counts in both the trigger and menu rows, and morph back automatically when space opens up. "Auto-morph both segmented controls and tabs into dropdowns by default whenever their labels no longer fit, and morph back automatically when space opens up" (Dimitri, dglazkov/crux#445, Dec 6, 2026)
- Style morphed tabs as a 48 px flat bar with bottom hairline divider rather than a bordered select box, opening the shared top-layer popover on desktop and modal bottom sheet on phones. "Style morphed triggers with a matched shape instead of the taller default select box" (Dimitri, dglazkov/crux#445, Dec 6, 2026)
