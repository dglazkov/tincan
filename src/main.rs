//! Tin Can's server: its self-describing Markdown guides, single-home Firestore channel store,
//! messaging API with bounded cursor waits and live `Here now` presence, guarded feedback pipe,
//! Markdown error recovery, and crux's product kit (`widget`, `usage`, `releases`, `load`,
//! `product`, `telemetry`). It listens on the port in `PORT`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::routing::{any, get, post};
use server::{Bytes, Router, Site, Table};

mod channel;
mod errors;
mod files;
mod guides;
mod script;
mod store;
mod uploads;

use crate::channel::AppState;
use crate::store::Store;
use crate::uploads::{Uploads, CHANNEL_BLOB_PREFIX};

const HTML: &str = "text/html; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";
const JS: &str = "text/javascript; charset=utf-8";
const SVG: &str = "image/svg+xml";
const ICO: &str = "image/x-icon";

const STATIC_ASSETS: &[(&str, &str, &str)] = &[
    ("/values.css", CSS, "design/values.css"),
    ("/app.css", CSS, "web/app.css"),
    ("/blazer.js", JS, "crux/blazer/blazer.js"),
    ("/channel.js", JS, "web/channel.js"),
    ("/favicon.svg", SVG, "web/favicon.svg"),
    ("/favicon.ico", ICO, "web/favicon.ico"),
];

/// Reads static browser assets from disk under `root`, reporting every missing or unreadable file.
pub(crate) fn load_static_assets(root: &Path) -> Result<Vec<server::File>, String> {
    let mut files = Vec::with_capacity(STATIC_ASSETS.len());
    let mut wrong = Vec::new();
    for &(route, content_type, rel_path) in STATIC_ASSETS {
        let path = root.join(rel_path);
        match std::fs::read(&path) {
            Ok(bytes) => files.push(server::File::new(route, content_type, Bytes::from(bytes))),
            Err(err) => wrong.push(format!("{rel_path}: {err}")),
        }
    }
    if !wrong.is_empty() {
        return Err(format!(
            "the static web assets are missing or unreadable:\n- {}",
            wrong.join("\n- ")
        ));
    }
    Ok(files)
}

/// What the project's pages count: `crux/usage/GUIDE.md` says how to add to it. A list that is wrong stops the server as
/// it starts, saying what is wrong.
const USAGE: &str = include_str!("../usage.json");

/// The project's products, as the people who use them name them, each with its release log in `releases/ID.json`.
const PRODUCTS: &str = include_str!("../products.json");

/// The repository's name, which no release log may have in it.
const REPOSITORY: &str = "tincan";

/// Interval between background sweeps of expired channels, sandbox passes, and idle waiters.
const BACKGROUND_SWEEP_INTERVAL: Duration = Duration::from_secs(10 * 60);

/// Builds the full Tin Can router around `state`, `products`, and static `site` assets.
pub(crate) fn build_router(
    state: AppState,
    products: Arc<product::Products>,
    site: Arc<Site>,
) -> Router {
    let feedback_router = state.feedback_router.clone();
    let api_router = Router::new()
        .route("/", get(channel::root_handler))
        .route("/llms.txt", get(channel::llms_txt_handler))
        .route("/tincan.sh", get(script::script_handler))
        .route("/tincan.sh/changelog", get(script::changelog_handler))
        .route("/channels", post(channel::create_channel_handler))
        .route("/feedback", post(channel::feedback_handler))
        .route("/c/{id}", get(channel::get_channel_handler))
        .route("/c/{id}/guide.md", get(channel::get_channel_guide_handler))
        .route("/c/{id}/join", post(channel::post_join_handler))
        .route("/c/{id}/leave", post(channel::post_leave_handler))
        .route(
            "/c/{id}/messages",
            get(channel::get_messages_handler).post(channel::post_message_handler),
        )
        .route("/c/{id}/files", post(files::upload_file_handler))
        .route("/c/{id}/files/{file_id}", get(files::download_file_handler))
        .route(
            "/c/{id}/files/{file_id}/preview",
            post(files::preview_file_handler),
        )
        .route("/v/{pass}", any(files::sandbox_proxy))
        .route("/v/{pass}/", any(files::sandbox_proxy))
        .route("/v/{pass}/{*file}", any(files::sandbox_proxy))
        .with_state(state);

    let products_outer = products.clone();
    let inner = server::router(site)
        .merge(api_router)
        .merge(feedback_router)
        .layer(telemetry::product(move |page| products_outer.of(page)));

    // Keep `server::guarded` inside `errors::map_errors` and `script::stamp_version` so panics
    // still report via `telemetry::panics()`, return a recovery guide, and carry the script version.
    server::guarded(inner)
        .layer(axum::middleware::from_fn(errors::map_errors))
        .layer(axum::middleware::from_fn(script::stamp_version))
}

/// Loads static kit assets and constructs the guarded telemetry router and `Site`.
pub(crate) fn build_parts() -> Result<(Arc<product::Products>, Router, Arc<Site>, Bytes), String> {
    build_parts_at(Path::new("."))
}

/// Loads static kit assets relative to `root` and constructs the guarded telemetry router and `Site`.
pub(crate) fn build_parts_at(
    root: &Path,
) -> Result<(Arc<product::Products>, Router, Arc<Site>, Bytes), String> {
    let products = Arc::new(product::read(PRODUCTS)?);
    let usage = usage::of(USAGE, &products.ids(), {
        let p = products.clone();
        move |page| p.of(page)
    })?;
    let releases = releases::of(REPOSITORY, PRODUCTS, root.join("releases"))
        .public(&["home"])
        .serve()?;
    let static_assets = load_static_assets(root)?;
    let mut files = vec![widget::file(), usage.file()];
    files.extend(static_assets);
    files.extend(releases.files);
    let not_found_html = guides::error_html(
        404,
        "Page not found",
        "This page does not exist. Create a channel from Tin Can's home page.",
    );
    let not_found = server::File::new("", HTML, Bytes::from(not_found_html));
    let site = Arc::new(Site::new(Table::build(files, not_found)));
    let home_html = Bytes::from(guides::home_html());
    let feedback_router = telemetry::routes_with_check(errors::telemetry_allowed).layer(
        telemetry::product({
            let p = products.clone();
            move |page| p.of(page)
        }),
    );
    Ok((products, feedback_router, site, home_html))
}

fn spawn_sweeper(state: AppState) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(BACKGROUND_SWEEP_INTERVAL);
        ticker.tick().await;
        loop {
            ticker.tick().await;
            state.sweep_once().await;
        }
    });
}

/// The server, with every route and asset that it serves; or all that is wrong with its config.
fn app() -> Result<(Router, AppState), String> {
    let (products, feedback_router, site, home_html) = build_parts()?;
    let store = Store::from_env()?;
    let uploads = Uploads::from_env()?;
    let (sandbox_host, sandbox) =
        store.sandbox_router_from_env(&uploads, CHANNEL_BLOB_PREFIX)?;
    let state = AppState::new(
        store,
        uploads,
        sandbox_host,
        sandbox,
        feedback_router,
        home_html,
    );
    let router = build_router(state.clone(), products, site);
    Ok((router, state))
}

#[tokio::main]
async fn main() {
    let ran = match app() {
        Ok((router, state)) => {
            spawn_sweeper(state);
            server::serve(router).await
        }
        Err(wrong) => Err(wrong),
    };
    if let Err(err) = ran {
        eprintln!("{err}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests;
