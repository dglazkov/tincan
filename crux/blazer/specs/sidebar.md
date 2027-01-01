# Sidebar

A collapsible navigation rail for desktop and a modal slide-over drawer for narrow viewports (`<= 700px`), built on
semantic light-DOM sections, links, buttons, and live slots.

Files: ../dev.ts, ../taken.ts, ../layers.ts, ../modal.ts, ../presence.ts, ../focus-recovery.ts, ../popup.ts, ../sidebar.css, ../sidebar.ts, ../src/lib.rs, ../blazer.js

## Anatomy

    <blazer-sidebar aria-label="Places" storage-key="app-sidebar">
      <a slot="header" href="#/">Brand</a>
      <template data-icon="inbox"><svg viewBox="0 0 16 16">...</svg></template>
      <section>
        <a href="#/" data-icon="inbox" aria-current="page" data-count="3" data-count-tone="accent">Inbox</a>
        <a href="#/later" data-icon="later" data-count="2">Later</a>
      </section>
      <section data-footer>
        <div data-slot="footer"></div>
        <a href="#/settings" data-icon="settings">Settings</a>
      </section>
      <div slot="footer">Signed in</div>
      <span slot="bar">App</span>
    </blazer-sidebar>

- **Rail**: the single navigation container (`<nav>`) rendered inline on desktop and promoted to a `popover="manual"`
  modal drawer (`role="dialog"`, `aria-modal="true"`) at `<= 700px` wide. Its shadow part is `rail`.
- **Header**: the top row of the rail holding the slot `header` for product branding beside the collapse toggle. Its shadow
  part is `header`.
- **Hide**: the built-in **Hide sidebar** `blazer-icon-button` inside the header, collapsing the rail on desktop or
  closing the drawer on narrow viewports. Its shadow part is `hide`.
- **Nav**: the scrollable body holding `<section>` groups, `<hr>` dividers, and mirrored `<a href>` / `<button>` rows
  (36px min-height on desktop, 44px inside the narrow drawer, 12px horizontal padding, +12px indent on `data-child`). Its
  shadow part is `nav`.
- **Footer**: the pinned hairline-separated footer holding the slot `footer` directly, or an ordered `<section
  data-footer>` that interleaves footer nav rows with `<div data-slot="footer">`. Its shadow part is `footer`.
- **Reveal**: the built-in **Show sidebar** `blazer-icon-button` shown when collapsed on desktop (suppressed by
  `no-reveal`), with an optional `attention="unread|alarm"` dot. Its shadow part is `reveal`.
- **Bar**: the compact top bar shown at `<= 700px` wide holding **Show sidebar** and the slot `bar` for mobile header
  content. Its shadow part is `bar`.

Rows support `aria-current="page"`, `data-icon="NAME"` (cloned safely from `<template data-icon="NAME">`), generic
status dots (`data-dot="neutral|accent|good|warn|bad|robot|muted"`, `data-dot-title`), `data-child`, `data-unread`,
`data-count`, `data-count-tone="quiet|accent|bad|pill"`, `data-end-slot="NAME"` for live per-row end widgets, and
trailing row actions (`data-action-href`, `data-action-label`, `data-action-icon`,
`data-action-tone="neutral|accent|good|warn|bad|robot"`, `data-action-active`, `data-action-current`). When any
scrolling row declares a trailing action, an aligned trailing action column is reserved across scrolling rows so counts
stay vertically aligned (omitted when none do, and bypassed on rows using `data-end-slot`). Clicking a mirrored
`<button>` row forwards `.click()` to its source light-DOM `<button>`. Public methods are `show()`, `hide()`,
`toggle()`, and `scrollActiveIntoView()`; state changes emit `toggle`.

## Parameters

Each is a CSS variable, set on the element or on anything around it, and falls back on a project's value or on this spec.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-sidebar-width` | expanded desktop rail width and drawer width | 228px |
| `--blazer-sidebar-fill` | rail and drawer background | `--blazer-color-ground` |
| `--blazer-sidebar-border` | hairline along the rail edge, dividers, and footer | `--blazer-color-line` |
| `--blazer-sidebar-padding` | horizontal padding inside the rail | `--blazer-space-3` |
| `--blazer-sidebar-row-height` | minimum height of desktop navigation rows | 36px |
| `--blazer-sidebar-drawer-row-height` | minimum height of navigation rows inside the narrow drawer | 44px |
| `--blazer-sidebar-row-padding` | horizontal padding inside a navigation row | `--blazer-space-3` |
| `--blazer-sidebar-row-gap` | gap between leading mark, label, count, and action | `--blazer-space-2` |
| `--blazer-sidebar-row-radius` | corner radius of navigation rows | 999px |
| `--blazer-sidebar-child-indent` | extra start indentation on `data-child` rows | `--blazer-space-3` |
| `--blazer-sidebar-font-size` | navigation row label font size | `--blazer-type-size-body` |
| `--blazer-sidebar-line-height` | navigation row label line height | `--blazer-type-line-body` |
| `--blazer-sidebar-ink` | resting navigation row ink | `--blazer-color-ink-2` |
| `--blazer-sidebar-row-hover` | hovered row background | `--blazer-color-sunk` |
| `--blazer-sidebar-row-pressed` | pressed row background | the ink at `--blazer-state-pressed` |
| `--blazer-sidebar-active-fill` | active (`aria-current`) row background | `--blazer-color-accent-wash` |
| `--blazer-sidebar-active-ink` | active (`aria-current`) row ink | `--blazer-color-accent-ink` |
| `--blazer-sidebar-unread-ink` | unread (`data-unread`) row ink | `--blazer-color-ink` |
| `--blazer-sidebar-count-ink` | default quiet count ink | `--blazer-color-ink-3` |
| `--blazer-sidebar-count-size` | count font size | `--blazer-type-size-caption` |
| `--blazer-sidebar-icon-size` | leading row icon size | 18px |
| `--blazer-sidebar-dot-size` | leading status dot diameter | 8px |
| `--blazer-sidebar-ring` | keyboard focus ring color | `--blazer-color-accent` |
| `--blazer-sidebar-bar-fill` | narrow-screen top bar background | `--blazer-color-surface` |
| `--blazer-sidebar-scrim` | backdrop behind the narrow modal drawer | a dark translucent wash |
| `--blazer-sidebar-shadow` | shadow of the narrow slide-over drawer | `--blazer-shadow-float` |

## States

| State | How it looks |
| --- | --- |
| rest | expanded 228px desktop rail (or 48px compact narrow bar), active row tinted in `--blazer-sidebar-active-fill` and `--blazer-sidebar-active-ink`, unread rows stronger in `--blazer-sidebar-unread-ink` |
| hover | non-current enabled row tinted with `--blazer-sidebar-row-hover`, trailing row action raised to full opacity |
| focus | 2px `--blazer-sidebar-ring` outline inside the focused row or around the trailing action, shown to keyboard focus |
| pressed | non-current enabled row tinted with `--blazer-sidebar-row-pressed` |
| collapsed | desktop rail collapsed to 0px width and inert, revealing **Show sidebar** (`part="reveal"`) with optional `attention` dot |
| open | narrow modal drawer open from the start edge over `--blazer-sidebar-scrim`, background inert and scroll locked |

## Motion

- **Desktop collapse and expand**: the rail slides between `--blazer-sidebar-width` and `0px` over
  `--blazer-motion-duration-slide` on `--blazer-motion-easing-quick`, fading opacity over `--blazer-motion-duration-quick`.
- **Narrow drawer**: slides in from the start edge over `--blazer-motion-duration-slide` on
  `--blazer-motion-easing-quick` while its backdrop fades in over `--blazer-motion-duration-quick`.
- **Rows and actions**: row fills transition over `--blazer-motion-duration-state`, and trailing action opacity and hover
  tints over `--blazer-motion-duration-quick`.

Under `prefers-reduced-motion`, everything opens, closes, and highlights at once.

## When to use it

Use it for primary top-level navigation across an app's places, rooms, and pinned utility actions on desktop and narrow
screens.

It is not for switching sections inside a single screen (`blazer-tabs`), choosing one of two to five inline options
(`blazer-segmented`), or selecting one item from a dropdown list (`blazer-select`).

## Rules of use

- Hide the desktop sidebar completely behind a single toggle button instead of shrinking to an icon-only rail, persisting
  collapsed state under `storage-key` with an optional attention dot on **Show sidebar**. "Hide the desktop sidebar
  completely behind a single toggle button instead of shrinking to an icon-only rail, remembering the collapsed state
  across reloads via storage-key and showing an optional attention dot on Show sidebar when hidden" (Dimitri,
  dglazkov/crux#300, Nov 25, 2026)
- On narrow viewports at or below 700px wide, open the same sidebar as a modal slide-over drawer behind that single
  toggle button so pinned footers stay reachable. "On narrow viewports at or below 700px wide, open the same sidebar as a
  modal slide-over drawer behind that single toggle button across both nerd and blog, replacing nerd's top pill strip and
  blog's bottom tab bar so pinned footers stay reachable" (Dimitri, dglazkov/crux#300, Nov 25, 2026)
- Use one shared pill corner radius on navigation rows across products, matching blazer's buttons, chips, and tabs.
  "Use one shared pill corner radius on navigation rows across products, matching blazer's buttons, chips, and tabs"
  (Dimitri, dglazkov/crux#300, Nov 25, 2026)
- Keep `blazer-sidebar` web-only with no Android Compose twin until an Android app needs a navigation drawer. "Ship
  blazer-sidebar as a web-only component with no Android Compose twin until an Android app needs a navigation drawer"
  (Dimitri, dglazkov/crux#300, Nov 25, 2026)
