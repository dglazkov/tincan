# Surface

The box a screen puts what belongs together on: a card in the page's flow, or a panel that floats over the page. It is the
one thing in the set with a fill, an edge and a radius to put a page's own content in, so that no screen draws a box of its
own.

Files: ../dev.ts, ../taken.ts, ../float.css, ../surface.css, ../surface.ts, ../src/lib.rs, ../blazer.js

## Anatomy

    <blazer-surface>The collaborator answers here.</blazer-surface>
    <blazer-surface kind="float" role="region" aria-label="Notes">
      <h2 slot="header">Notes</h2>
      <blazer-list-view aria-label="Notes">...</blazer-list-view>
      <blazer-field slot="footer" aria-label="Note"></blazer-field>
    </blazer-surface>

- **Surface**: its fill, its edge and its corners, as wide as what holds it. Its shadow part is `surface`.
- **Header**, the slot `header`: what it is, above what it holds, with the surface's air on every
  side but below it. Its shadow part is `header`.
- **Body**, the default slot: what it holds, in the surface's air. Its shadow part is `body`.
- **Footer**, the slot `footer`: what is done with it, under what it holds, as a composer, with the surface's air on every
  side but above it. Its shadow part is `footer`.

A `blazer-thread` alone in its body fills it, with the thread's own air: the feed scrolls in the body's place, and the
thread's head and composer stay in view as a header and a footer do. A header or a footer of the surface's own stands over
or under them.

Where the page gives it a `height` or a `max-height`, its body scrolls and its header and footer stay in view. Where it sits,
how wide it is and what it floats over are the page's layout, as `position: fixed` on it. It says nothing of itself to a
reader: a page that means it as a place gives it a `role` and an `aria-label`.

## Kinds

`kind` says which. With none, it is the first.

| Kind | Is |
| --- | --- |
| card | in the page's flow, its edge a line |
| float | over the page, its edge the shadow of what floats |

## Parameters

Each is a CSS variable, set on the surface or on anything around it, and falls back on a project's value or on this spec.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-surface-radius` | its corners | `--blazer-radius-card` |
| `--blazer-surface-padding` | the air around its header, its body and its footer | `--blazer-space-4` |
| `--blazer-surface-fill` | its ground | `--blazer-color-surface` |
| `--blazer-surface-ink` | the ink of what it holds | `--blazer-color-ink` |
| `--blazer-surface-line` | its edge, as a card | `--blazer-color-line` |
| `--blazer-surface-shadow` | its edge and shadow, floating | `--blazer-shadow-float` |

A list drawn edge to edge takes `--blazer-surface-padding: 0`.

## States

| State | How it looks |
| --- | --- |
| rest | its kind's fill, edge and corners |

It takes no press of its own, and is in no other state. A body that scrolls takes the focus of the keys that scroll it, as
the browser's own does.

## Motion

It has none of its own: it is there when the page draws it. A page that brings a panel in and out does so with what it
knows of why.

## When to use it

Use a card to hold together what would not read as one thing without it, as one character's picture, name and takes. Use a
float for a panel over something the person goes on looking at, as a note's box over a walk's view.

It is not for a thing of a list, which is a list row in a list view, flat and with no box. Nor for a page's state that needs
the person, which is a banner, nor for the result of what they just did, which is a snackbar, nor for a word that says what
something is, which is a badge. A menu or a picker of one value is a select.

## Rules of use

- A screen draws no box of its own: a rule that gives an element a fill, with a border or a shadow, and a radius, whatever the element is named, is a piece of this one, which `blazer check` counts as `[drawn-surface]` and `blazer mock` refuses. "I don't want to give the robots any ideas that they can just be free with creating their own UI. They need to all be using Blazer" (Dimitri, dglazkov/reverie#150, Nov 30, 2026)
- A card holds no card: what is grouped inside one is grouped by air and headings. Left standing: "Draw a flat borderless hairline list surface with no outer card borders, shaded section bands, or dashed empty frames" (crux#303, Nov 26, 2026)
