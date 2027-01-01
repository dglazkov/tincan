# Popover

Web only: An adaptive top-layer popover surface for floating forms, confirmations, and anchored inspectors that never covers persistent overlays such as `blazer-snackbar`. Popover supports modal dialogs (with focus trapping and a phone bottom sheet at `600px` and below) and non-modal floating panels (which stay anchored on both desktop and phone and coordinate single-open behavior).

Files: ../dev.ts, ../taken.ts, ../focus-recovery.ts, ../layers.ts, ../modal.ts, ../position.ts, ../presence.ts, ../popup.ts, ../popover.css, ../popover.ts, ../src/lib.rs, ../blazer.js

## Anatomy

    <blazer-popover label="Save patch" modal><blazer-button slot="trigger">Save</blazer-button></blazer-popover>

- **Trigger**: `<slot name="trigger">` opens and closes the popover on click and serves as the default positioning anchor and focus-return target.
- **Popover**: the floating top-layer dialog container (`popover="manual"`). Its shadow part is `popover`.
- **Sheet chrome**: the handle (`34px` by `4px`), title heading (`label`), and close button shown only in modal mode at `600px` and narrower (`state="sheet"`).
- **Body**: the scrollable content region holding the default slot. Its shadow part is `body`.

When `modal` is set, Popover sets `aria-modal="true"`, traps `Tab` navigation inside its content, locks background scrolling and marks outside elements `inert` (while keeping persistent layers interactive), and switches to a bottom sheet at `600px` and narrower matching `blazer-select`.

Without `modal`, Popover stays anchored on both desktop and phone, allows free keyboard focus movement (`aria-modal="false"`), closes other open non-ancestor popovers on open, dismisses on `Escape` and outside clicks, and honors `allow-outside` (`allowOutside`) regions whose clicks keep the popover open.

## Parameters

| Variable | Is | Falls back on |
| --- | --- | --- |
| `--blazer-popover-fill` | Surface fill of the card or sheet | `--blazer-color-surface` |
| `--blazer-popover-radius` | Corner radius of floating cards | `--blazer-radius-float` |
| `--blazer-popover-shadow` | Drop shadow of floating cards | `--blazer-shadow-float` |
| `--blazer-popover-padding` | Inner padding of the body slot | `--blazer-space-3` |
| `--blazer-popover-gap` | Gap between slotted body children | `--blazer-space-2` |
| `--blazer-popover-offset` | Default gap from the anchor edge | `6px` |
| `--blazer-popover-max-width` | Maximum card width | `320px` |
| `--blazer-popover-max-height` | Maximum card height | `420px` |
| `--blazer-popover-scrim` | Backdrop scrim behind modals and sheets | `light-dark(rgb(22 22 21 / 0.32), rgb(0 0 0 / 0.56))` |
| `--blazer-popover-sheet-radius` | Top corner radius on phone sheets | `--blazer-radius-panel` |

## States

| State | How it looks |
| --- | --- |
| rest | card hidden; optional slotted trigger only |
| open | floating card preview visible in flow (`state="open"`) |
| sheet | bottom sheet preview with handle, title, and close button (`state="sheet"`) |

## Motion

Floating cards enter and exit over `--blazer-motion-duration-quick` using `--blazer-motion-easing-quick` opacity and directional translate. Modal bottom sheets slide vertically over `--blazer-motion-duration-slide` while the scrim fades over `--blazer-motion-duration-quick`. Under `prefers-reduced-motion: reduce`, all popover transitions disable immediately.

## When to use it

- **Use Modal Popover (`modal`)** for short, self-contained tasks that require focus or confirmation before continuing, such as saving a named patch or confirming deletion (`sound#235`). On phones it adapts to a full-width bottom sheet.
- **Use Non-modal Popover** when the person keeps interacting with a live surface while choosing options, such as replacing a key's sound while auditioning keys on a piano keyboard (`allow-outside`). It stays anchored on both desktop and phone and ensures only one popover stays open at a time.
- **Do not use it** for single-value dropdown picking (`blazer-select`) or full-screen app navigation (`blazer-sidebar`).

## Rules of use

- Set a clear `label` for modal sheet titles and dialog names, keep non-modal inspectors anchored on phones without converting to a bottom sheet, and allow an external interactive region without dismissing on outside click. Left standing: "modal mode (focus trapping, Escape and outside-click dismissal, focus return, and bottom sheet layout at 600 px and narrower matching Blazer Select) and non-modal mode (anchored on both desktop and phone, no focus trap, Escape dismissal, single-open popover coordination, and an app-supplied allowed outside-interaction region)" (dglazkov/crux#530, Dec 13, 2026)
