//! The project's server: its pages, served from memory by crux's part `server`, with nerd's feedback widget
//! (`widget`) in its table; its products, as `products.json` lists them (`product`); what people do on its pages,
//! counted as `usage.json` lists it (`usage`); what's new in it for the people who use it, as `releases/` tells it
//! (`releases`); each load of its pages measured (`load`); the paths its pages send their telemetry to, and each line
//! of it told apart by product (`telemetry`); and its single-home store accessors (`store`). It listens on the port in
//! `PORT`.

use std::sync::Arc;

use server::{Bytes, File, Router, Site, Table};

mod store;
mod uploads;

const HTML: &str = "text/html; charset=utf-8";

/// What the project's pages count: `crux/usage/GUIDE.md` says how to add to it. A list that is wrong stops the server as
/// it starts, saying what is wrong.
const USAGE: &str = include_str!("../usage.json");

/// The project's products, as the people who use them name them, each with its release log in `releases/ID.json`. There
/// is one so far, the home page, its log on and empty: its What's new is hidden until the log has a release. Once the page
/// has its real name, give the product that `name`; and, before its first release, its own `id` in place of `home`: in the
/// list, in the log's file name, in the page's script below and in `app()`. A page that is a product of its own is added
/// to the list as it is built, and each line the server prints then says which of them it is about.
///
/// `crux/product/GUIDE.md` says how to write the list, and how each piece attaches to it. `crux/releases/GUIDE.md` says how
/// to write a log, and, once the project is live, "Write it daily", the trigger by which a robot writes a release of what
/// went live since the last. A list or a log that is wrong stops the server as it starts, saying what is wrong.
const PRODUCTS: &str = include_str!("../products.json");

/// The repository's name, which no release log may have in it: put this project's here.
const REPOSITORY: &str = "app";

/// The home page. The widget is loaded first in its `<head>`, so that it hears the console from the start, and
/// opened from the page's own Feedback; the script after it counts what `usage.json` lists; What's new is shown by the part
/// `releases` once the page has loaded, where its log has a release; each load of it is measured by the script `load::tag`
/// puts at the end of its `<head>`, its view `home` (`home()`).
const HOME: &str = r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<script src="/nerd-feedback.js"></script>
<script src="/nerd-usage.js"></script>
<title>Hello</title>
</head>
<body>
<h1>Hello</h1>
<p>A new product, served by crux.</p>
<footer>
<a href="" id="feedback">Feedback</a>
<button id="whats-new" hidden>What's new</button>
</footer>
<script>
document.getElementById("feedback").addEventListener("click", (e) => {
  e.preventDefault();
  nerdFeedback.open();
});
nerdFeedback.shortcut("Alt+Shift+F");
addEventListener("load", () => import("/nerd-releases.js").then(() =>
  nerdReleases.button("home", document.querySelector("#whats-new")), () => {}));
</script>
</body>
</html>
"##;

const NOT_FOUND: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Not here</title>
</head>
<body>
<h1>Not here</h1>
<p><a href="/">Home</a></p>
</body>
</html>
"#;

/// The home page, its load measured.
fn home() -> String {
    HOME.replacen("</head>", &format!("{}</head>", load::tag("home")), 1)
}

/// The server, with every file that it serves; or all that is wrong with the list of products, what is counted or a
/// release log.
fn app() -> Result<Router, String> {
    let products = product::read(PRODUCTS)?;
    let usage = usage::of(USAGE, &products.ids(), |page| products.of(page))?;
    let releases = releases::of(REPOSITORY, PRODUCTS, "releases")
        .public(&["home"])
        .serve()?;
    let mut files = vec![
        File::new("/", HTML, home().into()),
        widget::file(),
        usage.file(),
    ];
    files.extend(releases.files);
    let not_found = File::new("", HTML, Bytes::from_static(NOT_FOUND.as_bytes()));
    let site = Arc::new(Site::new(Table::build(files, not_found)));
    // The layer goes around every route there is, so keep it last.
    Ok(server::router(site)
        .merge(telemetry::routes())
        .layer(telemetry::product(move |page| products.of(page))))
}

#[tokio::main]
async fn main() {
    let _ = store::PASSES_COLLECTION;
    let ran = match app() {
        Ok(app) => server::serve(app).await,
        Err(wrong) => Err(wrong),
    };
    if let Err(err) = ran {
        eprintln!("{err}");
        std::process::exit(1);
    }
}
