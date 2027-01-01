# Select

An adaptive dropdown that chooses one item from a list: a plain list for a handful of options, a pinned type-as-you-go
finder at or above its threshold, an anchored top-layer popover on desktop, and a modal bottom sheet on phones.

Files: ../dev.ts, ../taken.ts, ../form-internals.ts, ../layers.ts, ../modal.ts, ../position.ts, ../presence.ts, ../focus-recovery.ts, ../popup.ts, ../field.css, ../float.css, ../select-popup.css, ../select-popup.ts, ../select.css, ../select.ts, ../src/lib.rs, ../blazer.js
Twin: Field.kt, Picker.kt, Select.kt, Theme.kt

## Anatomy

    <blazer-select label="Project" name="project" value="crux">
      <template data-icon="box"><svg viewBox="0 0 16 16">...</svg></template>
      <optgroup label="Board and tools">
        <option value="crux" data-icon="box" data-description="Shared blazer components">crux</option>
      </optgroup>
    </blazer-select>

- **Label**, the attribute `label`: one line above the trigger box, ending in an ellipsis. Pressing it presses the trigger.
- **Trigger**: a real button of role `combobox` (`aria-haspopup="listbox"`) styled as a field's box, 38 high to look at
  and 48 to touch, echoing the chosen option's cloned leading icon beside its single-line title and optional
  `data-count` in muted ink, or `placeholder` ("Choose an option" where none is given). Its shadow part is `field`.
- **Target**: the trigger's reach, 48 high around it, as wide as the box.
- **Chevron**: a downward chevron at the box's end, rotating upward while open.
- **Note**, below it: `error` where it has one, or else `hint`.
- **Popover**: the floating panel (`popover="manual"`) in the top layer so clipped containers never cut it off, or a
  modal bottom sheet with a drag handle, title, and close button on viewports at or below 600px wide. Its shadow part is
  `popover`.
- **Finder**: shown at or above `threshold` options (default 8; `0` always shows it), matching option titles,
  `data-description` lines, and `<optgroup label>` section names, highlighting matches, hiding empty sections, and
  showing a quiet empty state with a clear button when nothing matches.
- **Listbox**: the scrollable list of options (`role="listbox"`) and sections (`role="group"`), 36px rows on desktop and
  48px touch rows on phones. Its shadow part is `listbox`.

Options are `<option>` and `<optgroup label="...">` children, observed with `MutationObserver`. Each `<option>` may carry
`data-description` and `data-count` (rendered in muted ink beside the label in option rows and in the closed trigger).
Product icons live in light-DOM `<template data-icon="NAME">` elements referenced by `data-icon="NAME"` and are cloned
safely into rows and the closed trigger. `value` participates in form submission, validation (`required`), and reset.
`open` is reflected, `show()` opens, and `close()` closes. Up, Down, Home, and End skip disabled options and section
headings; Enter and Space select; Escape clears a non-empty finder query first, then closes and restores focus to the
trigger; single-letter typeahead jumps in plain-list mode.

## Compose

Its twin, in the part `blazer-compose`, made to this spec, is the field's box on a phone opening a Material 3 modal
bottom sheet, in the project's values:

    BlazerSelect(project, { project = it }, options, "Project")
    BlazerSelectSheet(project, options, { project = it; picking = false }, { picking = false }, title = "Project")

`BlazerSelect` holds `value` and displays the matching `SelectOption` from `options` (`value`, `label`, `description`,
`group`, `disabled`, `icon`, `count`), echoing the chosen option's `icon` and non-empty `count` (in muted `c.ink3` at
`Values.type.size.badge`) beside its single-line label or `placeholder`
("Choose an option" where none is given). Its box is `PickerBox` in `Picker.kt` via `FieldFrame` in `Field.kt` and
`FieldParameters` given as `field`, with a rotating chevron mark and 48dp touch reach. `disabled`, `readonly`, `error`,
`hint`, and `state` are the field's; disabled, read only, or drawn in a state, it does not open. `open` opens the sheet
at once and holds the box's focus ring while open.

`BlazerSelectSheet` can be called alone for custom triggers, built on Material 3 `ModalBottomSheet` with
`skipPartiallyExpanded = true`, `containerColor = parameters.fill`, and Material's tonal surface tint removed. It draws
a drag handle, header title and close button, a compact list when `options.size < threshold` (default 8) or a pinned
type-as-you-go finder at or above `threshold` matching titles, descriptions, and group headings while hiding empty
sections and showing a quiet empty state with a clear action when unmatched, non-empty option `count` values in muted
`c.ink3` at `Values.type.size.badge` beside each option's label, 4dp air between title and description, 48dp minimum
touch rows, a checkmark on the chosen option, and reduced motion when Android's animator scale is 0. Its parameters
are `SelectParameters`, given as `parameters` or to all inside by `LocalSelect`.

Web only: `--blazer-select-radius`, `--blazer-select-shadow`, `--blazer-select-offset`, `--blazer-select-max-height`.
Compose opens every select in a modal bottom sheet instead of an anchored desktop popover.

## Parameters

Each is a CSS variable, set on the element or on anything around it, and falls back on a project's value or on this spec.
Its trigger box reads the field's parameters (`--blazer-field-…`, so toolbars size it with `--blazer-field-height: 32px`);
these style its popover, sheet, and options.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-select-radius` | the desktop popover's corners | `--blazer-radius-float` |
| `--blazer-select-shadow` | the floating surface's shadow | `--blazer-shadow-float` |
| `--blazer-select-fill` | the popover's and sheet's background | `--blazer-color-surface` |
| `--blazer-select-offset` | gap between trigger and desktop popover | 6px |
| `--blazer-select-max-height` | maximum height of the desktop popover | 296px |
| `--blazer-select-option-hover` | hovered or active option's background | the ink at `--blazer-state-hover` |
| `--blazer-select-selected-fill` | the chosen option's background | `--blazer-color-accent-wash` |
| `--blazer-select-selected-ink` | the chosen option's ink and check | `--blazer-color-accent-ink` |
| `--blazer-select-match-line` | underline colour of finder matches | `--blazer-color-accent` |
| `--blazer-select-scrim` | backdrop behind the phone bottom sheet | a dark translucent wash |
| `--blazer-select-sheet-radius` | top corners of the phone bottom sheet | `--blazer-radius-panel` |

## States

| State | How it looks |
| --- | --- |
| rest | the trigger showing the chosen option (with its icon) or placeholder, edged in its line |
| hover | the trigger's edge hovered, or an enabled option's background hovered |
| focus | the trigger's 2px focus ring, or the finder/close/clear button's ring |
| disabled | dimmed at `--blazer-state-disabled`, taking no press or key |
| readonly | on `--blazer-field-readonly-fill`, not opening on press or key |
| error | the field's error edge, ring, and note |
| open | the trigger's ring held, chevron rotated, and popover or sheet open |

## Motion

- **Desktop popover**: fades in and rises 4px (or drops 4px when flipped above) over `--blazer-motion-duration-quick` on
  `--blazer-motion-easing-quick`, with the chevron turning in the same duration.
- **Phone sheet**: slides up over `--blazer-motion-duration-slide` on `--blazer-motion-easing-quick` while its scrim
  fades in over `--blazer-motion-duration-quick`.

Under `prefers-reduced-motion` everything appears and turns at once.

## When to use it

Use it whenever a person chooses one option from a list of choices, from a handful of items up to long searchable lists
with sections, descriptions, and icons.

It is not for two to five choices that stay side by side and switch a view in place: that is `blazer-segmented`. Nor for
switching screens at the top of a page: that is `blazer-tabs`.

## Rules of use

- Stay a dropdown trigger at every item count and never morph into inline segmented pills, using a plain list below
  threshold and a pinned finder at or above it. "a pretty robust selector that auto-shapes into the right control. When
  there are only a handful of items, it's a simple list to select an item. When the number of items grows, there's a type
  as you go finder built in." (Dimitri, dglazkov/crux#290, Nov 25, 2026)
- Open every select in a modal bottom sheet on narrow viewports at or below 600px wide, compact for short lists and
  taller with a pinned finder for longer lists. "Open every select in a bottom sheet on phones, both in Android Compose
  and on narrow web viewports at or below 600px wide, compact for short lists and taller with a pinned finder for longer
  lists" (Dimitri, dglazkov/crux#290, Nov 25, 2026)
- Echo the chosen option's icon beside its title in the closed trigger box while keeping the trigger single-line. "Echo
  the chosen option's icon beside its title in the closed trigger box while keeping the trigger single-line" (Dimitri,
  dglazkov/crux#290, Nov 25, 2026)
- A native `<select>` element is the browser's own selector, and `blazer check` counts `<select>` as a piece of this
  component without flagging `[role=listbox]` mention popups. "Count raw HTML `<select>` elements as pieces of
  `blazer-select` in `blazer check` via a unified native-piece table, grandfathering existing counts against main's
  baseline without flagging `[role=listbox]` mention popups" (d-check-select, dglazkov/crux#290, ask 1)
