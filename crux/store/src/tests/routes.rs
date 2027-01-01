//! Axum Host verification, sandbox pass generation, and sandbox router tests.

use std::sync::Arc;
use std::time::UNIX_EPOCH;

use serde_json::json;
use tokio::net::TcpListener;

use crate::{rfc3339_utc, Firestore, Storage, TokenSource};

use super::fault_server::FaultServer;

#[test]
fn host_matches_rejects_duplicate_or_comma_headers() {
    use axum::http::{header, HeaderMap, HeaderValue};

    let mut dup_xfh = HeaderMap::new();
    dup_xfh.append(
        "x-forwarded-host",
        HeaderValue::from_static("app-content.web.app"),
    );
    dup_xfh.append("x-forwarded-host", HeaderValue::from_static("app.web.app"));
    assert!(!crate::routes::host_matches(
        &dup_xfh,
        "app-content.web.app"
    ));

    let mut dup_host = HeaderMap::new();
    dup_host.append(
        header::HOST,
        HeaderValue::from_static("app-content.web.app"),
    );
    dup_host.append(header::HOST, HeaderValue::from_static("app.web.app"));
    assert!(!crate::routes::host_matches(
        &dup_host,
        "app-content.web.app"
    ));

    let mut comma_host = HeaderMap::new();
    comma_host.insert(
        header::HOST,
        HeaderValue::from_static("app-content.web.app, app.web.app"),
    );
    assert!(!crate::routes::host_matches(
        &comma_host,
        "app-content.web.app"
    ));

    // Untrusted X-Forwarded-Host is ignored by default even when it matches expected_host.
    let mut single_xfh = HeaderMap::new();
    single_xfh.insert(
        "x-forwarded-host",
        HeaderValue::from_static("app-content.web.app"),
    );
    assert!(!crate::routes::host_matches(
        &single_xfh,
        "app-content.web.app"
    ));

    let mut forged_over_service_host = HeaderMap::new();
    forged_over_service_host.insert(header::HOST, HeaderValue::from_static("service.run.app"));
    forged_over_service_host.insert(
        "x-forwarded-host",
        HeaderValue::from_static("app-content.web.app"),
    );
    assert!(!crate::routes::host_matches(
        &forged_over_service_host,
        "app-content.web.app"
    ));

    let mut direct_host = HeaderMap::new();
    direct_host.insert(
        header::HOST,
        HeaderValue::from_static("app-content.web.app"),
    );
    assert!(crate::routes::host_matches(
        &direct_host,
        "app-content.web.app"
    ));
}

#[test]
fn host_matches_with_trust_enforces_proxy_secret_and_upstream_hosts() {
    use crate::routes::{host_matches_with_trust, ForwardedHostTrust};
    use axum::http::{header, HeaderMap, HeaderValue};

    let secret_trust = ForwardedHostTrust::ProxySecret {
        header: "x-sandbox-proxy-secret".to_string(),
        secret: "test-proxy-secret".to_string(),
        upstream_hosts: vec!["service.run.app".to_string()],
    };

    let mut valid_secret_req = HeaderMap::new();
    valid_secret_req.insert(header::HOST, HeaderValue::from_static("service.run.app"));
    valid_secret_req.insert(
        "x-forwarded-host",
        HeaderValue::from_static("app-content.web.app"),
    );
    valid_secret_req.insert(
        "x-sandbox-proxy-secret",
        HeaderValue::from_static("test-proxy-secret"),
    );
    assert!(host_matches_with_trust(
        &valid_secret_req,
        "app-content.web.app",
        &secret_trust
    ));

    let mut wrong_secret_req = valid_secret_req.clone();
    wrong_secret_req.insert(
        "x-sandbox-proxy-secret",
        HeaderValue::from_static("wrong-secret"),
    );
    assert!(!host_matches_with_trust(
        &wrong_secret_req,
        "app-content.web.app",
        &secret_trust
    ));

    let mut dup_secret_req = valid_secret_req.clone();
    dup_secret_req.append(
        "x-sandbox-proxy-secret",
        HeaderValue::from_static("test-proxy-secret"),
    );
    assert!(!host_matches_with_trust(
        &dup_secret_req,
        "app-content.web.app",
        &secret_trust
    ));

    let mut untrusted_host_with_secret = valid_secret_req.clone();
    untrusted_host_with_secret.insert(header::HOST, HeaderValue::from_static("app.web.app"));
    assert!(!host_matches_with_trust(
        &untrusted_host_with_secret,
        "app-content.web.app",
        &secret_trust
    ));

    // Empty secret always fails closed.
    let empty_secret_trust = ForwardedHostTrust::ProxySecret {
        header: "x-sandbox-proxy-secret".to_string(),
        secret: String::new(),
        upstream_hosts: vec![],
    };
    assert!(!host_matches_with_trust(
        &valid_secret_req,
        "app-content.web.app",
        &empty_secret_trust
    ));

    let upstream_trust =
        ForwardedHostTrust::TrustedUpstreamHosts(vec!["service.run.app".to_string()]);
    let mut rewrite_req = HeaderMap::new();
    rewrite_req.insert(header::HOST, HeaderValue::from_static("service.run.app"));
    rewrite_req.insert(
        "x-forwarded-host",
        HeaderValue::from_static("app-content.web.app"),
    );
    assert!(host_matches_with_trust(
        &rewrite_req,
        "app-content.web.app",
        &upstream_trust
    ));

    let mut bad_upstream_req = rewrite_req.clone();
    bad_upstream_req.insert(header::HOST, HeaderValue::from_static("app.web.app"));
    assert!(!host_matches_with_trust(
        &bad_upstream_req,
        "app-content.web.app",
        &upstream_trust
    ));

    // Duplicate/comma X-Forwarded-Host remains rejected under explicit proxy trust.
    let mut dup_xfh = rewrite_req.clone();
    dup_xfh.append("x-forwarded-host", HeaderValue::from_static("app.web.app"));
    assert!(!host_matches_with_trust(
        &dup_xfh,
        "app-content.web.app",
        &upstream_trust
    ));

    let mut comma_xfh = rewrite_req;
    comma_xfh.insert(
        "x-forwarded-host",
        HeaderValue::from_static("evil.example, app-content.web.app"),
    );
    assert!(!host_matches_with_trust(
        &comma_xfh,
        "app-content.web.app",
        &upstream_trust
    ));

    // Empty TrustedUpstreamHosts always fails closed.
    assert!(!host_matches_with_trust(
        &bad_upstream_req,
        "app-content.web.app",
        &ForwardedHostTrust::TrustedUpstreamHosts(vec![])
    ));
}

#[test]
fn new_sandbox_pass_names_differ_and_are_unguessable() {
    let names: std::collections::HashSet<String> = (0..64)
        .map(|_| crate::new_sandbox_pass_name().unwrap())
        .collect();
    assert_eq!(names.len(), 64, "each name is its own: {names:?}");
    for name in &names {
        assert_eq!(name.len(), 22, "128 bits in base64url: {name}");
        assert!(
            name.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
            "{name}"
        );
    }
    // No place in a name but the last, which holds two bits, is the same in all 64.
    for at in 0..21 {
        let there: std::collections::HashSet<u8> =
            names.iter().map(|name| name.as_bytes()[at]).collect();
        assert!(there.len() > 8, "place {at} holds {there:?}");
    }
}

#[tokio::test]
async fn sandbox_router_serves_head_via_metadata_and_range_without_full_download() {
    let payload = b"<!doctype html><html><body>0123456789abcdef</body></html>".to_vec();
    let sha256 = Storage::sha256_hex(&payload);
    let object = format!("blobs/{sha256}");
    let pass_id = "abcdefghijklmnopqrstuv";
    let now_secs = UNIX_EPOCH
        .elapsed()
        .expect("system clock after epoch")
        .as_secs();
    let created_at = rfc3339_utc(now_secs);
    let expires_at = rfc3339_utc(now_secs + 3600);

    let srv = FaultServer::start().await;
    srv.put_object(&object, "text/html; charset=utf-8", payload.clone());
    srv.put_doc(
        &format!("sandbox_passes/{pass_id}"),
        json!({
            "createdAt": created_at,
            "expiresAt": expires_at,
            "files": { "index.html": sha256 }
        }),
    );

    let fs = Arc::new(
        Firestore::google("test-proj", TokenSource::Given("t".into()))
            .with_base_url(format!("{}/v1/", srv.base_url())),
    );
    let storage = Arc::new(
        Storage::emulator("127.0.0.1:1", "test-bucket")
            .with_base_url(srv.base_url())
            .with_auth(TokenSource::Owner),
    );
    let app = crate::sandbox_router(crate::SandboxConfig::for_project(
        "test-proj",
        vec![],
        fs,
        storage,
    ));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let app_addr = listener.local_addr().unwrap();
    let app_task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let url = format!("http://{app_addr}/v/{pass_id}/index.html");
    let sandbox_host = "test-proj-content.web.app";

    // 1. HEAD without Range uses metadata only, never alt=media.
    let head_resp = client
        .head(&url)
        .header("Host", sandbox_host)
        .send()
        .await
        .unwrap();
    assert_eq!(head_resp.status(), 200);
    assert_eq!(
        head_resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok()),
        Some(payload.len().to_string().as_str())
    );
    assert!(head_resp.bytes().await.unwrap().is_empty());

    // 2. HEAD with Range uses metadata only, never alt=media.
    let head_range_resp = client
        .head(&url)
        .header("Host", sandbox_host)
        .header("Range", "bytes=0-8")
        .send()
        .await
        .unwrap();
    assert_eq!(head_range_resp.status(), 206);
    assert_eq!(
        head_range_resp
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some(format!("bytes 0-8/{}", payload.len()).as_str())
    );
    assert_eq!(
        head_range_resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok()),
        Some("9")
    );
    assert!(head_range_resp.bytes().await.unwrap().is_empty());

    // 3. GET with valid Range uses metadata + ranged alt=media download, never full download.
    let get_range_resp = client
        .get(&url)
        .header("Host", sandbox_host)
        .header("Range", "bytes=0-8")
        .send()
        .await
        .unwrap();
    assert_eq!(get_range_resp.status(), 206);
    assert_eq!(
        get_range_resp
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some(format!("bytes 0-8/{}", payload.len()).as_str())
    );
    assert_eq!(
        get_range_resp.bytes().await.unwrap().as_ref(),
        &payload[..9]
    );

    // 4. GET with out-of-bounds Range uses metadata only -> 416 without downloading bytes.
    let oob_resp = client
        .get(&url)
        .header("Host", sandbox_host)
        .header("Range", "bytes=999999-")
        .send()
        .await
        .unwrap();
    assert_eq!(oob_resp.status(), 416);
    assert_eq!(
        oob_resp
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some(format!("bytes */{}", payload.len()).as_str())
    );

    let storage_reqs: Vec<_> = srv
        .requests()
        .into_iter()
        .filter(|r| r.path_and_query.starts_with("/storage/v1/b/test-bucket/o/"))
        .collect();
    let media_reqs: Vec<_> = storage_reqs
        .iter()
        .filter(|r| r.path_and_query.contains("alt=media"))
        .collect();
    assert!(
        storage_reqs.len() >= 4,
        "expected metadata calls: {storage_reqs:?}"
    );
    assert_eq!(
        media_reqs.len(),
        1,
        "only the single valid GET Range request should hit alt=media: {media_reqs:?}"
    );
    assert_eq!(
        media_reqs[0].headers.get("range").map(String::as_str),
        Some("bytes=0-8"),
        "alt=media request must carry Range header"
    );

    app_task.abort();
}
