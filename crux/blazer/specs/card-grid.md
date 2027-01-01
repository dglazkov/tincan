# Card grid

Web only: A group of cards that fits as many equal columns as its container allows. Each screen supplies its own cards in reading order.

Files: ../dev.ts, ../taken.ts, ../roving-focus.ts, ../focus-recovery.ts, ../layers.ts, ../card-grid.css, ../card-grid.ts, ../src/lib.rs, ../blazer.js

## Anatomy

    <blazer-card-grid role="group" aria-label="Artifacts" watch-end>
      <div data-section>Starred</div>
      <blazer-surface>
        <a data-primary href="/preview">Piano keys</a>
        <a slot="footer" href="/issue">View issue</a>
      </blazer-surface>
      <div data-section>Today</div>
      <blazer-surface>
        <a data-primary href="/other">Metronome</a>
      </blazer-surface>
    </blazer-card-grid>
    <blazer-card-grid role="group" aria-label="Topic map">
      <button type="button" data-primary aria-pressed="false">Keyboards</button>
      <button type="button" data-primary aria-pressed="true">Sound</button>
    </blazer-card-grid>

- **Cards**, the default slot: one direct child per cell, with one native link or button marked
  `data-primary` on or inside each card. Keep other controls separate from that action.
- **Sections**: optional direct light-DOM children marked `data-section`, matching
  `blazer-list-view`. Each visible section header spans the full grid width (`grid-column: 1 / -1`),
  starts a fresh row of cards, and renders a hairline top divider with sentence-case caption text
  and no shaded band or decorative brow. The first visible slotted element suppresses its top
  hairline and top padding, including when earlier sections or cards are `hidden`.
- **Grid**: rows fill from the start of the line. Its shadow part is `grid`.

Tab enters the main actions at the last focused card or the first available card. Other controls
(including any toggle button inside a `[data-section]` header) keep their own Tab stops and keys.
Left and Right follow the card's visual row, reversed in right-to-left text, and stop at row edges
without crossing a section boundary. In an ungrouped grid, Up and Down stay in the same column and
stop at an edge or a missing cell. When visible `[data-section]` headers are present, every visible
section breaks the row and resets column index to 0; Up and Down move to the same column (clamped to
the last card of a shorter row) in the previous or next visual row, crossing section headers while
skipping empty or collapsed sections and disabled actions. Home and End reach the first and last
available cards across all sections. Disabled actions keep their places and arrows skip them.

Hide a card or section header with `hidden`, or remove it. Collapse a section by keeping its
`[data-section]` header visible and setting `hidden` on its cards; hidden sections and hidden cards
collapse cleanly with no stray gaps. If the focused card is hidden or removed, focus moves to the
next available card or back to the preceding one. Keep the same elements when filtering to preserve
focus. The screen sets the links, handles activation and updates `aria-pressed` for a toggle.

**Approaching the end.** Set `watch-end` (Boolean property `watchEnd`, off by default) to receive
a bubbling, composed `near-end` event. It fires when you scroll down in the enclosing panel or
page and any part of the last row of visible cards is in view, or navigate to that row with the
arrow keys or End. Trailing `hidden` cards and `[data-section]` headers are ignored when locating
the last visible card. If everything fits, a downward wheel gesture or swipe up over the cards
works too.

    grid.addEventListener("near-end", () => {
      if (hasMore && !loading && !error) loadNextBatch();
    });

The grid checks the current layout on each move. Opening, resizing and changing cards alone
send nothing. Moving within the row sends no repeat. Move away and return, or append cards
and approach the new end, to hear it again. Remove `watch-end` to stop listening for movement.
The screen manages requests, retries and how many cards it keeps. Append without replacing
existing cards to keep keyboard focus and links.

## Parameters

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-card-grid-min` | Minimum card width, capped at the available width | `calc(5 * var(--blazer-space-8) + var(--blazer-space-3))` |
| `--blazer-card-grid-gap` | Space between rows and columns | `--blazer-space-4` |
| `--blazer-card-grid-section-ink` | `[data-section]` header text color | `--blazer-color-ink-3` |
| `--blazer-card-grid-section-line` | `[data-section]` header top hairline color | `--blazer-color-line` |

## States

| State | How it looks |
| --- | --- |
| rest | Equal columns with space left open after the last card. Optional `[data-section]` headers span full width with a hairline top divider suppressed on the first visible child. Cards show their own focus and selection. |

## Motion

Cards reflow immediately as the width changes. They keep their reading order.

## When to use it

Use a grid to browse previews or select topics. Use a list view for rows with a shared search toolbar.

## Rules of use

- Keep search, filtering, data loading and actions on the screen. Left standing: "Keep content, links and actions with each screen." (dglazkov/nerd#2585, Dec 18, 2026)
