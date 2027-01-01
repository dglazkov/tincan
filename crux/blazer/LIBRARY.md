# Blazer

The design system: components for the web and Android, a written spec for each, and a command that checks your screens
against them.

## Build with it when

- You draw a screen that people use: a control panel, a list, a form, a page of settings.
- You draw a mock for someone to judge. Real components make it look like what ships.
- Your project has a web page and an Android app that should look alike.

## What it gives, and what of yours it replaces

- **`blazer`:** Web components in one script. They replace your own controls and their CSS, with their focus, keyboard
  and touch rules. `blazer spec` lists them all, and one that it doesn't list isn't here:
  - **To press or choose:** Button, icon button, floating action, chip, checkbox, switch, segmented, tabs and select (a
    dropdown or menu of choices).
  - **To type or set:** Field (one line or several), date picker, time picker, slider and knob.
  - **To hold other things:** Surface (a card or panel), card grid, list view, list row, popover (a dialog too) and
    sidebar.
  - **To tell:** Badge, banner, snackbar (a toast), progress (a spinner), message and thread (a chat).
- **`blazer-compose`:** The same for Android, in Compose, but for those that are for the web alone: card grid,
  knob, popover, sidebar and surface. It replaces your own twins of the web's controls.
- **The command `blazer`:** Installed on this machine, not copied. It turns one file of colors, sizes and type into
  CSS and Kotlin, prints each component's spec, makes a gallery and a mock from real components, and finds colors and
  boxes drawn by hand. It replaces color constants in two languages, and a style guide that nothing checks.

Your colors, sizes and layouts stay yours. A component takes them from your values.

## Take it

1. Run `nerd crux add blazer`, and `blazer-compose` for an Android app.
2. Run `blazer init`. It writes `design/values.tokens.json`, your values by name. Then `blazer build` writes the CSS,
   and `blazer build kotlin` the Kotlin.
3. Serve the CSS and `crux/blazer/blazer.js`. `blazer guide set` shows the page, and `blazer guide twins` the Android
   build.
4. Read `crux/blazer/rules.md` before you draw anything. Before you use a component, read its spec:
   `blazer spec NAME`.
5. Run `blazer check baseline`, which counts what is still drawn by hand, and add `blazer check` as a test in
   `nerd.toml`. It fails when there is more. So move one screen at a time, and delete its old CSS with it.

## It isn't for

- **A picture, a game or an instrument's face:** Draw those yourself, and use the components for what is around them.
- **A page of text, such as a post:** It needs type and color, not controls. The values alone will do.
- **A component that only your project needs:** Build it in your project, from your values. If a second project needs
  it, create a task on crux.
- **Speed before anything else:** The whole script is about 270 KB before compression. Where a page uses few
  components, bundle those from their own files.
