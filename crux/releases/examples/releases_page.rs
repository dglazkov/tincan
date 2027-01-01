//! A server with release logs, as a project would write one: by the part `server`, on the port in `PORT`. Its list is
//! `examples/products.json` and its logs are in `examples/releases`:
//!
//! - **Dusk**, at `/dusk/`, which anyone can open, with a log.
//! - **Private page**, at `/desk/`, which asks for sign-in, with a log. The sign-in is a stand-in: `/signin` signs in
//!   whoever asks, with a cookie, and `/signout` out again.
//! - **Dawn**, at `/dawn/`, whose log is off, and **Jam**, at `/jam/`, which has none yet.
//! - Dusk once more, at `/own/`, drawing its notes itself.
//!
//! Each page shows its notes as `GUIDE.md` says, by its own lines: [`LINE`], and [`OWN`] at `/own/`.
//!
//! `cargo run -p releases --example releases_page`, and it says where it listens.

use std::path::Path;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{Response, StatusCode};
use axum::middleware::{from_fn_with_state, Next};
use server::{header, Bytes, File, Router, Site, Table};

/// The project's list of products.
pub const PRODUCTS: &str = include_str!("products.json");

/// Who the server's code serves each log to.
pub const PUBLIC: &[&str] = &["dusk"];
pub const PRIVATE: &[&str] = &["desk"];

const HTML: &str = "text/html; charset=utf-8";

/// The guide's one line, with Dusk's ID: a button for the page's notes, which opens the plain card.
pub const LINE: &str = r##"<button id="whats-new" hidden>What's new</button>
<script>
  addEventListener("load", () => import("/nerd-releases.js").then(() =>
    nerdReleases.button("dusk", document.querySelector("#whats-new")), () => {}));
</script>"##;

/// The guide's script for a page that draws the notes itself, in its own Help.
pub const OWN: &str = r##"const { nerdReleases } = window;
const [help, dot, notes] = ["#help", "#dot", "#notes"].map((q) => document.querySelector(q));
const h = (tag, ...inside) => {
  const e = document.createElement(tag);
  e.append(...inside);
  return e;
};

dot.hidden = !(await nerdReleases.isNew("dusk"));
help.addEventListener("click", async () => {
  const log = await nerdReleases.get("dusk");
  if (!log) return;                                              // it can't be read now
  notes.replaceChildren();
  for (const { date, features, also, fixes, fixesAsked } of log.releases) {
    notes.append(h("h2", date));
    for (const feature of features) {
      notes.append(h("h3", feature.title), h("p", ...nerdReleases.words(feature.words)));
      if (feature.asked) notes.append(h("p", "You asked for this"));
      if (!feature.clip) continue;
      const [video, button] = [h("video"), h("button")];
      nerdReleases.clip(feature, video, button);
      notes.append(video, button);
    }
    for (const line of also) notes.append(h("p", ...nerdReleases.words(line)));
    fixes.forEach((line, at) =>
      notes.append(h("p", ...nerdReleases.words(line), fixesAsked[at] ? " You asked for this" : "")));
  }
  await nerdReleases.opened("dusk");
  dot.hidden = true;
});"##;

/// The stand-in for a session: a real one is a secret that the server checks.
const SIGNED_IN: &str = "stand-in=signed-in";

/// A page with the guide's line, for the product `id`.
fn tied(id: &str, name: &str, body: &str) -> File {
    let line = LINE.replace("\"dusk\"", &format!("\"{id}\""));
    page(&format!("/{id}/"), name, &format!("{line}{body}"))
}

fn page(path: &str, name: &str, body: &str) -> File {
    let page = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" \
         content=\"width=device-width, initial-scale=1\"><link rel=\"icon\" href=\"data:,\"><title>{name}</title></head>\
         <body><h1>{name}</h1>{body}</body></html>"
    );
    File::new(path, HTML, page.into())
}

/// An answer that is no file, kept nowhere.
fn told(status: StatusCode, header: Option<(header::HeaderName, String)>) -> Response<Body> {
    let answer = Response::builder()
        .status(status)
        .header(header::CACHE_CONTROL, "private, no-store");
    let answer = header
        .into_iter()
        .fold(answer, |answer, (name, value)| answer.header(name, value));
    answer.body(Body::empty()).unwrap()
}

/// What is behind the sign-in, answered here before the table is asked: the private logs. All else goes on.
async fn behind_sign_in(
    State(private): State<Arc<releases::Private>>,
    request: Request,
    next: Next,
) -> Response<Body> {
    let path = request.uri().path();
    if let Some(signs) = path.strip_prefix("/sign") {
        let age = if signs == "in" { 3600 } else { 0 };
        let cookie = format!("{SIGNED_IN}; Path=/; HttpOnly; SameSite=Lax; Max-Age={age}");
        let mut answer = told(StatusCode::SEE_OTHER, Some((header::SET_COOKIE, cookie)));
        let to = header::HeaderValue::from_static("/desk/");
        answer.headers_mut().insert(header::LOCATION, to);
        return answer;
    }
    if !private.serves(path) {
        return next.run(request).await;
    }
    let cookies = request.headers().get(header::COOKIE);
    let cookies = cookies.and_then(|cookies| cookies.to_str().ok());
    let mut cookies = cookies.unwrap_or_default().split("; ");
    if !cookies.any(|cookie| cookie == SIGNED_IN) {
        return told(StatusCode::UNAUTHORIZED, None);
    }
    let (asked, _) = request.into_parts();
    private.answer(asked.method, asked.uri, asked.headers).await
}

/// The server, with this list and these logs, or why it doesn't start.
pub fn app(products: &str, folder: &Path) -> Result<Router, String> {
    let served = releases::of("things", products, folder)
        .public(PUBLIC)
        .private(PRIVATE)
        .serve()?;
    let signs = "<p><a href=\"/signin\">Sign in</a> <a href=\"/signout\">Sign out</a></p>";
    let own = "<button id=\"help\">Help<i id=\"dot\" hidden> (new)</i></button><div id=\"notes\"></div><script>\
               addEventListener(\"load\", () => import(\"/nerd-releases.js\").then(() => import(\"/own.js\"), () => {}))\
               </script>";
    let mut files = vec![
        tied("dusk", "Dusk", ""),
        tied("desk", "Private page", signs),
        tied("dawn", "Dawn", ""),
        tied("jam", "Jam", ""),
        page("/own/", "Dusk, in its own look", own),
        File::new("/own.js", releases::CONTENT_TYPE, OWN.into()),
    ];
    files.extend(served.files);
    let not_found = File::new("", "text/plain", Bytes::from_static(b"not here"));
    let site = Arc::new(Site::new(Table::build(files, not_found)));
    let private = Arc::new(served.private);
    Ok(server::router(site).layer(from_fn_with_state(private, behind_sign_in)))
}

#[tokio::main]
async fn main() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/releases");
    let ran = match app(PRODUCTS, &folder) {
        Ok(app) => server::serve(app).await,
        Err(wrong) => Err(wrong),
    };
    if let Err(err) = ran {
        eprintln!("{err}");
        std::process::exit(1);
    }
}
