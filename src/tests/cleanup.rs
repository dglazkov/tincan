//! Cleanup sweep, empty-room skip, pagination, live preview, and grace period tests.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use axum::body::Body;
use axum::http::{header, Request};
use axum::Router;
use serde_json::{json, Value};
use tokio::net::TcpListener;

use crate::channel::AppState;
use crate::store::{test_support, Store, DEFAULT_APP_ORIGIN, DEFAULT_SANDBOX_HOST};
use crate::uploads::{Uploads, CHANNEL_BLOB_PREFIX};
use crate::{build_parts, build_router};

use super::{start_router, EmulatorGuard};

#[derive(Clone, Debug, Default)]
struct ProxyCounts {
    room_lists: usize,
    preview_lists: usize,
    file_lists: usize,
    other_lists: usize,
    db_writes: usize,
    storage_lists: usize,
    paths: Vec<String>,
}

impl ProxyCounts {
    fn total_lists(&self) -> usize {
        self.room_lists + self.preview_lists + self.file_lists + self.other_lists
    }
}

struct CountingProxy {
    host: String,
    project: String,
    counts: Arc<Mutex<ProxyCounts>>,
    pause_gate: Arc<Mutex<Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>>>,
    _task: tokio::task::JoinHandle<()>,
}

impl CountingProxy {
    async fn start(target_host: &str, project: &str) -> Self {
        let counts = Arc::new(Mutex::new(ProxyCounts::default()));
        let pause_gate: Arc<Mutex<Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>>> =
            Arc::new(Mutex::new(None));
        let client = reqwest::Client::new();
        let target = format!("http://{target_host}");
        let doc_prefix = test_support::doc_prefix(project);

        let counts_cb = counts.clone();
        let gate_cb = pause_gate.clone();
        let router = Router::new().fallback(move |req: Request<Body>| {
            let client = client.clone();
            let target = target.clone();
            let doc_prefix = doc_prefix.clone();
            let counts = counts_cb.clone();
            let gate = gate_cb.clone();
            async move {
                let method = req.method().clone();
                let uri = req.uri().clone();
                let path = uri.path().to_string();
                let path_and_query = uri
                    .path_and_query()
                    .map(|pq| pq.as_str().to_string())
                    .unwrap_or_else(|| path.clone());
                let headers = req.headers().clone();
                let body = axum::body::to_bytes(req.into_body(), 16 * 1024 * 1024)
                    .await
                    .unwrap_or_default();

                let mut upstream = client.request(method.clone(), format!("{target}{path_and_query}"));
                for (name, val) in &headers {
                    if name == header::HOST || name == header::CONTENT_LENGTH {
                        continue;
                    }
                    upstream = upstream.header(name, val);
                }
                if !body.is_empty() {
                    upstream = upstream.body(body.clone());
                }
                let resp = upstream.send().await.expect("proxy upstream send");
                let status = resp.status();
                let resp_headers = resp.headers().clone();
                let resp_body = resp.bytes().await.unwrap_or_default();

                let mut is_channels_list = false;
                {
                    let mut c = counts.lock().unwrap();
                    if path.starts_with("/storage/v1/b/") && path.contains("/o") {
                        if method == axum::http::Method::GET {
                            c.storage_lists += 1;
                        }
                    } else {
                        match test_support::classify_proxy_doc_path(
                            &path,
                            method.as_str(),
                            &doc_prefix,
                        ) {
                            "commit" => {
                                let n = serde_json::from_slice::<Value>(&body)
                                    .ok()
                                    .and_then(|v| v["writes"].as_array().map(Vec::len))
                                    .unwrap_or(1);
                                c.db_writes += n;
                            }
                            "room_list" => {
                                c.room_lists += 1;
                                is_channels_list = true;
                                c.paths.push(format!("LIST {path} ({})", status.as_u16()));
                            }
                            "preview_list" => {
                                c.preview_lists += 1;
                                c.paths.push(format!("LIST {path} ({})", status.as_u16()));
                            }
                            "file_list" => {
                                c.file_lists += 1;
                                c.paths.push(format!("LIST {path} ({})", status.as_u16()));
                            }
                            "other_list" => {
                                c.other_lists += 1;
                                c.paths.push(format!("LIST {path} ({})", status.as_u16()));
                            }
                            "write" => {
                                c.db_writes += 1;
                            }
                            _ => {}
                        }
                    }
                }

                if is_channels_list {
                    let taken = gate.lock().unwrap().take();
                    if let Some((hit, release)) = taken {
                        hit.notify_one();
                        release.notified().await;
                    }
                }

                let mut builder = axum::response::Response::builder().status(status);
                for (name, val) in &resp_headers {
                    if name == header::TRANSFER_ENCODING || name == header::CONTENT_LENGTH {
                        continue;
                    }
                    builder = builder.header(name, val);
                }
                builder.body(Body::from(resp_body)).unwrap()
            }
        });

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("proxy bind");
        let addr = listener.local_addr().expect("proxy addr");
        let task = tokio::spawn(async move {
            let _ = server::serve_on(listener, router).await;
        });
        Self {
            host: addr.to_string(),
            project: project.to_string(),
            counts,
            pause_gate,
            _task: task,
        }
    }

    fn reset(&self) {
        *self.counts.lock().unwrap() = ProxyCounts::default();
    }

    fn snapshot(&self) -> ProxyCounts {
        self.counts.lock().unwrap().clone()
    }

    fn pause_next_channels_list(&self) -> (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>) {
        let hit = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        *self.pause_gate.lock().unwrap() = Some((hit.clone(), release.clone()));
        (hit, release)
    }

    fn proxied_store(&self) -> Store {
        Store::from_firestore(test_support::server_firestore(&self.host, &self.project))
    }
}

impl Drop for CountingProxy {
    fn drop(&mut self) {
        self._task.abort();
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn channel_id_with(prefix: &str, idx: usize) -> String {
    let core = format!("{prefix}{idx:04}");
    format!("{core}{}", "x".repeat(22 - core.len()))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cleanup_skips_only_proven_empty_rooms_and_preserves_counts_under_rules() {
    let emu = EmulatorGuard::start("tincan-cargo-cleanup-counts");
    let proxy = CountingProxy::start(&emu.host, &emu.project).await;
    let owner = test_support::owner_firestore(&emu.host, &emu.project);
    let uploads = Uploads::from_storage(test_support::owner_storage(&emu.host, &emu.project));
    let real_now = SystemTime::now();
    let future_exp = real_now + Duration::from_secs(7 * 24 * 3600 - 60);

    // 11 proven empty rooms + 1 room with 1 file = 12 rooms total.
    for i in 0..11 {
        let ch = channel_id_with("em", i);
        test_support::seed_channel_with_expiry(&owner, &ch, "Empty Reverie room", future_exp)
            .await;
    }
    let file_room = channel_id_with("fi", 0);
    let blob = uploads
        .upload_channel_blob(b"Reverie chunk index", "application/octet-stream")
        .await
        .unwrap();
    test_support::seed_channel_with_expiry(&owner, &file_room, "Room with file", future_exp).await;
    test_support::set_channel_file_count(&owner, &file_room, 1).await;
    test_support::seed_file(
        &owner,
        &file_room,
        "f_one",
        &blob.sha256,
        "chunk.bin",
        "application/octet-stream",
        19,
        real_now,
    )
    .await;

    let (products, feedback_router, site, home_html) = build_parts().expect("build_parts");
    let proxied_store = proxy.proxied_store();
    let proxied_uploads = Uploads::from_storage(test_support::owner_storage(&proxy.host, &emu.project));
    let sandbox = proxied_store.sandbox_router_with_host(
        DEFAULT_SANDBOX_HOST,
        vec![DEFAULT_APP_ORIGIN.to_string()],
        &proxied_uploads,
        CHANNEL_BLOB_PREFIX,
    );
    let state = AppState::new(
        proxied_store.clone(),
        proxied_uploads,
        DEFAULT_SANDBOX_HOST.to_string(),
        sandbox,
        feedback_router,
        home_html,
    );

    let srv = start_router(build_router(state, products, site)).await;
    let client = reqwest::Client::new();

    // First message check triggers the first cleanup via `maybe_spawn_sweep()`.
    proxy.reset();
    let first_resp = client
        .get(format!("{}/c/{file_room}/messages?after=0&wait=0", srv.base))
        .send()
        .await
        .unwrap();
    assert_eq!(first_resp.status(), 200);
    // Wait until the background sweep completes its final storage list request.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if proxy.snapshot().storage_lists >= 1 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for first cleanup storage list: {:?}",
            proxy.snapshot().paths
        );
        tokio::task::yield_now().await;
    }
    let first = proxy.snapshot();
    assert_eq!(first.room_lists, 1, "{:?}", first.paths);
    assert_eq!(first.preview_lists, 1, "{:?}", first.paths);
    assert_eq!(first.file_lists, 1, "{:?}", first.paths);
    assert_eq!(first.total_lists(), 3, "{:?}", first.paths);
    assert_eq!(first.db_writes, 0, "{:?}", first.paths);
    assert_eq!(first.storage_lists, 1, "{:?}", first.paths);

    // A second message check after the first cleanup triggers zero list requests.
    proxy.reset();
    let resp = client
        .get(format!("{}/c/{file_room}/messages?after=0&wait=0", srv.base))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let second = proxy.snapshot();
    assert_eq!(second.total_lists(), 0, "{:?}", second.paths);
    assert_eq!(second.db_writes, 0, "{:?}", second.paths);

    proxy.reset();
    let outcome = proxied_store
        .sweep_expired_and_live_blob_hashes(real_now, 50)
        .await
        .unwrap();
    let direct = proxy.snapshot();
    assert_eq!(direct.room_lists, 1, "{:?}", direct.paths);
    assert_eq!(direct.preview_lists, 1, "{:?}", direct.paths);
    assert_eq!(direct.file_lists, 1, "{:?}", direct.paths);
    assert_eq!(direct.total_lists(), 3, "{:?}", direct.paths);
    assert_eq!(direct.db_writes, 0, "{:?}", direct.paths);
    assert_eq!(outcome.report, crate::store::SweepReport::default());
    assert!(outcome.live_hashes.contains(&blob.sha256));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cleanup_scans_unknown_invalid_and_negative_file_counts_safely() {
    let emu = EmulatorGuard::start("tincan-cargo-cleanup-unknown");
    let proxy = CountingProxy::start(&emu.host, &emu.project).await;
    let owner = test_support::owner_firestore(&emu.host, &emu.project);
    let real_now = SystemTime::now();
    let exp_rfc = crate::store::rfc3339_from_system_time(real_now + Duration::from_secs(3600));
    let created_rfc = crate::store::rfc3339_from_system_time(real_now);

    let cases: Vec<(&str, Value)> = vec![
        (
            "um",
            json!({
                "topic": { "stringValue": "Missing fileCount" },
                "nextCursor": { "integerValue": "0" },
                "messageCount": { "integerValue": "0" },
                "expiresAt": { "timestampValue": exp_rfc }
            }),
        ),
        (
            "ub",
            json!({
                "topic": { "stringValue": "Missing fileCount and expiresAt" }
            }),
        ),
        (
            "un",
            json!({
                "topic": { "stringValue": "Null fileCount" },
                "fileCount": { "nullValue": null },
                "expiresAt": { "timestampValue": exp_rfc }
            }),
        ),
        (
            "us",
            json!({
                "topic": { "stringValue": "String zero fileCount" },
                "fileCount": { "stringValue": "0" },
                "expiresAt": { "timestampValue": exp_rfc }
            }),
        ),
        (
            "ud",
            json!({
                "topic": { "stringValue": "Double zero fileCount" },
                "fileCount": { "doubleValue": 0.0 },
                "expiresAt": { "timestampValue": exp_rfc }
            }),
        ),
        (
            "uf",
            json!({
                "topic": { "stringValue": "Bool false fileCount" },
                "fileCount": { "booleanValue": false },
                "expiresAt": { "timestampValue": exp_rfc }
            }),
        ),
        (
            "ng",
            json!({
                "topic": { "stringValue": "Negative fileCount" },
                "nextCursor": { "integerValue": "0" },
                "messageCount": { "integerValue": "0" },
                "fileCount": { "integerValue": "-1" },
                "expiresAt": { "timestampValue": exp_rfc }
            }),
        ),
    ];

    let mut expected_shas = Vec::new();
    for (idx, (prefix, fields)) in cases.iter().enumerate() {
        let ch = channel_id_with(prefix, idx);
        let sha = sha256_hex(format!("unknown-count-{prefix}").as_bytes());
        test_support::seed_raw_channel(&emu.host, &emu.project, &ch, fields.clone()).await;
        test_support::seed_raw_file(
            &emu.host,
            &emu.project,
            &ch,
            "f_1",
            json!({
                "sha256": { "stringValue": sha },
                "filename": { "stringValue": "safe.bin" },
                "contentType": { "stringValue": "application/octet-stream" },
                "size": { "integerValue": "10" },
                "sender": { "stringValue": "Codex" },
                "agent": { "stringValue": "codex" },
                "createdAt": { "timestampValue": created_rfc }
            }),
        )
        .await;
        expected_shas.push((prefix, sha));
    }

    // Add one genuinely proven empty room that must be skipped.
    let empty_ch = channel_id_with("zz", 0);
    test_support::seed_channel_with_expiry(
        &owner,
        &empty_ch,
        "Proven empty",
        real_now + Duration::from_secs(3600),
    )
    .await;

    let proxied_store = proxy.proxied_store();
    proxy.reset();
    let outcome = proxied_store
        .sweep_expired_and_live_blob_hashes(real_now, 50)
        .await
        .unwrap();
    let live = outcome.live_hashes;
    let snap = proxy.snapshot();
    assert_eq!(snap.room_lists, 1, "{:?}", snap.paths);
    assert_eq!(snap.preview_lists, 1, "{:?}", snap.paths);
    assert_eq!(snap.file_lists, cases.len(), "{:?}", snap.paths);
    assert_eq!(snap.db_writes, 0, "{:?}", snap.paths);
    assert_eq!(outcome.report, crate::store::SweepReport::default());
    for (prefix, sha) in &expected_shas {
        assert!(live.contains(sha), "missing sha for {prefix}");
    }

    // Uploading to a negative-fileCount room must refuse rather than advancing -1 -> 0 or writing a file doc.
    let neg_ch = channel_id_with("ng", cases.len() - 1);
    let neg_sha = sha256_hex(b"must-not-write-zero");
    let res = proxied_store
        .record_file(
            &neg_ch,
            crate::store::NewFile {
                sha256: neg_sha.clone(),
                filename: "nope.txt".to_string(),
                content_type: "text/plain".to_string(),
                size: 4,
                sender: "Codex".to_string(),
                agent: Some("codex".to_string()),
            },
            real_now,
        )
        .await;
    assert!(res.is_err(), "expected negative fileCount to be rejected, got {res:?}");
    let neg_after = proxied_store.get_channel(&neg_ch).await.unwrap().unwrap();
    assert_eq!(neg_after.file_count, -1);
    let live_after_neg = proxied_store.list_live_blob_hashes(real_now).await.unwrap();
    assert!(!live_after_neg.contains(&neg_sha));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cleanup_paginates_rooms_files_and_live_previews_while_skipping_empty_rooms() {
    let emu = EmulatorGuard::start("tincan-cargo-cleanup-page");
    let proxy = CountingProxy::start(&emu.host, &emu.project).await;
    let owner = test_support::owner_firestore(&emu.host, &emu.project);
    let real_now = SystemTime::now();
    let future_exp = real_now + Duration::from_secs(7 * 24 * 3600 - 60);
    let past_exp = real_now - Duration::from_secs(60);

    // 205 channels (> 2 * SWEEP_PAGE_SIZE = 200):
    // - page 1 contains: "a0000..." (105 files, 2 pages), "a0001..." (unknown count, 1 file),
    //   and 98 proven empty rooms "e0000...".."e0097...".
    // - page 2 contains ONLY 100 proven empty rooms "e0098...".."e0197..." (verifies all-empty page advances).
    // - page 3 contains: 4 proven empty rooms "e0198...".."e0201..." plus "z0001..." (fileCount = 1, 1 file).
    let paged_files_ch = channel_id_with("a", 0);
    test_support::seed_channel_with_expiry(&owner, &paged_files_ch, "Paged files room", future_exp)
        .await;
    test_support::set_channel_file_count(&owner, &paged_files_ch, 100).await;
    let mut expected_live = std::collections::HashSet::new();
    for i in 0..105 {
        let sha = sha256_hex(format!("paged-file-{i}").as_bytes());
        test_support::seed_file(
            &owner,
            &paged_files_ch,
            &format!("f_{i:04}"),
            &sha,
            "chunk.bin",
            "application/octet-stream",
            10,
            real_now,
        )
        .await;
        expected_live.insert(sha);
    }

    let unknown_p1_ch = channel_id_with("a", 1);
    let unknown_p1_sha = sha256_hex(b"unknown-page-1");
    test_support::seed_raw_channel(
        &emu.host,
        &emu.project,
        &unknown_p1_ch,
        json!({
            "topic": { "stringValue": "Unknown count on page 1" },
            "expiresAt": { "timestampValue": crate::store::rfc3339_from_system_time(future_exp) }
        }),
    )
    .await;
    test_support::seed_file(
        &owner,
        &unknown_p1_ch,
        "f_u1",
        &unknown_p1_sha,
        "u1.txt",
        "text/plain",
        5,
        real_now,
    )
    .await;
    expected_live.insert(unknown_p1_sha);

    for i in 0..202 {
        let ch = channel_id_with("e", i);
        test_support::seed_channel_with_expiry(&owner, &ch, "Empty paged room", future_exp).await;
    }

    let page2_file_ch = channel_id_with("z", 1);
    let page2_file_sha = sha256_hex(b"file-on-page-2");
    test_support::seed_channel_with_expiry(&owner, &page2_file_ch, "Page 2 file room", future_exp)
        .await;
    test_support::set_channel_file_count(&owner, &page2_file_ch, 1).await;
    test_support::seed_file(
        &owner,
        &page2_file_ch,
        "f_p2",
        &page2_file_sha,
        "p2.txt",
        "text/plain",
        5,
        real_now,
    )
    .await;
    expected_live.insert(page2_file_sha);

    // 105 sandbox passes (> SWEEP_PAGE_SIZE = 100): live pass on page 1 and page 2, expired pass on page 2.
    let mut expired_pass_sha = String::new();
    for i in 0..105 {
        let pass_id = channel_id_with("p", i);
        let sha = sha256_hex(format!("pass-{i}").as_bytes());
        let exp = if i == 103 {
            expired_pass_sha = sha.clone();
            past_exp
        } else {
            future_exp
        };
        test_support::seed_pass_with_expiry(&owner, &pass_id, &sha, exp).await;
        if i != 103 {
            expected_live.insert(sha);
        }
    }

    let proxied_store = proxy.proxied_store();
    proxy.reset();
    let outcome = proxied_store
        .sweep_expired_and_live_blob_hashes(real_now, 1)
        .await
        .unwrap();
    let live = outcome.live_hashes;
    let snap = proxy.snapshot();

    assert_eq!(snap.room_lists, 3, "{:?}", snap.paths);
    assert_eq!(snap.preview_lists, 2, "{:?}", snap.paths);
    // 2 pages for paged_files_ch + 1 for unknown_p1_ch + 1 for page2_file_ch = 4 (all 202 empty rooms skipped).
    assert_eq!(snap.file_lists, 4, "{:?}", snap.paths);
    assert_eq!(snap.db_writes, 1, "{:?}", snap.paths);
    assert_eq!(outcome.report.channels_deleted, 0);
    assert_eq!(outcome.report.passes_deleted, 1);
    for sha in &expected_live {
        assert!(live.contains(sha), "missing live sha {sha}");
    }
    assert!(!live.contains(&expired_pass_sha));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cleanup_single_pass_keeps_expired_refs_beyond_limit_and_missing_expiry() {
    let emu = EmulatorGuard::start("tincan-cargo-cleanup-limit");
    let proxy = CountingProxy::start(&emu.host, &emu.project).await;
    let owner = test_support::owner_firestore(&emu.host, &emu.project);
    let uploads = Uploads::from_storage(test_support::owner_storage(&emu.host, &emu.project));
    let real_now = SystemTime::now();
    let past_exp = real_now - Duration::from_secs(120);
    let future_exp = real_now + Duration::from_secs(3600);
    let created_rfc = crate::store::rfc3339_from_system_time(past_exp);

    // 3 expired channels with limit=1: ex0 deleted; ex1 and ex2 remain so their hashes must stay live.
    let ex0 = channel_id_with("ex", 0);
    let ex1 = channel_id_with("ex", 1);
    let ex2 = channel_id_with("ex", 2);
    let blob_ex0 = uploads
        .upload_channel_blob(b"deleted expired channel blob", "text/plain")
        .await
        .unwrap();
    let blob_ex1 = uploads
        .upload_channel_blob(b"retained over-limit expired channel blob", "text/plain")
        .await
        .unwrap();
    let sha_ex2 = sha256_hex(b"retained over-limit unknown fileCount expired channel");

    test_support::seed_channel_with_expiry(&owner, &ex0, "Expired 0", past_exp).await;
    test_support::set_channel_file_count(&owner, &ex0, 1).await;
    test_support::seed_file(
        &owner,
        &ex0,
        "f_ex0",
        &blob_ex0.sha256,
        "ex0.txt",
        "text/plain",
        28,
        past_exp,
    )
    .await;

    test_support::seed_channel_with_expiry(&owner, &ex1, "Expired 1", past_exp).await;
    test_support::set_channel_file_count(&owner, &ex1, 1).await;
    test_support::seed_file(
        &owner,
        &ex1,
        "f_ex1",
        &blob_ex1.sha256,
        "ex1.txt",
        "text/plain",
        42,
        past_exp,
    )
    .await;

    test_support::seed_raw_channel(
        &emu.host,
        &emu.project,
        &ex2,
        json!({
            "topic": { "stringValue": "Expired 2 unknown fileCount" },
            "expiresAt": { "timestampValue": crate::store::rfc3339_from_system_time(past_exp) }
        }),
    )
    .await;
    test_support::seed_raw_file(
        &emu.host,
        &emu.project,
        &ex2,
        "f_ex2",
        json!({
            "sha256": { "stringValue": sha_ex2 },
            "filename": { "stringValue": "ex2.txt" },
            "contentType": { "stringValue": "text/plain" },
            "size": { "integerValue": "12" },
            "sender": { "stringValue": "Codex" },
            "agent": { "stringValue": "codex" },
            "createdAt": { "timestampValue": created_rfc }
        }),
    )
    .await;

    // Channel missing expiresAt must stay intact and its file hash must stay live.
    let missing_exp_ch = channel_id_with("mx", 0);
    let sha_missing_exp = sha256_hex(b"missing-expiry-channel");
    test_support::seed_raw_channel(
        &emu.host,
        &emu.project,
        &missing_exp_ch,
        json!({
            "topic": { "stringValue": "Missing expiresAt" },
            "fileCount": { "integerValue": "1" }
        }),
    )
    .await;
    test_support::seed_file(
        &owner,
        &missing_exp_ch,
        "f_mx",
        &sha_missing_exp,
        "mx.txt",
        "text/plain",
        10,
        past_exp,
    )
    .await;

    // Live channel with 1 file + live proven-empty channel.
    let live_ch = channel_id_with("lv", 0);
    let sha_live = sha256_hex(b"live-channel-file");
    test_support::seed_channel_with_expiry(&owner, &live_ch, "Live room", future_exp).await;
    test_support::set_channel_file_count(&owner, &live_ch, 1).await;
    test_support::seed_file(
        &owner,
        &live_ch,
        "f_lv",
        &sha_live,
        "lv.txt",
        "text/plain",
        10,
        real_now,
    )
    .await;
    let empty_ch = channel_id_with("le", 0);
    test_support::seed_channel_with_expiry(&owner, &empty_ch, "Live empty", future_exp).await;

    // 3 expired sandbox passes (limit=1 deletes 1, excludes all expired pass hashes) + 1 live + 1 missing expiresAt.
    let mut expired_pass_shas = Vec::new();
    for i in 0..3 {
        let pass_id = channel_id_with("px", i);
        let sha = sha256_hex(format!("expired-pass-{i}").as_bytes());
        test_support::seed_pass_with_expiry(&owner, &pass_id, &sha, past_exp).await;
        expired_pass_shas.push(sha);
    }
    let live_pass_id = channel_id_with("pl", 0);
    let sha_live_pass = sha256_hex(b"live-pass-file");
    test_support::seed_pass_with_expiry(&owner, &live_pass_id, &sha_live_pass, future_exp).await;

    let missing_pass_id = channel_id_with("pm", 0);
    let sha_missing_pass = sha256_hex(b"missing-expiry-pass");
    let pass_url = format!(
        "http://{}{}/sandbox_passes/{missing_pass_id}",
        emu.host,
        test_support::doc_prefix(&emu.project)
    );
    let pass_resp = reqwest::Client::new()
        .patch(pass_url)
        .bearer_auth("owner")
        .header("content-type", "application/json")
        .body(json!({ "fields": { "sha256": { "stringValue": sha_missing_pass } } }).to_string())
        .send()
        .await
        .unwrap();
    assert!(pass_resp.status().is_success());

    let proxied_store = proxy.proxied_store();
    proxy.reset();
    let outcome = proxied_store
        .sweep_expired_and_live_blob_hashes(real_now, 1)
        .await
        .unwrap();
    let snap = proxy.snapshot();

    assert_eq!(snap.room_lists, 1, "{:?}", snap.paths);
    assert_eq!(snap.preview_lists, 1, "{:?}", snap.paths);
    // 4 live-scan file lists (ex1, ex2, missing_exp_ch, live_ch) + 1 delete file list (ex0); empty rooms skipped.
    assert_eq!(snap.file_lists, 5, "{:?}", snap.paths);
    assert_eq!(outcome.report.channels_deleted, 1);
    assert_eq!(outcome.report.files_deleted, 1);
    assert_eq!(outcome.report.passes_deleted, 1);

    assert!(!outcome.live_hashes.contains(&blob_ex0.sha256));
    assert!(outcome.live_hashes.contains(&blob_ex1.sha256));
    assert!(outcome.live_hashes.contains(&sha_ex2));
    assert!(outcome.live_hashes.contains(&sha_missing_exp));
    assert!(outcome.live_hashes.contains(&sha_live));
    assert!(outcome.live_hashes.contains(&sha_live_pass));
    assert!(outcome.live_hashes.contains(&sha_missing_pass));
    for sha in &expired_pass_shas {
        assert!(!outcome.live_hashes.contains(sha), "expired pass sha leaked: {sha}");
    }

    assert!(crate::store::get_channel(&owner, &ex0).await.unwrap().is_none());
    assert!(crate::store::get_channel(&owner, &ex1).await.unwrap().is_some());
    assert!(crate::store::get_channel(&owner, &ex2).await.unwrap().is_some());
    assert!(
        matches!(
            crate::store::get_channel(&owner, &missing_exp_ch).await,
            Err(crate::store::StoreError::Unreached(ref msg)) if msg.contains("missing valid expiresAt")
        ),
        "channel missing expiresAt must remain in store"
    );
    assert!(crate::store::get_file(&owner, &missing_exp_ch, "f_mx")
        .await
        .unwrap()
        .is_some());
    assert!(crate::store::get_sandbox_pass(&owner, &live_pass_id).await.unwrap().is_some());
    assert!(crate::store::get_sandbox_pass(&owner, &missing_pass_id).await.unwrap().is_some());

    // Pruning past grace deletes ex0's blob while keeping ex1's blob alive.
    let prune = uploads
        .prune_unreferenced_at(
            &outcome.live_hashes,
            crate::uploads::BLOB_PRUNE_GRACE_SECS,
            real_now + Duration::from_secs(crate::uploads::BLOB_PRUNE_GRACE_SECS + 60),
        )
        .await
        .unwrap();
    assert!(prune
        .deleted
        .contains(&format!("{CHANNEL_BLOB_PREFIX}/{}", blob_ex0.sha256)));
    assert!(uploads
        .download_channel_blob(&blob_ex0.sha256)
        .await
        .unwrap()
        .is_none());
    assert!(uploads
        .download_channel_blob(&blob_ex1.sha256)
        .await
        .unwrap()
        .is_some());

    // Second sweep deletes ex1 and one more expired pass while retaining ex2's hash.
    let outcome2 = proxied_store
        .sweep_expired_and_live_blob_hashes(real_now, 1)
        .await
        .unwrap();
    assert_eq!(outcome2.report.channels_deleted, 1);
    assert_eq!(outcome2.report.files_deleted, 1);
    assert_eq!(outcome2.report.passes_deleted, 1);
    assert!(!outcome2.live_hashes.contains(&blob_ex1.sha256));
    assert!(outcome2.live_hashes.contains(&sha_ex2));
    assert!(crate::store::get_channel(&owner, &ex1).await.unwrap().is_none());
    assert!(crate::store::get_channel(&owner, &ex2).await.unwrap().is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cleanup_single_pass_rejects_repeated_pagination_tokens_before_deleting() {
    for loop_target in ["channels", "files", "sandbox_passes"] {
        let project = "tincan-loop-test";
        let doc_prefix = test_support::doc_prefix(project);
        let deletes = Arc::new(Mutex::new(0usize));
        let deletes_cb = deletes.clone();
        let target = loop_target.to_string();

        let router = Router::new().fallback(move |req: Request<Body>| {
            let doc_prefix = doc_prefix.clone();
            let deletes = deletes_cb.clone();
            let target = target.clone();
            async move {
                let method = req.method().clone();
                let path = req.uri().path().to_string();
                if method == axum::http::Method::DELETE || method == axum::http::Method::POST {
                    *deletes.lock().unwrap() += 1;
                    return axum::response::Response::builder()
                        .status(200)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from("{}"))
                        .unwrap();
                }
                let rel = path.strip_prefix(&format!("{doc_prefix}/")).unwrap_or("");
                let past = "2020-01-01T00:00:00Z";
                let future = "2030-01-01T00:00:00Z";
                let sha = "a".repeat(64);
                let body = if rel == "channels" {
                    let mut docs = vec![json!({
                        "name": format!("projects/{project}/databases/(default)/documents/channels/{}", channel_id_with("ex", 0)),
                        "fields": {
                            "expiresAt": { "timestampValue": past },
                            "fileCount": { "integerValue": "0" }
                        }
                    })];
                    if target == "files" {
                        docs.push(json!({
                            "name": format!("projects/{project}/databases/(default)/documents/channels/{}", channel_id_with("fi", 0)),
                            "fields": {
                                "expiresAt": { "timestampValue": future },
                                "fileCount": { "integerValue": "1" }
                            }
                        }));
                    }
                    if target == "channels" {
                        json!({ "documents": docs, "nextPageToken": "tok-loop" })
                    } else {
                        json!({ "documents": docs })
                    }
                } else if rel.ends_with("/files") && target == "files" {
                    json!({
                        "documents": [{
                            "name": format!("projects/{project}/databases/(default)/documents/{rel}/f_1"),
                            "fields": { "sha256": { "stringValue": sha } }
                        }],
                        "nextPageToken": "tok-file"
                    })
                } else if rel == "sandbox_passes" {
                    let base = json!({
                        "documents": [{
                            "name": format!("projects/{project}/databases/(default)/documents/sandbox_passes/{}", channel_id_with("px", 0)),
                            "fields": {
                                "expiresAt": { "timestampValue": past },
                                "sha256": { "stringValue": sha }
                            }
                        }]
                    });
                    if target == "sandbox_passes" {
                        json!({
                            "documents": base["documents"],
                            "nextPageToken": "tok-pass"
                        })
                    } else {
                        base
                    }
                } else {
                    json!({ "documents": [] })
                };
                axum::response::Response::builder()
                    .status(200)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap()
            }
        });

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = listener.local_addr().unwrap().to_string();
        let task = tokio::spawn(async move {
            let _ = server::serve_on(listener, router).await;
        });

        let store = Store::from_firestore(test_support::server_firestore(&host, project));
        let err = store
            .sweep_expired_and_live_blob_hashes(SystemTime::now(), 50)
            .await
            .expect_err("repeated token must fail loudly");
        assert!(
            err.to_string().contains("repeated pagination token"),
            "{loop_target}: unexpected error {err}"
        );
        assert_eq!(
            *deletes.lock().unwrap(),
            0,
            "{loop_target}: must perform zero deletes when scan fails"
        );
        task.abort();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cleanup_handles_concurrent_uploads_live_previews_and_grace_period() {
    let emu = EmulatorGuard::start("tincan-cargo-cleanup-race");
    let proxy = CountingProxy::start(&emu.host, &emu.project).await;
    let owner = test_support::owner_firestore(&emu.host, &emu.project);
    let uploads = Uploads::from_storage(test_support::owner_storage(&emu.host, &emu.project));
    let real_now = SystemTime::now();
    let future_exp = real_now + Duration::from_secs(7 * 24 * 3600 - 60);

    // 1. Deterministic interleaving: list_live_blob_hashes reads room as fileCount=0,
    // pauses while an upload completes, then finishes and runs prune inside the 1h grace window.
    let race_ch = channel_id_with("rc", 0);
    test_support::seed_channel_with_expiry(&owner, &race_ch, "Race room", future_exp).await;
    let (products, feedback_router, site, home_html) = build_parts().expect("build_parts");
    let proxied_store = proxy.proxied_store();
    let proxied_uploads =
        Uploads::from_storage(test_support::owner_storage(&proxy.host, &emu.project));
    let sandbox = proxied_store.sandbox_router_with_host(
        DEFAULT_SANDBOX_HOST,
        vec![DEFAULT_APP_ORIGIN.to_string()],
        &proxied_uploads,
        CHANNEL_BLOB_PREFIX,
    );
    let state = AppState::new(
        proxied_store.clone(),
        proxied_uploads.clone(),
        DEFAULT_SANDBOX_HOST.to_string(),
        sandbox,
        feedback_router,
        home_html,
    );
    let srv = start_router(build_router(state.clone(), products, site)).await;
    let client = reqwest::Client::new();

    // Also seed a live-preview-only blob (room already gone) and an orphan blob.
    let preview_blob = uploads
        .upload_channel_blob(b"<html><body>Live preview only</body></html>", "text/html")
        .await
        .unwrap();
    test_support::seed_pass_with_expiry(
        &owner,
        &channel_id_with("pv", 0),
        &preview_blob.sha256,
        real_now + Duration::from_secs(10 * 3600),
    )
    .await;
    let orphan_blob = uploads
        .upload_channel_blob(b"unreferenced old blob", "application/octet-stream")
        .await
        .unwrap();

    proxy.reset();
    let (hit, release) = proxy.pause_next_channels_list();
    let scan_store = proxied_store.clone();
    let scan_task =
        tokio::spawn(async move { scan_store.sweep_expired_and_live_blob_hashes(real_now, 50).await });

    hit.notified().await;
    let race_payload = b"uploaded while cleanup held stale empty snapshot";
    let up_resp = client
        .post(format!("{}/c/{race_ch}/files?filename=race.txt", srv.base))
        .header("content-type", "text/plain")
        .body(race_payload.to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(up_resp.status(), 201);
    let up_json: Value = serde_json::from_str(&up_resp.text().await.unwrap()).unwrap();
    let race_sha = up_json["sha256"].as_str().unwrap().to_string();
    let race_file_id = up_json["id"].as_str().unwrap().to_string();

    release.notify_one();
    let stale_live = scan_task.await.unwrap().unwrap().live_hashes;
    // Stale snapshot skipped race_ch (read as fileCount=0 before upload committed), kept live preview.
    assert!(!stale_live.contains(&race_sha));
    assert!(stale_live.contains(&preview_blob.sha256));
    assert!(!stale_live.contains(&orphan_blob.sha256));

    // Inside the 1h grace window, the newly uploaded blob (and orphan) are protected.
    let grace_prune = uploads
        .prune_unreferenced_at(&stale_live, crate::uploads::BLOB_PRUNE_GRACE_SECS, real_now + Duration::from_secs(60))
        .await
        .unwrap();
    assert!(grace_prune.deleted.is_empty(), "{grace_prune:?}");
    assert!(uploads
        .download_channel_blob(&race_sha)
        .await
        .unwrap()
        .is_some());

    // Next cleanup sees fileCount=1, lists race_ch, keeps race_sha + preview_blob past grace, deletes orphan.
    proxy.reset();
    let next_live = proxied_store
        .sweep_expired_and_live_blob_hashes(real_now, 50)
        .await
        .unwrap()
        .live_hashes;
    let snap = proxy.snapshot();
    assert_eq!(snap.file_lists, 1, "{:?}", snap.paths);
    assert!(next_live.contains(&race_sha));
    assert!(next_live.contains(&preview_blob.sha256));
    assert!(!next_live.contains(&orphan_blob.sha256));

    let after_grace = uploads
        .prune_unreferenced_at(
            &next_live,
            crate::uploads::BLOB_PRUNE_GRACE_SECS,
            real_now + Duration::from_secs(crate::uploads::BLOB_PRUNE_GRACE_SECS + 60),
        )
        .await
        .unwrap();
    assert!(after_grace
        .deleted
        .contains(&format!("{CHANNEL_BLOB_PREFIX}/{}", orphan_blob.sha256)));
    assert!(uploads
        .download_channel_blob(&race_sha)
        .await
        .unwrap()
        .is_some());
    assert!(uploads
        .download_channel_blob(&preview_blob.sha256)
        .await
        .unwrap()
        .is_some());
    assert!(uploads
        .download_channel_blob(&orphan_blob.sha256)
        .await
        .unwrap()
        .is_none());

    // Verify downloaded file contents match after cleanup.
    let dl = client
        .get(format!("{}/c/{race_ch}/files/{race_file_id}", srv.base))
        .send()
        .await
        .unwrap();
    assert_eq!(dl.status(), 200);
    assert_eq!(dl.bytes().await.unwrap().as_ref(), race_payload);

    // 1b. Expired channel refreshed concurrently between scan and delete fails loudly under
    // firestore.rules and leaves both the channel and its blob intact (no prune).
    let refresh_ch = channel_id_with("rf", 0);
    let refresh_blob = uploads
        .upload_channel_blob(b"refreshed concurrently during sweep", "text/plain")
        .await
        .unwrap();
    test_support::seed_channel_with_expiry(
        &owner,
        &refresh_ch,
        "Refreshed mid-sweep",
        real_now - Duration::from_secs(60),
    )
    .await;
    test_support::set_channel_file_count(&owner, &refresh_ch, 1).await;
    test_support::seed_file(
        &owner,
        &refresh_ch,
        "f_rf",
        &refresh_blob.sha256,
        "rf.txt",
        "text/plain",
        35,
        real_now - Duration::from_secs(60),
    )
    .await;

    proxy.reset();
    let (rf_hit, rf_release) = proxy.pause_next_channels_list();
    let rf_store = proxied_store.clone();
    let rf_task = tokio::spawn(async move {
        rf_store
            .sweep_expired_and_live_blob_hashes(real_now, 50)
            .await
    });
    rf_hit.notified().await;
    test_support::seed_channel_with_expiry(&owner, &refresh_ch, "Refreshed mid-sweep", future_exp)
        .await;
    test_support::set_channel_file_count(&owner, &refresh_ch, 1).await;
    rf_release.notify_one();

    let rf_err = rf_task
        .await
        .unwrap()
        .expect_err("deleting a concurrently refreshed channel must fail under rules");
    assert!(
        rf_err.to_string().contains("403"),
        "expected 403 deleting refreshed channel, got {rf_err}"
    );
    assert!(crate::store::get_channel(&owner, &refresh_ch)
        .await
        .unwrap()
        .is_some());
    assert!(crate::store::get_file(&owner, &refresh_ch, "f_rf")
        .await
        .unwrap()
        .is_some());
    assert!(uploads
        .download_channel_blob(&refresh_blob.sha256)
        .await
        .unwrap()
        .is_some());

    // 2. Unpaused concurrent uploads across multiple empty rooms alongside sweep_once().
    let mut rooms = Vec::new();
    for i in 0..4 {
        let ch = channel_id_with("co", i);
        test_support::seed_channel_with_expiry(&owner, &ch, "Concurrent room", future_exp).await;
        rooms.push(ch);
    }
    let mut tasks = Vec::new();
    for (i, ch) in rooms.iter().cloned().enumerate() {
        let c = client.clone();
        let base = srv.base.clone();
        tasks.push(tokio::spawn(async move {
            let body = format!("concurrent payload {i}");
            let r = c
                .post(format!("{base}/c/{ch}/files?filename=c{i}.txt"))
                .header("content-type", "text/plain")
                .body(body)
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), 201);
            let v: Value = serde_json::from_str(&r.text().await.unwrap()).unwrap();
            (ch, v["sha256"].as_str().unwrap().to_string())
        }));
    }
    let sweep_state = state.clone();
    let sweep_task = tokio::spawn(async move {
        sweep_state.sweep_once().await;
    });
    let mut uploaded = Vec::new();
    for t in tasks {
        uploaded.push(t.await.unwrap());
    }
    sweep_task.await.unwrap();

    let final_live = proxied_store.list_live_blob_hashes(real_now).await.unwrap();
    for (ch, sha) in uploaded {
        assert!(final_live.contains(&sha), "missing concurrent sha for {ch}");
        assert!(uploads.download_channel_blob(&sha).await.unwrap().is_some());
    }
}

