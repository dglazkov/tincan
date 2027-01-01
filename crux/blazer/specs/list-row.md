# List row

One thing of a list, pressed as a whole: its title and, with air between them, its description, a line above them, a mark
before them and something small after them where it has them. It is as wide as what holds it, and at least 48 high.

Files: ../dev.ts, ../taken.ts, ../press.css, ../press.ts, ../action.ts, ../list-row.css, ../list-row.ts, ../src/lib.rs, ../blazer.js
Twin: ListRow.kt, Press.kt, Theme.kt

## Anatomy

    <blazer-list-row href="/p/nerd/708">
      <span slot="overline">nerd · 2h</span>
      Shape the inbox
      <span slot="description">Round 4 waits on you</span>
      <blazer-badge slot="end" kind="warn">Asks</blazer-badge>
    </blazer-list-row>

- **Control**: a real button, or a real link with `href`; it is pressed as a whole, and holds still. Its shadow part is
  `row`.
- **Target**: all of it, and 48 high at least, as a title alone has it.
- **Face**: what is seen: its fill and, above a row that follows another, a hairline.
- **Layer**: over the face: the hover and pressed tints and the ripple.
- **Icon**, the slot `icon`: a mark of the product's own, before the words. It may be left out.
- **Overline**, the slot `overline`: one line above the title, `--blazer-list-row-overline-air` from it, ending in an
  ellipsis. It may be left out.
- **Title**, the default slot: one line, ending in an ellipsis inside what holds it; or as many as
  `--blazer-list-row-title-lines` says, wrapped at its words, its last ending in an ellipsis. A title shorter than its
  lines takes only those it needs, and the row is as high as its words.
- **Description**, the slot `description`: one line under the title, `--blazer-list-row-air` from it, ending in an
  ellipsis. It may be left out.
- **End**, the slot `end`: something small after the words, as a badge or a time. It may be left out.
- **Dot**: in the margin before an unread row.

It says `click`, and the page does what it stands for. `href` goes somewhere, in the same tab or the `target` it names.
`disabled` takes no press, and one with an `href` goes nowhere while it lasts. `unread` is the page's to set and take away,
and a reader hears it where the page's own words say it. `state="hover"`, `"focus"` or `"pressed"` draws that state without
being in it, for a gallery: never on a page.

`aria-label`, `aria-expanded`, `aria-haspopup`, `aria-current`, `aria-pressed` and `aria-keyshortcuts` on the element reach
its control, by attribute or property, as a reader meets that and not the element around it; the element keeps them, for a
page's own CSS. `Aria` says them to `blazer::list_row`. `aria-current` is how a reader hears the row a list is on, and
draws nothing: a page that shows it sets the row's parameters on `[aria-current]`.

## Compose

Its twin, in the part `blazer-compose`, made to this spec:

    itemsIndexed(issues) { index, issue ->
        BlazerListRow(issue.title, onClick = { ... }, description = issue.state, index = index, unread = issue.unread,
            end = { BlazerBadge("Asks", kind = BadgeKind.Warn) }, overline = issue.project)
    }

It says `onClick`, and the screen does what it stands for, going somewhere among it. `index` is its place in its list: a row
after the first has its hairline, which a page knows from what is around it and a screen says. Its parameters are
`ListRowParameters`, each named as its variable is, `dot-fill` being `dotFill`, given to one row as `parameters`, or to all
inside by `LocalListRow`. What a page says by `aria-` a screen says in `modifier`, by `Modifier.semantics`, as
`contentDescription`, `expand` and `selected`, the last for `aria-current`, which joins the control's own.

## Parameters

Each is a CSS variable, set on the row or on anything around it, and falls back on a project's value or on this spec.

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-list-row-radius` | its corners | 0 |
| `--blazer-list-row-target` | how high it is at least | 48px |
| `--blazer-list-row-padding` | above and below what it says | 13px |
| `--blazer-list-row-side` | either side of what it says | `--blazer-space-4` |
| `--blazer-list-row-gap` | between mark, words and end | `--blazer-space-3` |
| `--blazer-list-row-air` | between title and description | `--blazer-space-1` |
| `--blazer-list-row-icon` | its mark's size | 36px |
| `--blazer-list-row-font-size` | its title's size | `--blazer-type-size-row` |
| `--blazer-list-row-line-height` | its title's line | `--blazer-type-line-row` |
| `--blazer-list-row-title-lines` | how many lines its title takes at most | 1 |
| `--blazer-list-row-weight` | its title's weight | `--blazer-type-weight-regular` |
| `--blazer-list-row-ink` | its title | `--blazer-color-ink-2` |
| `--blazer-list-row-description-size` | its description's size | `--blazer-type-size-label` |
| `--blazer-list-row-description-line` | its description's line | `--blazer-type-line-label` |
| `--blazer-list-row-description-ink` | its description | `--blazer-color-ink-3` |
| `--blazer-list-row-overline-air` | between overline and title | 2px |
| `--blazer-list-row-overline-size` | its overline's size | `--blazer-type-size-caption` |
| `--blazer-list-row-overline-line` | its overline's line | `--blazer-type-line-caption` |
| `--blazer-list-row-overline-weight` | its overline's weight | `--blazer-type-weight-strong` |
| `--blazer-list-row-overline-ink` | its overline | `--blazer-color-ink-3` |
| `--blazer-list-row-fill` | its ground | `--blazer-color-surface` |
| `--blazer-list-row-line` | the hairline above it | `--blazer-color-line` |
| `--blazer-list-row-ring` | its focus ring | `--blazer-color-accent` |
| `--blazer-list-row-dot` | the dot's size | 7px |
| `--blazer-list-row-dot-fill` | the dot | `--blazer-color-accent` |
| `--blazer-list-row-unread-weight` | its title's weight, unread | `--blazer-type-weight-strong` |
| `--blazer-list-row-unread-ink` | its title, unread | `--blazer-color-ink` |
| `--blazer-list-row-unread-description-ink` | its description, unread | `--blazer-color-ink-2` |

## States

| State | How it looks |
| --- | --- |
| rest | its title in `--blazer-list-row-ink`, its description quieter |
| hover | the layer tinted in its ink by `--blazer-state-hover`, only where there is a pointer that hovers |
| focus | a 2px ring in `--blazer-list-row-ring`, inside its edge, shown to a keyboard and not to a press |
| pressed | the layer tinted by `--blazer-state-pressed`, and a ripple |
| unread | its title strong and in full ink, its description a step nearer, and a dot in the margin; its overline stays |
| disabled | the face at `--blazer-state-disabled`, taking no press |

Unread goes with each of the others, and the gallery draws each both ways.

## Motion

Full, Material's, by the project's named values:

- **Ripple**, from where it was pressed, or its middle for a key: it grows to `--blazer-motion-ripple-scale` from
  `--blazer-motion-ripple-opacity` to none, over `--blazer-motion-duration-ripple`, on `--blazer-motion-easing-ripple`.
- **Colours** change over `--blazer-motion-duration-state`.

It has no spring, as Material's list has none: a row as wide as the page would move its edges by more than a button is
wide.

Under `prefers-reduced-motion` none of it moves, and hover and pressed still show by their tints.

## When to use it

Use it for one of many things of a kind, each opened or chosen by pressing it: an inbox, a project's issues. Rows follow
one another with nothing between them, and what holds them gives them their corners.

The overline says where a thing stands, as its project and when, so that what it says keeps the description's whole width.
A title and two facts are three lines, not one description joined with dots, which an ellipsis cuts from its end.

It is not for an action done once: that is a button. Nor for choosing among a few things in place: that is a chip.

## Rules of use

- A row keeps `--blazer-list-row-air` between its title and description, and never less. "the spacing between the title
  and description is too cramped" (Dimitri, dglazkov/nerd#708, on the page nerd/708-mock)
- A row is pressed as a whole, and nothing in it is a button. "The action buttons have been confusing for me so far.
  Let's get rid of them." (Dimitri, dglazkov/nerd#708, on the page nerd/708-mock)
