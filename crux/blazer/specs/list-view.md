# List view

A filterable, searchable list container that owns the 32px filter chip toolbar, inline left-expanding search pill,
trailing toolbar controls, flat borderless hairline surface, section headers, calm built-in status views, and footer
slot while products keep row ownership.

Files: ../dev.ts, ../taken.ts, ../list-view.css, ../list-view.ts, ../src/lib.rs, ../blazer.js
Twin: ListView.kt, Chip.kt, IconButton.kt, Progress.kt, Button.kt, Theme.kt

## Anatomy

    <blazer-list-view aria-label="Inbox items" filter="all" searchable>
      <template data-icon="needs"><svg viewBox="0 0 16 16">...</svg></template>
      <option value="all" data-count="6">All</option>
      <option value="needs" data-count="2" data-icon="needs">Needs you</option>
      <blazer-segmented slot="end" value="new" aria-label="Order">...</blazer-segmented>
      <div data-section>In conversation</div>
      <blazer-list-row href="#item-1" unread>Add a blazer list component</blazer-list-row>
      <span slot="footer">Shortcuts</span>
    </blazer-list-view>

- **Toolbar**: the header strip holding the filter chips, trailing controls, result count, and inline search trigger. Its
  shadow part is `toolbar`.
- **Chips**: the 32px `<blazer-chip>` group built from light-DOM `<option>` children (`value`, text label, `data-count`
  formatted as `Label · N`, `data-icon` cloned safely from `<template data-icon="NAME">`, `data-keep`, `disabled`),
  wrapping above 600px wide and scrolling horizontally with 8px vertical breathing room and a right-edge fade at or
  below 600px wide. A row that scrolls keeps its selected chip whole and clear of the fade: as it is first drawn, as
  `filter` changes, and as the row's own width does. As a count grows, or a filter comes or goes, it does so only if that
  is what cut the chip: one a person scrolled out of view stays there. It scrolls no farther than that chip needs, never
  scrolls the page, and waits for a person's own scrolling to end. Its shadow part is `chips`.
- **End**: the trailing toolbar slot (`the slot \`end\``) for sort segmented controls or actions like **Select**, plus the
  `result-count` muted tabular-nums summary (`end` fades while `search-open` is active) and the 32px search spacer.
  Its shadow part is `end`.
- **Search**: the collapsible 32px search control enabled by `searchable` (`search-open`, `query`, `search-placeholder`,
  `search-label`, methods `openSearch()`, `closeSearch()`, `clearSearch()`), expanding leftward into a 32px pill with
  zero layout shift and including a clear/close button. Its shadow part is `search`.
- **Surface**: the flat borderless hairline container with configurable inline bleed (`--blazer-list-view-bleed`) and a
  single top hairline, holding the default slot for product `<blazer-list-row>` elements and interleaved `[data-section]`
  section headers (`position: relative; z-index: 1; margin-bottom: -1px;` masking the row hairline beneath). Its shadow
  part is `surface`.
- **Status**: the calm unboxed status view shown when `status` is `empty`, `no-matches`, `loading`, or `error`, reading
  `status-title`, `status-body`, `status-action`, `status-tone` (`good` | `error`), `the slot \`status-icon\``, and
  `the slot \`status-action\``, using `<blazer-progress>` for `loading` and `<blazer-button kind="subtle">` for
  `status-action`. Its shadow part is `status`.
- **Footer**: the compact footer row below the surface holding `the slot \`footer\``. Its shadow part is `footer`.

Chips with `data-count="0"` stay hidden unless `keep-empty-filters` is set on the host or `data-keep` is set on the
option. Pressing a chip reflects `filter` and emits `filter-change` (`detail: { filter }`). Opening, typing in, or
closing search emits `search-toggle` (`detail: { open }`) and `search` (`detail: { query, open }`); pressing the built-in
status button emits `status-action`.

## Compose

Its twin, in the part `blazer-compose`, made to this spec, is `BlazerListView` and helper `BlazerListSectionHeader` in
the project's values:

    BlazerListView(filters = filters, search = search, status = status) { ... }
    BlazerListSectionHeader("In conversation", trailing = "1", first = true)

`ListViewFilter(value, label, count, keepWhenEmpty, icon)` and `ListViewFilters(items, selected, onSelect, keepEmpty)`
render a horizontally scrolling 32dp `BlazerChip` row (`8.dp` spacing, `8.dp` vertical padding so 48dp touch targets
do not clip) formatting counts as `"$label · $count"`, hiding `count == 0` chips unless `keepWhenEmpty` or
`filters.keepEmpty` is true, with a soft right-edge fade when `search != null`, and keeping the selected chip whole in
view as the web's row does. `ListViewSearch(query, onQueryChange,
expanded, onExpandedChange, placeholder, label)` places a 32dp subtle `BlazerIconButton` trigger (48dp touch reach)
that animates leftward across the toolbar width into a 32dp search pill with zero vertical layout shift using
`Values.motion` (instant when Android's animator scale is 0), leading search icon, `BasicTextField` with
`FocusRequester`, and trailing clear/close button (`×` clears non-empty text keeping focus, or collapses when empty).

`ListViewStatus` is a sealed interface covering `Empty`, `NoMatches`, `Loading` (using `BlazerProgress`), and `Error`
(null renders `content`), keeping the search trigger reachable on `Empty`. Its flat borderless top-hairline surface
renders either the active status or caller `content` (preserving `LazyColumn`, `SwipeToDismissBox`, and pagination) and
optional `footer`. Its parameters are `ListViewParameters`, given as `parameters` or to all inside by `LocalListView`.

Web only: `--blazer-list-view-bleed`, `--blazer-list-view-search-width`. Compose spans the full container width and
expands inline search across the full toolbar width on phones.

## Parameters

Each is a CSS variable, set on the element or on anything around it, and falls back on a project's value or on this spec.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-list-view-bleed` | inline bleed of the list surface and section headers | `--blazer-list-row-side`, falling back on `--blazer-space-4` |
| `--blazer-list-view-gap` | vertical gap between toolbar, surface, and footer | `--blazer-space-3` |
| `--blazer-list-view-toolbar-gap` | gap between filter chips and trailing toolbar controls | `--blazer-space-2` |
| `--blazer-list-view-fill` | surface and section header background | `--blazer-color-surface` |
| `--blazer-list-view-line` | top hairline of the surface and section headers | `--blazer-color-line` |
| `--blazer-list-view-search-width` | expanded desktop search pill width | 300px |
| `--blazer-list-view-search-fill` | expanded search pill background and edge fade | `--blazer-color-surface` |
| `--blazer-list-view-search-line` | expanded search pill border | `--blazer-color-line-strong` |
| `--blazer-list-view-search-ring` | focused search pill border | `--blazer-color-accent` |
| `--blazer-list-view-section-ink` | `[data-section]` header text color | `--blazer-color-ink-3` |
| `--blazer-list-view-count-ink` | `result-count` text color | `--blazer-color-ink-3` |
| `--blazer-list-view-status-title-ink` | status heading color | `--blazer-color-ink` |
| `--blazer-list-view-status-body-ink` | status supporting text color | `--blazer-color-ink-3` |
| `--blazer-list-view-status-good-ink` | status icon color when `status-tone="good"` | `--blazer-color-good-ink` |
| `--blazer-list-view-status-error-ink` | status heading and icon color when `status="error"` or `status-tone="error"` | `--blazer-color-bad-ink` |
| `--blazer-list-view-footer-ink` | footer text color | `--blazer-color-ink-3` |

## States

| State | How it looks |
| --- | --- |
| rest | toolbar with wrapped or scrolling filter chips, optional trailing controls and 32px search trigger, flat hairline surface showing rows and `[data-section]` headers |
| searching | `search-open` expanded leftward into a 32px pill (`min(--blazer-list-view-search-width, 100%)` on desktop, `100%` at `<= 600px`) while fading `slot="end"` |
| empty | calm unboxed empty status view replacing rows inside the hairline surface while keeping toolbar chips and search reachable |
| no-matches | calm unboxed no-matches view with optional `status-action` button such as **Clear filters** |
| loading | inline `<blazer-progress>` spinner beside `status-title` centered on the surface |
| error | unboxed error view with `status-title` and error icon in `--blazer-list-view-status-error-ink` and optional retry action |

## Motion

- **Search expand and collapse**: the search pill animates its `width` between `32px` and
  `min(var(--blazer-list-view-search-width, 300px), 100%)` over `--blazer-motion-duration-slide` on
  `--blazer-motion-easing-quick`.
- **Search chrome and trailing fade**: the search input, clear/close button, border, shadow, and trailing
  `slot="end"` opacity transition over `--blazer-motion-duration-quick` on `--blazer-motion-easing-quick`.

Under `prefers-reduced-motion`, search expands, collapses, and fades at once.

## When to use it

Use it for filterable or searchable collections of rows — such as an inbox, issue buckets, or post lists — where the
toolbar, flat hairline surface, section headings, and empty/loading/error states belong together while the product
keeps row interactions, sorting, and pagination.

It is not for plain non-filterable navigation lists (`blazer-sidebar`), individual rows (`blazer-list-row`), or choosing
one value from a dropdown (`blazer-select`).

## Rules of use

- Draw a flat borderless hairline list surface with no outer card borders, shaded section bands, or dashed empty frames,
  aligning row text flush with the heading and toolbar. "Use a flat borderless hairline list surface with no outer card
  borders, no shaded section bands, no dashed empty frames, and no 20dp GroupedList cards on Android Ideas, aligning row
  text flush with the heading and toolbar while keeping left margin room for unread dots and hover washes" (Dimitri,
  crux#303, Nov 26, 2026)
- Use one collapsible search control at the right edge of the toolbar that expands leftward in line with zero layout
  shift, fading trailing controls on desktop and spanning full width on narrow screens. "Use one unified collapsible
  search control at the right edge of the toolbar across all searchable lists; clicking the search icon animates a 32px
  pill expanding leftward in line with zero layout shift, keeping filter chips visible and fading trailing end controls
  on desktop and spanning the full toolbar width on narrow screens" (Dimitri, crux#303, Nov 26, 2026)
- Hide zero-count filter chips by default unless `keep-empty-filters` or `data-keep` preserves fixed lifecycle buckets.
  "Hide filter chips with count 0 by default while allowing fixed lifecycle buckets such as **Ideas** to stay visible via
  `keep-empty-filters` / `data-keep` on web and `keepEmpty` / `keepWhenEmpty` in Compose" (crux#303, Nov 26, 2026)
- Keep the search trigger reachable in the toolbar even when `status="empty"` so users can search past done items.
  "Keep the search icon reachable in the toolbar even when `status="empty"` so **Inbox** users can still search past
  **Done** items on **All clear** across both web and Android" (crux#303, Nov 26, 2026)
- Give `blazer-list-row` and `blazer-list-view` sole ownership of row hairlines across `[hidden]` rows and
  `[data-section]` headers. "Give `blazer-list-row` and `blazer-list-view` sole ownership of row hairlines: suppress the
  top hairline on the first visible child in `ts/blazer/list-row.css` so `[hidden]` rows in `blog/posts.js` never draw
  a double top line, overlap `[data-section]` headers cleanly in `list-view.css` with `margin-bottom: -1px` on a surface
  background instead of invalid `::slotted() +` selectors, and drop duplicate `.inbox-row` border-top rules in nerd
  `app.css`" (crux#303, Nov 26, 2026)
