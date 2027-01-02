//! Error recovery, limiter eviction, telemetry gating, content negotiation, and static asset tests.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::routing::get;
use axum::Router;
use serde_json::json;

use crate::{build_parts, build_router};
use crate::channel::{ChannelHub, ClientLimiter};

use super::{make_server_state, start_router, EmulatorGuard};

#[tokio::test]
async fn error_recovery_covers_panic_503_and_4xx_while_keeping_html_views() {
    let emu = EmulatorGuard::start("tincan-cargo-errors");
    let (state, products, site) = make_server_state(&emu);
    let state = state.with_create_limiter(Arc::new(ClientLimiter::new(1, 1)));
    let base_router = build_router(state, products, site);

    // Mount synthetic panic and 503 routes inside the same `server::guarded` + `errors::map_errors` wrapper.
    let fault_routes = Router::new()
        .route(
            "/test/panic",
            get(|| async move {
                if true {
                    panic!("synthetic panic for recovery test");
                }
                String::new()
            }),
        )
        .route("/test/unavail", get(|| async { StatusCode::SERVICE_UNAVAILABLE }));
    let router = server::guarded(base_router.merge(fault_routes))
        .layer(axum::middleware::from_fn(crate::errors::map_errors));

    let srv = start_router(router).await;
    let client = reqwest::Client::new();

    // Panic -> 500 Markdown recovery guide (never empty!).
    let panic_resp = client
        .get(format!("{}/test/panic", srv.base))
        .send()
        .await
        .unwrap();
    assert_eq!(panic_resp.status(), 500);
    assert!(panic_resp
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/markdown"));
    let panic_body = panic_resp.text().await.unwrap();
    assert!(panic_body.contains("# 500"));
    assert!(panic_body.contains("backoff"));
    assert!(panic_body.contains("cursor"));
    assert!(panic_body.contains("/feedback"));

    // 503 -> Markdown recovery guide with Retry-After.
    let unavail = client
        .get(format!("{}/test/unavail", srv.base))
        .send()
        .await
        .unwrap();
    assert_eq!(unavail.status(), 503);
    assert!(unavail.headers().get("retry-after").is_some());
    let unavail_body = unavail.text().await.unwrap();
    assert!(unavail_body.contains("Retry-After"));
    assert!(unavail_body.contains("/feedback"));

    // 404 non-HTML -> Markdown recovery guide; 404 HTML -> HTML view.
    let nf_md = client
        .get(format!("{}/does-not-exist", srv.base))
        .send()
        .await
        .unwrap();
    assert_eq!(nf_md.status(), 404);
    assert!(nf_md
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/markdown"));
    let nf_html = client
        .get(format!("{}/does-not-exist", srv.base))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(nf_html.status(), 404);
    assert!(nf_html
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/html"));

    // 429 rate limit -> Markdown recovery guide with Retry-After.
    assert_eq!(
        client
            .post(format!("{}/channels", srv.base))
            .send()
            .await
            .unwrap()
            .status(),
        201
    );
    let limited = client
        .post(format!("{}/channels", srv.base))
        .send()
        .await
        .unwrap();
    assert_eq!(limited.status(), 429);
    assert!(limited.headers().get("retry-after").is_some());
    let limited_body = limited.text().await.unwrap();
    assert!(limited_body.contains("Retry-After"));
    assert!(limited_body.contains("cursor"));
    assert!(limited_body.contains("/feedback"));
}

#[test]
fn limiter_and_hub_evict_idle_entries() {
    let limiter = ClientLimiter::new(600, 1);
    assert!(limiter.check("203.0.113.1").is_none());
    assert_eq!(limiter.bucket_count(), 1);
    limiter.evict_idle(std::time::Instant::now() + Duration::from_secs(10));
    assert_eq!(limiter.bucket_count(), 0);

    let hub = ChannelHub::new();
    hub.notify(&"z".repeat(22));
    assert_eq!(hub.channel_entry_count(), 0);
}

#[test]
fn telemetry_allowed_blocks_channel_pages_and_allows_normal_pages() {
    let fb_uri = "/nerd/feedback".parse().unwrap();
    let ev_uri = "/nerd/event".parse().unwrap();
    assert!(!crate::errors::telemetry_allowed(
        &fb_uri,
        &json!({ "words": "hi", "page": "/c/secret123" })
    ));
    assert!(!crate::errors::telemetry_allowed(
        &ev_uri,
        &json!([{ "name": "a", "page": "/" }, { "name": "b", "page": "/%63/secret" }])
    ));
    assert!(crate::errors::telemetry_allowed(
        &fb_uri,
        &json!({ "words": "hi", "page": "/agent-guide" })
    ));
    assert!(crate::errors::telemetry_allowed(
        &fb_uri,
        &json!({ "words": "hi", "page": "/channel" })
    ));
    assert!(!crate::errors::telemetry_allowed(
        &fb_uri,
        &json!({ "words": "hi", "page": "/C/secret123" })
    ));
    let _ = Request::builder().uri("/").body(Body::empty()).unwrap();
    let _ = (header::ACCEPT, StatusCode::OK);
}


#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn root_and_llms_negotiate_brotli_and_gzip_within_wire_budget() {
    use std::io::Read;

    let emu = EmulatorGuard::start("tincan-cargo-encoding");
    let (state, products, site) = make_server_state(&emu);
    let srv = start_router(build_router(state, products, site)).await;
    let client = reqwest::Client::new();

    let decode_br = |bytes: &[u8]| -> String {
        let mut out = Vec::new();
        brotli::BrotliDecompress(&mut std::io::Cursor::new(bytes), &mut out).unwrap();
        String::from_utf8(out).unwrap()
    };
    let decode_gz = |bytes: &[u8]| -> String {
        let mut out = String::new();
        flate2::read::GzDecoder::new(bytes)
            .read_to_string(&mut out)
            .unwrap();
        out
    };

    let expected_local_md = crate::guides::root_markdown(&srv.base);
    let expected_default_md = crate::guides::root_markdown(crate::errors::DEFAULT_ORIGIN);
    let expected_html = crate::guides::home_html();

    // 1. Default origin (`https://tincan.lab.glazkov.ai`) uses cached best brotli (< 2309 B wire).
    let prod_br = client
        .get(&srv.base)
        .header("x-forwarded-host", "tincan.lab.glazkov.ai")
        .header("x-forwarded-proto", "https")
        .header("accept-encoding", "br, gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(prod_br.status(), 200);
    assert_eq!(prod_br.headers().get("content-encoding").unwrap(), "br");
    assert_eq!(
        prod_br.headers().get("vary").unwrap(),
        "Accept, Accept-Encoding"
    );
    let prod_br_len: usize = prod_br
        .headers()
        .get("content-length")
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let prod_br_body = prod_br.bytes().await.unwrap();
    assert_eq!(prod_br_body.len(), prod_br_len);
    assert!(
        prod_br_body.len() < 1700,
        "expected cached best brotli under 1700 B so headers+body stay well under 2309 B, got {} B",
        prod_br_body.len()
    );
    assert_eq!(decode_br(&prod_br_body), expected_default_md);

    // 2. Local origin Markdown: br, gzip, q-weight preference, q=0 opt-out, HEAD.
    let local_br = client
        .get(&srv.base)
        .header("accept-encoding", "br, gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(local_br.status(), 200);
    assert_eq!(local_br.headers().get("content-encoding").unwrap(), "br");
    assert_eq!(
        local_br.headers().get("vary").unwrap(),
        "Accept, Accept-Encoding"
    );
    let local_br_body = local_br.bytes().await.unwrap();
    assert!(local_br_body.len() < expected_local_md.len());
    assert_eq!(decode_br(&local_br_body), expected_local_md);

    let local_gz = client
        .get(&srv.base)
        .header("accept-encoding", "gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(local_gz.headers().get("content-encoding").unwrap(), "gzip");
    assert_eq!(decode_gz(&local_gz.bytes().await.unwrap()), expected_local_md);

    let prefer_gz = client
        .get(&srv.base)
        .header("accept-encoding", "br;q=0.5, gzip;q=1.0")
        .send()
        .await
        .unwrap();
    assert_eq!(prefer_gz.headers().get("content-encoding").unwrap(), "gzip");
    assert_eq!(decode_gz(&prefer_gz.bytes().await.unwrap()), expected_local_md);

    let reject_all = client
        .get(&srv.base)
        .header("accept-encoding", "br;q=0, gzip;q=0")
        .send()
        .await
        .unwrap();
    assert!(reject_all.headers().get("content-encoding").is_none());
    assert_eq!(reject_all.text().await.unwrap(), expected_local_md);

    let head_br = client
        .head(&srv.base)
        .header("accept-encoding", "br, gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(head_br.status(), 200);
    assert_eq!(head_br.headers().get("content-encoding").unwrap(), "br");
    assert_eq!(
        head_br
            .headers()
            .get("content-length")
            .unwrap()
            .to_str()
            .unwrap()
            .parse::<usize>()
            .unwrap(),
        local_br_body.len()
    );
    assert!(head_br.bytes().await.unwrap().is_empty());

    // 3. Root HTML negotiates brotli and gzip with Vary: Accept, Accept-Encoding.
    let html_br = client
        .get(&srv.base)
        .header("accept", "text/html,application/xhtml+xml")
        .header("accept-encoding", "br, gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(html_br.status(), 200);
    assert!(html_br
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/html"));
    assert_eq!(html_br.headers().get("content-encoding").unwrap(), "br");
    assert_eq!(
        html_br.headers().get("vary").unwrap(),
        "Accept, Accept-Encoding"
    );
    let html_br_body = html_br.bytes().await.unwrap();
    assert!(html_br_body.len() < expected_html.len());
    assert_eq!(decode_br(&html_br_body), expected_html);

    let html_gz = client
        .get(&srv.base)
        .header("accept", "text/html")
        .header("accept-encoding", "br;q=0, gzip;q=0.8")
        .send()
        .await
        .unwrap();
    assert_eq!(html_gz.headers().get("content-encoding").unwrap(), "gzip");
    assert_eq!(decode_gz(&html_gz.bytes().await.unwrap()), expected_html);

    // 4. /llms.txt negotiates encoding and sets Vary: Accept-Encoding.
    let llms_br = client
        .get(format!("{}/llms.txt", srv.base))
        .header("accept-encoding", "br, gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(llms_br.status(), 200);
    assert_eq!(llms_br.headers().get("content-encoding").unwrap(), "br");
    assert_eq!(llms_br.headers().get("vary").unwrap(), "Accept-Encoding");
    assert_eq!(decode_br(&llms_br.bytes().await.unwrap()), expected_local_md);
}


#[tokio::test]
async fn static_assets_load_from_disk_with_exact_headers_and_compression() {
    use std::io::Read;

    let (_, _, site, _) = build_parts().expect("build_parts");
    let srv = start_router(
        server::router(site).layer(axum::middleware::from_fn(crate::script::stamp_version)),
    )
    .await;
    let client = reqwest::Client::new();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));

    for (route, expected_type, rel_path, compressible) in [
        (
            "/values.css",
            "text/css; charset=utf-8",
            "design/values.css",
            true,
        ),
        ("/app.css", "text/css; charset=utf-8", "web/app.css", true),
        (
            "/blazer.js",
            "text/javascript; charset=utf-8",
            "crux/blazer/blazer.js",
            true,
        ),
        (
            "/channel.js",
            "text/javascript; charset=utf-8",
            "web/channel.js",
            true,
        ),
        ("/favicon.svg", "image/svg+xml", "web/favicon.svg", true),
        ("/favicon.ico", "image/x-icon", "web/favicon.ico", false),
    ] {
        let disk = std::fs::read(root.join(rel_path)).expect("read asset from disk");
        let url = format!("{}{route}", srv.base);

        // Identity response matches disk bytes and keeps exact headers.
        let raw = client.get(&url).send().await.unwrap();
        assert_eq!(raw.status(), 200, "{route}");
        assert_eq!(raw.headers().get("content-type").unwrap(), expected_type);
        assert_eq!(raw.headers().get("x-content-type-options").unwrap(), "nosniff");
        assert_eq!(
            raw.headers().get("cache-control").unwrap(),
            "public, max-age=300"
        );
        if compressible {
            assert_eq!(raw.headers().get("vary").unwrap(), "Accept-Encoding");
        } else {
            assert!(raw.headers().get("vary").is_none(), "{route} vary");
            assert_eq!(raw.headers().get("accept-ranges").unwrap(), "bytes");
        }
        assert!(raw.headers().get("content-encoding").is_none());
        assert!(raw.headers().get("x-tincan-script-version").is_some());
        let raw_etag = raw.headers().get("etag").unwrap().to_str().unwrap().to_string();
        assert_eq!(raw.bytes().await.unwrap().as_ref(), disk.as_slice());

        if !compressible {
            let br = client
                .get(&url)
                .header("accept-encoding", "br")
                .send()
                .await
                .unwrap();
            assert_eq!(br.status(), 200, "{route} br stays identity");
            assert!(br.headers().get("content-encoding").is_none());
            assert_eq!(br.bytes().await.unwrap().as_ref(), disk.as_slice());

            let reval = client
                .get(&url)
                .header("if-none-match", &raw_etag)
                .send()
                .await
                .unwrap();
            assert_eq!(reval.status(), 304, "{route} 304");
            continue;
        }

        // Brotli response decompresses to disk bytes and supports 304 ETag revalidation.
        let br = client
            .get(&url)
            .header("accept-encoding", "br")
            .send()
            .await
            .unwrap();
        assert_eq!(br.status(), 200, "{route} br");
        assert_eq!(br.headers().get("content-encoding").unwrap(), "br");
        assert_eq!(br.headers().get("vary").unwrap(), "Accept-Encoding");
        let br_etag = br.headers().get("etag").unwrap().to_str().unwrap().to_string();
        assert!(br_etag.ends_with("-br\""), "{route} etag {br_etag}");
        assert_ne!(br_etag, raw_etag);
        let br_bytes = br.bytes().await.unwrap();
        assert!(br_bytes.len() < disk.len(), "{route} br should shrink body");
        let mut br_out = Vec::new();
        brotli::Decompressor::new(br_bytes.as_ref(), 4096)
            .read_to_end(&mut br_out)
            .unwrap();
        assert_eq!(br_out, disk, "{route} br roundtrip");

        let reval = client
            .get(&url)
            .header("accept-encoding", "br")
            .header("if-none-match", &br_etag)
            .send()
            .await
            .unwrap();
        assert_eq!(reval.status(), 304, "{route} br 304");

        // Gzip response decompresses to disk bytes.
        let gz = client
            .get(&url)
            .header("accept-encoding", "gzip")
            .send()
            .await
            .unwrap();
        assert_eq!(gz.status(), 200, "{route} gzip");
        assert_eq!(gz.headers().get("content-encoding").unwrap(), "gzip");
        let gz_etag = gz.headers().get("etag").unwrap().to_str().unwrap().to_string();
        assert!(gz_etag.ends_with("-gz\""), "{route} etag {gz_etag}");
        let gz_bytes = gz.bytes().await.unwrap();
        assert!(gz_bytes.len() < disk.len(), "{route} gzip should shrink body");
        let mut gz_out = Vec::new();
        flate2::read::GzDecoder::new(gz_bytes.as_ref())
            .read_to_end(&mut gz_out)
            .unwrap();
        assert_eq!(gz_out, disk, "{route} gzip roundtrip");
    }
}

#[test]
fn static_assets_fail_loudly_when_missing_on_disk() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let tmp = std::env::temp_dir().join(format!(
        "tincan-missing-assets-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    // All three HTML shells link both favicon formats.
    for (name, html) in [
        ("home", crate::guides::home_html()),
        (
            "channel",
            crate::guides::channel_placeholder_html("test-channel-id"),
        ),
        (
            "error",
            crate::guides::error_html(404, "Page not found", "Missing."),
        ),
    ] {
        assert!(
            html.contains(r#"<link rel="icon" href="/favicon.ico" sizes="16x16 32x32">"#),
            "{name} missing favicon.ico link"
        );
        assert!(
            html.contains(r#"<link rel="icon" href="/favicon.svg" type="image/svg+xml">"#),
            "{name} missing favicon.svg link"
        );
    }

    // Missing all six assets reports every missing path.
    let err = crate::load_static_assets(&tmp).expect_err("empty dir must fail");
    for rel in [
        "design/values.css",
        "web/app.css",
        "crux/blazer/blazer.js",
        "web/channel.js",
        "web/favicon.svg",
        "web/favicon.ico",
    ] {
        assert!(err.contains(rel), "error missing {rel}: {err}");
    }

    // Missing only web/channel.js reports only web/channel.js and fails build_parts_at loudly.
    for rel in [
        "releases/home.json",
        "design/values.css",
        "web/app.css",
        "crux/blazer/blazer.js",
        "web/favicon.svg",
        "web/favicon.ico",
    ] {
        let dest = tmp.join(rel);
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::copy(root.join(rel), dest).unwrap();
    }
    let partial_err = match crate::build_parts_at(&tmp) {
        Ok(_) => panic!("missing channel.js must fail"),
        Err(err) => err,
    };
    assert!(partial_err.contains("web/channel.js"), "{partial_err}");
    for present in [
        "design/values.css",
        "web/app.css",
        "crux/blazer/blazer.js",
        "web/favicon.svg",
        "web/favicon.ico",
    ] {
        assert!(
            !partial_err.contains(present),
            "unexpected {present} in {partial_err}"
        );
    }

    // Replacing web/channel.js on disk changes the loaded bytes, confirming no compile-time embedding.
    let sentinel = b"// disk sentinel";
    std::fs::write(tmp.join("web/channel.js"), sentinel).unwrap();
    let (_, _, site, _) = crate::build_parts_at(&tmp).expect("build_parts_at with sentinel");
    let loaded = site
        .table()
        .entries
        .get("/channel.js")
        .expect("/channel.js entry")
        .bytes()
        .expect("eagerly loaded bytes")
        .clone();
    assert_eq!(loaded.as_ref(), sentinel);

    let _ = std::fs::remove_dir_all(&tmp);
}
