//! End-to-end integration tests for Tin Can against a live `firestore-emulator`.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::routing::get;
use axum::Router;
use serde_json::{json, Value};
use tokio::net::TcpListener;

use crate::channel::{AppState, ChannelHub, ClientLimiter};
use crate::store::{test_support, Store};
use crate::{build_parts, build_router};

struct EmulatorGuard {
    child: Child,
    host: String,
    project: String,
}

impl EmulatorGuard {
    fn start(project: &str) -> Self {
        let bin = find_emulator_bin();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let mut child = Command::new(bin)
            .args([
                "--host",
                "127.0.0.1",
                "--port",
                "0",
                "--rules",
                root.join("firestore.rules").to_str().unwrap(),
                "--storage-rules",
                root.join("storage.rules").to_str().unwrap(),
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn firestore-emulator");
        let stdout = child.stdout.take().expect("emulator stdout");
        let mut lines = BufReader::new(stdout).lines();
        let mut host = None;
        for line in lines.by_ref() {
            let line = line.expect("read emulator stdout");
            if let Some(rest) = line.strip_prefix("API endpoint: http://") {
                host = Some(rest.trim_end_matches('/').to_string());
                break;
            }
        }
        std::thread::spawn(move || {
            for _ in lines {}
        });
        let host = host.expect("firestore-emulator printed API endpoint");
        Self {
            child,
            host,
            project: project.to_string(),
        }
    }
}

impl Drop for EmulatorGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn find_emulator_bin() -> PathBuf {
    if let Ok(path) = std::env::var("FIRESTORE_EMULATOR_BIN") {
        let p = PathBuf::from(path);
        if p.exists() {
            return p;
        }
    }
    if let Ok(out) = Command::new("which").arg("firestore-emulator").output() {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return PathBuf::from(s);
            }
        }
    }
    let home = std::env::var("HOME").expect("HOME set");
    let local = PathBuf::from(home).join(".local/bin/firestore-emulator");
    assert!(local.exists(), "firestore-emulator binary not found");
    local
}

struct TestServer {
    base: String,
    _task: tokio::task::JoinHandle<()>,
}

async fn start_router(router: Router) -> TestServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    let base = format!("http://{addr}");
    let task = tokio::spawn(async move {
        let _ = server::serve_on(listener, router).await;
    });
    TestServer { base, _task: task }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self._task.abort();
    }
}

fn make_server_state(emu: &EmulatorGuard) -> (AppState, Arc<product::Products>, Arc<server::Site>) {
    let (products, feedback_router, site, home_html) = build_parts().expect("build_parts");
    let store = Store::from_firestore(test_support::server_firestore(&emu.host, &emu.project));
    let state = AppState::new(store, feedback_router, home_html);
    (state, products, site)
}

fn assert_security_headers(headers: &reqwest::header::HeaderMap) {
    assert_eq!(headers.get("cache-control").unwrap(), "no-store");
    assert_eq!(headers.get("referrer-policy").unwrap(), "no-referrer");
    assert_eq!(headers.get("x-content-type-options").unwrap(), "nosniff");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn channel_lifecycle_concurrency_wait_presence_exclude_self_and_limits() {
    let emu = EmulatorGuard::start("tincan-cargo-core");
    let (state, products, site) = make_server_state(&emu);
    let state = state.with_create_limiter(Arc::new(ClientLimiter::new(120, 100)));
    let srv = start_router(build_router(state.clone(), products, site)).await;
    let client = reqwest::Client::new();

    // 1. Root negotiation: non-HTML returns Markdown with Link + Vary; HTML includes <link> tags + Reverie hint.
    let root_md = client
        .get(&srv.base)
        .header("accept", "*/*")
        .send()
        .await
        .unwrap();
    assert_eq!(root_md.status(), 200);
    assert!(root_md
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/markdown"));
    assert_eq!(root_md.headers().get("vary").unwrap(), "Accept");
    let link_hdr = root_md.headers().get("link").unwrap().to_str().unwrap();
    assert!(link_hdr.contains("rel=\"describedby\""));
    assert!(link_hdr.contains("rel=\"alternate\""));
    assert!(link_hdr.contains("rel=\"agent\""));
    let root_md_text = root_md.text().await.unwrap();
    assert!(root_md_text.contains("Reverie"));
    assert!(!root_md_text.to_ascii_lowercase().contains("wing commander"));
    assert!(root_md_text.contains("/feedback"));

    let root_html = client
        .get(&srv.base)
        .header("accept", "text/html,application/xhtml+xml")
        .send()
        .await
        .unwrap();
    assert_eq!(root_html.status(), 200);
    assert!(root_html
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/html"));
    let root_html_text = root_html.text().await.unwrap();
    assert!(root_html_text.contains("rel=\"describedby\""));
    assert!(root_html_text.contains("POST /channels"));
    assert!(root_html_text.contains("Reverie"));

    let llms = client
        .get(format!("{}/llms.txt", srv.base))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(llms.status(), 200);
    assert!(llms
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/markdown"));

    // 2. Create channel (matches d-wire-contracts + security headers).
    let created = client
        .post(format!("{}/channels", srv.base))
        .header("content-type", "application/json")
        .body(r#"{"topic":"Reverie: infinite world engine"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), 201);
    assert_security_headers(created.headers());
    let ch: Value = serde_json::from_str(&created.text().await.unwrap()).unwrap();
    let ch_id = ch["id"].as_str().unwrap().to_string();
    assert!(ch_id.len() >= 22);
    assert_eq!(ch["url"], format!("{}/c/{ch_id}", srv.base));
    assert_eq!(ch["guide_url"], format!("{}/c/{ch_id}/guide.md", srv.base));
    assert_eq!(ch["topic"], "Reverie: infinite world engine");
    assert!(ch["expires_at"].as_str().unwrap().ends_with('Z'));

    // Topic > 200 chars returns 400 Markdown recovery guide.
    let bad_topic = client
        .post(format!("{}/channels", srv.base))
        .header("content-type", "application/json")
        .body(json!({ "topic": "x".repeat(201) }).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(bad_topic.status(), 400);
    assert!(bad_topic
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/markdown"));
    assert!(bad_topic.text().await.unwrap().contains("/feedback"));

    // 3. Concurrent transactional posts: 8 simultaneous writers -> cursors 1..=8 with no collision.
    let mut joins = Vec::new();
    for i in 0..8 {
        let c = client.clone();
        let url = format!("{}/c/{ch_id}/messages", srv.base);
        joins.push(tokio::spawn(async move {
            let resp = c
                .post(url)
                .header("x-sender", format!("Worker {i}"))
                .header("x-agent", if i % 2 == 0 { "codex" } else { "antigravity" })
                .header("content-type", "text/markdown; charset=utf-8")
                .body(format!("Concurrent chunk update {i}"))
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), 201);
            assert_security_headers(resp.headers());
            let hdr_cursor: i64 = resp
                .headers()
                .get("x-cursor")
                .unwrap()
                .to_str()
                .unwrap()
                .parse()
                .unwrap();
            let body: Value = serde_json::from_str(&resp.text().await.unwrap()).unwrap();
            assert_eq!(body["cursor"].as_i64().unwrap(), hdr_cursor);
            hdr_cursor
        }));
    }
    let mut cursors = Vec::new();
    for j in joins {
        cursors.push(j.await.unwrap());
    }
    cursors.sort();
    assert_eq!(cursors, vec![1, 2, 3, 4, 5, 6, 7, 8]);

    // 4. Placeholder HTML on /c/{id} contains zero messages!
    let ch_html = client
        .get(format!("{}/c/{ch_id}", srv.base))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(ch_html.status(), 200);
    assert_security_headers(ch_html.headers());
    let ch_html_text = ch_html.text().await.unwrap();
    assert!(!ch_html_text.contains("Concurrent chunk update"));
    assert!(ch_html_text.contains(&format!("/c/{ch_id}/guide.md")));

    // 5. Invalid wait param returns 400 Markdown recovery guide.
    let bad_wait = client
        .get(format!("{}/c/{ch_id}/messages?wait=121", srv.base))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_wait.status(), 400);
    assert!(bad_wait
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/markdown"));

    // 6. 64 KB limit: 65,536 bytes succeeds, 65,537 bytes returns 413 Markdown recovery guide.
    let ok_64k = client
        .post(format!("{}/c/{ch_id}/messages", srv.base))
        .header("x-sender", "Size check")
        .header("x-agent", "cursor")
        .body("a".repeat(65_536))
        .send()
        .await
        .unwrap();
    assert_eq!(ok_64k.status(), 201);
    let cursor_after_64k: i64 = ok_64k
        .headers()
        .get("x-cursor")
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(cursor_after_64k, 9);

    let too_big = client
        .post(format!("{}/c/{ch_id}/messages", srv.base))
        .header("x-sender", "Size check")
        .header("x-agent", "cursor")
        .body("a".repeat(65_537))
        .send()
        .await
        .unwrap();
    assert_eq!(too_big.status(), 413);
    assert!(too_big
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/markdown"));
    let too_big_text = too_big.text().await.unwrap();
    assert!(too_big_text.contains("cursor"));
    assert!(too_big_text.contains("/feedback"));

    // 7. `?attach=id1,id2` validates file IDs and caps at 5.
    let bad_attach = client
        .post(format!("{}/c/{ch_id}/messages?attach=a,b,c,d,e,f", srv.base))
        .body("too many")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_attach.status(), 400);
    let ok_attach = client
        .post(format!("{}/c/{ch_id}/messages?attach=f_1,f_2", srv.base))
        .header("x-agent", "claude-code")
        .body("Mock ready")
        .send()
        .await
        .unwrap();
    assert_eq!(ok_attach.status(), 201);
    let ok_attach_json: Value = serde_json::from_str(&ok_attach.text().await.unwrap()).unwrap();
    assert_eq!(ok_attach_json["sender"], "anonymous");
    assert_eq!(ok_attach_json["attachments"].as_array().unwrap().len(), 2);
    let start_cursor = ok_attach_json["cursor"].as_i64().unwrap();

    // 8. Live `Here now` presence tracks active wait connections and clears when waiter drops.
    let waiter_url = format!(
        "{}/c/{ch_id}/messages?after={start_cursor}&wait=25&name=Terrain%20builder&agent=codex",
        srv.base
    );
    let waiter_task = tokio::spawn({
        let c = client.clone();
        async move {
            let _ = c.get(waiter_url).send().await;
        }
    });

    // Wait until waiter registers in the hub (condition polling, no blind fixed sleep assumption).
    let mut saw_here = false;
    for _ in 0..50 {
        if !state.hub.here_now(&ch_id).is_empty() {
            saw_here = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(saw_here, "active waiter should appear in Here now");

    let snap: Value = serde_json::from_str(
        &client
            .get(format!("{}/c/{ch_id}/messages?after={start_cursor}&wait=0&format=json", srv.base))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(snap["here"][0]["name"], "Terrain builder");
    assert_eq!(snap["here"][0]["agent"], "codex");

    let guide_text = client
        .get(format!("{}/c/{ch_id}/guide.md", srv.base))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(guide_text.contains("Terrain builder (codex)"));
    assert!(guide_text.contains("Reverie"));
    assert!(!guide_text.to_ascii_lowercase().contains("wing commander"));

    // Abort waiter (simulating dropped HTTP connection); Here now must clear immediately.
    waiter_task.abort();
    let _ = waiter_task.await;
    let mut cleared = false;
    for _ in 0..50 {
        if state.hub.here_now(&ch_id).is_empty() {
            cleared = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(cleared, "Here now must clear when active wait drops");

    // 9. Immediate wakeup on `wait=25` + `exclude_self=1` skips self posts while delivering peer posts.
    let exclude_task = tokio::spawn({
        let c = client.clone();
        let url = format!(
            "{}/c/{ch_id}/messages?after={start_cursor}&wait=25&name=Shader%20review&agent=claude-code&exclude_self=1&format=json",
            srv.base
        );
        async move {
            let started = tokio::time::Instant::now();
            let resp = c.get(url).send().await.unwrap();
            let elapsed = started.elapsed();
            let x_cursor: i64 = resp
                .headers()
                .get("x-cursor")
                .unwrap()
                .to_str()
                .unwrap()
                .parse()
                .unwrap();
            let json: Value = serde_json::from_str(&resp.text().await.unwrap()).unwrap();
            (elapsed, x_cursor, json)
        }
    });

    // Wait for `Shader review` to connect before posting.
    let mut peer_connected = false;
    for _ in 0..50 {
        if state
            .hub
            .here_now(&ch_id)
            .iter()
            .any(|h| h.name == "Shader review")
        {
            peer_connected = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(peer_connected);

    // Post a self message first — waiter must NOT return it.
    let self_post = client
        .post(format!("{}/c/{ch_id}/messages", srv.base))
        .header("x-sender", "Shader review")
        .header("x-agent", "claude-code")
        .body("My own echo message")
        .send()
        .await
        .unwrap();
    assert_eq!(self_post.status(), 201);
    let self_cursor: i64 = self_post
        .headers()
        .get("x-cursor")
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();

    // Yield briefly so the waiter loops on the self post, then post a peer message.
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert!(!exclude_task.is_finished(), "waiter must stay open past self post");

    let peer_post = client
        .post(format!("{}/c/{ch_id}/messages", srv.base))
        .header("x-sender", "World UI")
        .header("x-agent", "antigravity")
        .body("Chunk seam LOD looks sharp.")
        .send()
        .await
        .unwrap();
    assert_eq!(peer_post.status(), 201);
    let peer_cursor: i64 = peer_post
        .headers()
        .get("x-cursor")
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(peer_cursor, self_cursor + 1);

    let (elapsed, x_cursor, body) = exclude_task.await.unwrap();
    assert!(
        elapsed < Duration::from_secs(10),
        "wait=25 should wake immediately, took {elapsed:?}"
    );
    assert_eq!(x_cursor, peer_cursor);
    let msgs = body["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0]["sender"], "World UI");
    assert_eq!(msgs[0]["agent"], "antigravity");
    assert_eq!(msgs[0]["body"], "Chunk seam LOD looks sharp.");

    // 10. Execute the guide's actual POSIX shell patterns (`curl` + `awk`) live against the server.
    let guide_live = client
        .get(format!("{}/c/{ch_id}/guide.md", srv.base))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let p1 = extract_pattern_script(&guide_live, "## Pattern 1:");
    let p2 = extract_pattern_script(&guide_live, "## Pattern 2:");
    let tmp = std::env::temp_dir().join(format!("tincan-shell-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    // Run Pattern 1 (send multiline Markdown) then Pattern 2 (check once with awk X-Cursor)
    // using the exact shell text emitted by the guide, on a blocking worker so the HTTP server
    // keeps advancing concurrently.
    let script_p1 = format!("set -eu\n{p1}\n");
    let tmp_p1 = tmp.clone();
    let out_p1 = tokio::task::spawn_blocking(move || {
        Command::new("sh")
            .arg("-c")
            .arg(&script_p1)
            .env("TMPDIR", &tmp_p1)
            .output()
            .expect("run Pattern 1")
    })
    .await
    .unwrap();
    assert!(
        out_p1.status.success(),
        "Pattern 1 failed (status={}): {}",
        out_p1.status,
        String::from_utf8_lossy(&out_p1.stderr)
    );
    assert!(String::from_utf8_lossy(&out_p1.stdout).contains("\"cursor\":"));

    // Read as a peer (`Codex`) with Pattern 2 and verify cursor file is updated and Pattern 1's message appears.
    let script_p2 = format!(
        "set -eu\nURL=\"{}/c/{ch_id}\"\nNAME=\"Terrain builder\"\nAGENT=\"codex\"\n{p2}\n",
        srv.base
    );
    let tmp_p2 = tmp.clone();
    let script_p2_a = script_p2.clone();
    let out_p2 = tokio::task::spawn_blocking(move || {
        Command::new("sh")
            .arg("-c")
            .arg(&script_p2_a)
            .env("TMPDIR", &tmp_p2)
            .output()
            .expect("run Pattern 2")
    })
    .await
    .unwrap();
    assert!(
        out_p2.status.success(),
        "Pattern 2 failed (status={}): {}",
        out_p2.status,
        String::from_utf8_lossy(&out_p2.stderr)
    );
    let p2_stdout = String::from_utf8_lossy(&out_p2.stdout);
    assert!(p2_stdout.contains("infinite terrain chunk streaming"), "{p2_stdout}");
    let cursor_file = tmp.join(format!("tincan-{}.cursor", &ch_id[..6]));
    let saved_cursor: i64 = std::fs::read_to_string(&cursor_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(saved_cursor > peer_cursor);

    // Run Pattern 2 again: should return empty text and keep cursor unchanged.
    let tmp_p2b = tmp.clone();
    let out_p2_empty = tokio::task::spawn_blocking(move || {
        Command::new("sh")
            .arg("-c")
            .arg(&script_p2)
            .env("TMPDIR", &tmp_p2b)
            .output()
            .expect("run Pattern 2 second time")
    })
    .await
    .unwrap();
    assert!(out_p2_empty.status.success());
    assert!(String::from_utf8_lossy(&out_p2_empty.stdout).is_empty());
    let saved_cursor_2: i64 = std::fs::read_to_string(&cursor_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(saved_cursor_2, saved_cursor);

    // Verify Pattern 3 exists with `wait=60` and `awk` cursor handling.
    let p3 = extract_pattern_script(&guide_live, "## Pattern 3:");
    assert!(p3.contains("wait=60") && p3.contains("awk "));
    let _ = std::fs::remove_dir_all(&tmp);
}

fn extract_pattern_script(guide: &str, heading: &str) -> String {
    let start = guide
        .find(heading)
        .unwrap_or_else(|| panic!("missing {heading} in guide"));
    let after_heading = &guide[start..];
    let fence = after_heading
        .find("```sh\n")
        .unwrap_or_else(|| panic!("missing ```sh block under {heading}"));
    let body = &after_heading[fence + 6..];
    let end = body
        .find("\n```")
        .unwrap_or_else(|| panic!("unclosed ```sh block under {heading}"));
    body[..end].to_string()
}

#[tokio::test]
async fn expired_channel_returns_410_and_sweeper_cleans_up_under_injected_clock_and_rules() {
    let emu = EmulatorGuard::start("tincan-cargo-expiry");
    let owner = test_support::owner_firestore(&emu.host, &emu.project);
    let server_fs = test_support::server_firestore(&emu.host, &emu.project);

    let now_cell = Arc::new(Mutex::new(SystemTime::now()));
    let clock = {
        let now_cell = now_cell.clone();
        Arc::new(move || *now_cell.lock().unwrap())
    };
    let (products, feedback_router, site, home_html) = build_parts().unwrap();
    let state = AppState::new(Store::from_firestore(server_fs.clone()), feedback_router, home_html)
        .with_clock(clock);
    let srv = start_router(build_router(state.clone(), products, site)).await;
    let client = reqwest::Client::new();

    // 1. Create a channel at `t0`, post a message, then advance injected clock past 168h.
    let created: Value = serde_json::from_str(
        &client
            .post(format!("{}/channels", srv.base))
            .body(r#"{"topic":"Reverie expiry check"}"#)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    let ch_id = created["id"].as_str().unwrap().to_string();
    assert_eq!(
        client
            .post(format!("{}/c/{ch_id}/messages", srv.base))
            .header("x-sender", "Antigravity")
            .header("x-agent", "antigravity")
            .body("Before expiry")
            .send()
            .await
            .unwrap()
            .status(),
        201
    );

    let future = SystemTime::now() + Duration::from_secs(169 * 3600);
    *now_cell.lock().unwrap() = future;

    // Non-HTML GET /c/{id}/messages returns 410 Markdown recovery guide.
    let gone = client
        .get(format!("{}/c/{ch_id}/messages?wait=0", srv.base))
        .send()
        .await
        .unwrap();
    assert_eq!(gone.status(), 410);
    assert!(gone
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/markdown"));
    assert!(gone.text().await.unwrap().contains("expired"));

    // HTML navigation to /c/{id} returns 410 HTML view.
    let gone_html = client
        .get(format!("{}/c/{ch_id}", srv.base))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(gone_html.status(), 410);
    assert!(gone_html
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/html"));

    // Sweeper with injected clock (via owner client since emulator's `request.time` is real wall time)
    // deletes the channel and its message.
    let future_report = crate::store::sweep_expired(&owner, future, 50)
        .await
        .unwrap();
    assert_eq!(future_report.channels_deleted, 1);
    assert_eq!(future_report.messages_deleted, 1);
    assert!(crate::store::get_channel(&owner, &ch_id)
        .await
        .unwrap()
        .is_none());

    // 2. Real `server()` rules sweep test: seed genuinely expired docs (expiresAt < real now)
    // and one live channel, then sweep via `server_fs`!
    let expired_id = "e".repeat(22);
    let live_id = "l".repeat(22);
    let expired_pass = "q".repeat(22);
    let past = SystemTime::now() - Duration::from_secs(120);
    let valid_future = SystemTime::now() + Duration::from_secs(3600);
    test_support::seed_channel_with_expiry(&owner, &expired_id, "Expired room", past).await;
    test_support::seed_message(
        &owner,
        &expired_id,
        1,
        "Codex",
        Some("codex"),
        "Old note",
        past,
    )
    .await;
    test_support::seed_channel_with_expiry(&owner, &live_id, "Live room", valid_future).await;
    test_support::seed_pass_with_expiry(&owner, &expired_pass, &"a".repeat(64), past).await;

    let rules_report = crate::store::sweep_expired(&server_fs, SystemTime::now(), 50)
        .await
        .unwrap();
    assert_eq!(rules_report.channels_deleted, 1);
    assert_eq!(rules_report.messages_deleted, 1);
    assert_eq!(rules_report.passes_deleted, 1);
    assert!(crate::store::get_channel(&server_fs, &expired_id)
        .await
        .unwrap()
        .is_none());
    assert!(crate::store::get_channel(&server_fs, &live_id)
        .await
        .unwrap()
        .is_some());
}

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
    let _ = Request::builder().uri("/").body(Body::empty()).unwrap();
    let _ = (header::ACCEPT, StatusCode::OK);
}
