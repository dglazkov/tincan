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
use crate::store::{
    test_support, Store, DEFAULT_APP_ORIGIN, DEFAULT_SANDBOX_HOST, DEFAULT_SANDBOX_UPSTREAM_HOST,
};
use crate::uploads::{Uploads, CHANNEL_BLOB_PREFIX};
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
    let uploads = Uploads::from_storage(test_support::owner_storage(&emu.host, &emu.project));
    let sandbox = store.sandbox_router_with_host(
        DEFAULT_SANDBOX_HOST,
        vec![DEFAULT_APP_ORIGIN.to_string()],
        &uploads,
        CHANNEL_BLOB_PREFIX,
    );
    let state = AppState::new(
        store,
        uploads,
        DEFAULT_SANDBOX_HOST.to_string(),
        sandbox,
        feedback_router,
        home_html,
    );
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
    assert_eq!(
        root_md.headers().get("vary").unwrap(),
        "Accept, Accept-Encoding"
    );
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
    assert!(root_html_text.contains("Share the link with people and agents"));
    assert!(!root_html_text.contains("Paste the link to your agents"));
    assert!(!root_html_text.contains("Invite your agents"));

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
    assert!(ch_html_text.contains("Invite people and agents"));
    assert!(!ch_html_text.contains("Invite your agents"));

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

    // 7. `?attach=id1,id2` validates file IDs, caps at 5, rejects missing IDs, and resolves uploaded files.
    let bad_attach = client
        .post(format!("{}/c/{ch_id}/messages?attach=a,b,c,d,e,f", srv.base))
        .body("too many")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_attach.status(), 400);
    let missing_attach = client
        .post(format!("{}/c/{ch_id}/messages?attach=f_missing", srv.base))
        .body("missing")
        .send()
        .await
        .unwrap();
    assert_eq!(missing_attach.status(), 404);
    let f1 = client
        .post(format!("{}/c/{ch_id}/files?filename=a.txt&format=id", srv.base))
        .header("content-type", "text/plain")
        .body("alpha")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let f2 = client
        .post(format!("{}/c/{ch_id}/files?filename=b.html&format=id", srv.base))
        .header("content-type", "text/html")
        .body("<h1>Reverie</h1>")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let ok_attach = client
        .post(format!("{}/c/{ch_id}/messages?attach={f1},{f2}", srv.base))
        .header("x-agent", "claude-code")
        .body("Mock ready")
        .send()
        .await
        .unwrap();
    assert_eq!(ok_attach.status(), 201);
    let ok_attach_json: Value = serde_json::from_str(&ok_attach.text().await.unwrap()).unwrap();
    assert_eq!(ok_attach_json["sender"], "anonymous");
    let atts = ok_attach_json["attachments"].as_array().unwrap();
    assert_eq!(atts.len(), 2);
    assert_eq!(atts[0]["id"], f1);
    assert_eq!(atts[0]["filename"], "a.txt");
    assert_eq!(atts[0]["size"], 5);
    assert!(atts[0]["preview_url"].is_null());
    assert_eq!(atts[1]["id"], f2);
    assert_eq!(atts[1]["filename"], "b.html");
    assert_eq!(
        atts[1]["preview_url"],
        format!("{}/c/{ch_id}/files/{f2}/preview", srv.base)
    );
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
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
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
    let after_p1: Value = serde_json::from_str(
        &client
            .get(format!("{}/c/{ch_id}/messages?after=0&wait=0&format=json", srv.base))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(after_p1["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["body"].as_str().unwrap_or("").contains("infinite terrain chunk streaming")));

    // Read as a peer (`Terrain builder`, `codex`) with self-contained Pattern 2 and verify
    // per-agent cursor file is updated and Pattern 1's message appears.
    let script_p2 = format!("set -eu\n{p2}\n");
    let tmp_p2 = tmp.clone();
    let script_p2_a = script_p2.clone();
    let out_p2 = tokio::task::spawn_blocking(move || {
        Command::new("sh")
            .arg("-c")
            .arg(&script_p2_a)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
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
    let cursor_prefix = format!("tincan-{}-codex-", &ch_id[..6]);
    let cursor_file = std::fs::read_dir(&tmp)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            name.starts_with(&cursor_prefix) && name.ends_with(".cursor")
        })
        .expect("per-agent codex cursor file exists");
    let saved_cursor: i64 = std::fs::read_to_string(&cursor_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(saved_cursor > peer_cursor);

    // Run Pattern 2 again: prints local `(no new messages)` and keeps cursor unchanged.
    let tmp_p2b = tmp.clone();
    let out_p2_empty = tokio::task::spawn_blocking(move || {
        Command::new("sh")
            .arg("-c")
            .arg(&script_p2)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("TMPDIR", &tmp_p2b)
            .output()
            .expect("run Pattern 2 second time")
    })
    .await
    .unwrap();
    assert!(out_p2_empty.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out_p2_empty.stdout).trim(),
        "(no new messages)"
    );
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
    let store = Store::from_firestore(server_fs.clone());
    let uploads = Uploads::from_storage(test_support::owner_storage(&emu.host, &emu.project));
    let sandbox = store.sandbox_router_with_host(
        DEFAULT_SANDBOX_HOST,
        vec![DEFAULT_APP_ORIGIN.to_string()],
        &uploads,
        CHANNEL_BLOB_PREFIX,
    );
    let state = AppState::new(
        store,
        uploads.clone(),
        DEFAULT_SANDBOX_HOST.to_string(),
        sandbox,
        feedback_router,
        home_html,
    )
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
    test_support::seed_file(
        &owner,
        &expired_id,
        "f_old",
        &"b".repeat(64),
        "old.html",
        "text/html",
        12,
        past,
    )
    .await;
    test_support::seed_channel_with_expiry(&owner, &live_id, "Live room", valid_future).await;
    test_support::seed_pass_with_expiry(&owner, &expired_pass, &"a".repeat(64), past).await;

    let live_pass = "w".repeat(22);
    test_support::seed_pass_with_expiry(&owner, &live_pass, &"c".repeat(64), valid_future).await;
    let live_delete_err = test_support::try_delete_pass(&server_fs, &live_pass)
        .await
        .expect_err("deleting a live pass must fail under firestore.rules");
    assert!(
        live_delete_err.is_forbidden(),
        "expected 403 deleting live pass, got {live_delete_err:?}"
    );

    let rules_report = crate::store::sweep_expired(&server_fs, SystemTime::now(), 50)
        .await
        .unwrap();
    assert_eq!(rules_report.channels_deleted, 1);
    assert_eq!(rules_report.messages_deleted, 1);
    assert_eq!(rules_report.files_deleted, 1);
    assert_eq!(rules_report.passes_deleted, 1);
    assert!(crate::store::get_channel(&server_fs, &expired_id)
        .await
        .unwrap()
        .is_none());
    assert!(crate::store::get_file(&server_fs, &expired_id, "f_old")
        .await
        .unwrap()
        .is_none());
    assert!(crate::store::get_channel(&server_fs, &live_id)
        .await
        .unwrap()
        .is_some());
    assert!(crate::store::get_sandbox_pass(&server_fs, &live_pass)
        .await
        .unwrap()
        .is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn attachments_sandbox_preview_pattern4_and_blob_pruning() {
    let emu = EmulatorGuard::start("tincan-cargo-files");
    let owner = test_support::owner_firestore(&emu.host, &emu.project);
    let server_fs = test_support::server_firestore(&emu.host, &emu.project);
    let (state, products, site) = make_server_state(&emu);
    let uploads = state.uploads.clone();
    let srv = start_router(build_router(state, products, site)).await;
    let client = reqwest::Client::new();

    // Create channel.
    let ch: Value = serde_json::from_str(
        &client
            .post(format!("{}/channels", srv.base))
            .header("content-type", "application/json")
            .body(r#"{"topic":"Reverie: world inspector mock"}"#)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    let ch_id = ch["id"].as_str().unwrap().to_string();

    // 1. Upload HTML mock via format=json and verify d-wire-contracts fields.
    let html_bytes = b"<!doctype html><html><body><h1>Reverie World Inspector</h1><script>document.body.dataset.ran='1'</script></body></html>";
    let up_json_resp = client
        .post(format!(
            "{}/c/{ch_id}/files?filename=../dir/world-inspector.html&format=json",
            srv.base
        ))
        .header("x-sender", "Terrain builder")
        .header("x-agent", "codex")
        .header("content-type", "text/html; charset=utf-8")
        .body(html_bytes.to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(up_json_resp.status(), 201);
    assert_security_headers(up_json_resp.headers());
    let up_json: Value = serde_json::from_str(&up_json_resp.text().await.unwrap()).unwrap();
    let html_id = up_json["id"].as_str().unwrap().to_string();
    let html_sha = up_json["sha256"].as_str().unwrap().to_string();
    assert_eq!(up_json["filename"], "world-inspector.html");
    assert_eq!(up_json["content_type"], "text/html");
    assert_eq!(up_json["size"], html_bytes.len());
    assert_eq!(
        up_json["download_url"],
        format!("{}/c/{ch_id}/files/{html_id}", srv.base)
    );
    assert_eq!(
        up_json["preview_url"],
        format!("{}/c/{ch_id}/files/{html_id}/preview", srv.base)
    );

    // 2. Download raw HTML bytes with attachment disposition and nosniff.
    let dl_html = client
        .get(format!("{}/c/{ch_id}/files/{html_id}", srv.base))
        .send()
        .await
        .unwrap();
    assert_eq!(dl_html.status(), 200);
    assert_security_headers(dl_html.headers());
    assert_eq!(
        dl_html.headers().get("content-disposition").unwrap(),
        "attachment; filename=\"world-inspector.html\""
    );
    assert_eq!(dl_html.bytes().await.unwrap().as_ref(), html_bytes);

    // 3. Upload safe PNG (inline) and SVG (attachment); preview fails 400 on non-HTML.
    let png_bytes = b"\x89PNG\r\n\x1a\nfake-png";
    let png_id = client
        .post(format!("{}/c/{ch_id}/files?filename=chunk.png&format=id", srv.base))
        .header("content-type", "image/png")
        .body(png_bytes.to_vec())
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let dl_png = client
        .get(format!("{}/c/{ch_id}/files/{png_id}", srv.base))
        .send()
        .await
        .unwrap();
    assert_eq!(dl_png.status(), 200);
    assert_security_headers(dl_png.headers());
    assert_eq!(
        dl_png.headers().get("content-disposition").unwrap(),
        "inline; filename=\"chunk.png\""
    );
    assert_eq!(
        client
            .post(format!("{}/c/{ch_id}/files/{png_id}/preview", srv.base))
            .send()
            .await
            .unwrap()
            .status(),
        400
    );

    let svg_id = client
        .post(format!("{}/c/{ch_id}/files?filename=icon.svg&format=id", srv.base))
        .header("content-type", "image/svg+xml")
        .body("<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let dl_svg = client
        .get(format!("{}/c/{ch_id}/files/{svg_id}", srv.base))
        .send()
        .await
        .unwrap();
    assert_eq!(dl_svg.status(), 200);
    assert_eq!(
        dl_svg.headers().get("content-disposition").unwrap(),
        "attachment; filename=\"icon.svg\""
    );

    // 4. Reject >16 MiB upload with 413 Markdown recovery guide, and empty upload with 400.
    let empty_resp = client
        .post(format!("{}/c/{ch_id}/files?filename=empty.txt", srv.base))
        .body(Vec::<u8>::new())
        .send()
        .await
        .unwrap();
    assert_eq!(empty_resp.status(), 400);

    let too_big_out = tokio::task::spawn_blocking({
        let url = format!("{}/c/{ch_id}/files?filename=huge.bin", srv.base);
        let tmp_file = std::env::temp_dir().join(format!("tincan-huge-{}.bin", std::process::id()));
        std::fs::write(&tmp_file, vec![0u8; 16 * 1024 * 1024 + 1]).unwrap();
        move || {
            let out = Command::new("curl")
                .args([
                    "-sS",
                    "-i",
                    "-X",
                    "POST",
                    "-H",
                    "Content-Type: application/octet-stream",
                    "--data-binary",
                    &format!("@{}", tmp_file.display()),
                    &url,
                ])
                .output()
                .expect("curl huge.bin");
            let _ = std::fs::remove_file(&tmp_file);
            out
        }
    })
    .await
    .unwrap();
    let too_big_raw = String::from_utf8_lossy(&too_big_out.stdout);
    let too_big_lower = too_big_raw.to_ascii_lowercase();
    assert!(
        too_big_raw.contains(" 413 ") && too_big_lower.contains("text/markdown"),
        "expected 413 Markdown from curl (status={}): {too_big_raw}\nstderr={}",
        too_big_out.status,
        String::from_utf8_lossy(&too_big_out.stderr)
    );
    assert!(too_big_raw.contains("16 MiB"), "{too_big_raw}");
    assert!(too_big_raw.contains("cursor"), "{too_big_raw}");
    assert!(too_big_raw.contains("/feedback"), "{too_big_raw}");

    // 5. Mint sandbox preview via POST /c/{id}/files/{fileId}/preview.
    let prev_resp = client
        .post(format!("{}/c/{ch_id}/files/{html_id}/preview", srv.base))
        .send()
        .await
        .unwrap();
    assert_eq!(prev_resp.status(), 200);
    assert_security_headers(prev_resp.headers());
    let prev: Value = serde_json::from_str(&prev_resp.text().await.unwrap()).unwrap();
    let preview_url = prev["url"].as_str().unwrap();
    let prefix = format!("https://{DEFAULT_SANDBOX_HOST}/v/");
    assert!(
        preview_url.starts_with(&prefix),
        "unexpected preview_url: {preview_url}"
    );
    let pass_id = preview_url.strip_prefix(&prefix).unwrap().to_string();
    assert!(prev["expires_at"].as_str().unwrap().ends_with('Z'));

    // 6. Live pass delete fails 403 under firestore.rules.
    let live_pass_del = test_support::try_delete_pass(&server_fs, &pass_id)
        .await
        .expect_err("live pass delete must fail");
    assert!(live_pass_del.is_forbidden(), "got {live_pass_del:?}");

    // 7. Serve /v/{pass} on sandboxHost -> 200 with CSP sandbox allow-scripts.
    let ok_sandbox = client
        .get(format!("{}/v/{pass_id}", srv.base))
        .header("host", DEFAULT_SANDBOX_HOST)
        .send()
        .await
        .unwrap();
    let ok_status = ok_sandbox.status();
    if ok_status != 200 {
        let body = ok_sandbox.text().await.unwrap();
        panic!("expected 200 on sandboxHost, got {ok_status}: {body}");
    }
    let csp = ok_sandbox
        .headers()
        .get("content-security-policy")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(csp.contains("sandbox allow-scripts"), "{csp}");
    assert!(
        csp.contains(&format!("frame-ancestors {DEFAULT_APP_ORIGIN}")),
        "{csp}"
    );
    assert_eq!(
        ok_sandbox.headers().get("x-content-type-options").unwrap(),
        "nosniff"
    );
    assert_eq!(ok_sandbox.bytes().await.unwrap().as_ref(), html_bytes);

    // 8. Firebase Hosting rewrite (Cloud Run Host + X-Forwarded-Host: sandboxHost) -> 200;
    // direct Cloud Run Host without X-Forwarded-Host -> 403;
    // tincan.lab.glazkov.ai (even with spoofed X-Forwarded-Host) -> 403.
    let via_hosting = client
        .get(format!("{}/v/{pass_id}", srv.base))
        .header("host", DEFAULT_SANDBOX_UPSTREAM_HOST)
        .header("x-forwarded-host", DEFAULT_SANDBOX_HOST)
        .send()
        .await
        .unwrap();
    assert_eq!(via_hosting.status(), 200);
    assert!(via_hosting
        .headers()
        .get("content-security-policy")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("sandbox allow-scripts"));

    let run_host_no_xfh = client
        .get(format!("{}/v/{pass_id}", srv.base))
        .header("host", DEFAULT_SANDBOX_UPSTREAM_HOST)
        .send()
        .await
        .unwrap();
    assert_eq!(run_host_no_xfh.status(), 403);

    let wrong_host = client
        .get(format!("{}/v/{pass_id}", srv.base))
        .header("host", "tincan.lab.glazkov.ai")
        .header("x-forwarded-host", DEFAULT_SANDBOX_HOST)
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_host.status(), 403);

    // 9. Run Pattern 4 literally from GET /c/{id}/guide.md with sh + curl!
    let guide_live = client
        .get(format!("{}/c/{ch_id}/guide.md", srv.base))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let p4 = extract_pattern_script(&guide_live, "## Pattern 4:");
    let tmp = std::env::temp_dir().join(format!("tincan-p4-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let mock_path = tmp.join("world-inspector.html");
    std::fs::write(&mock_path, html_bytes).unwrap();
    let script_p4 = format!("set -eu\n{p4}\n");
    let tmp_p4 = tmp.clone();
    let out_p4 = tokio::task::spawn_blocking(move || {
        Command::new("sh")
            .arg("-c")
            .arg(&script_p4)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("TMPDIR", &tmp_p4)
            .current_dir(&tmp_p4)
            .output()
            .expect("run Pattern 4")
    })
    .await
    .unwrap();
    let _ = std::fs::remove_dir_all(&tmp);
    assert!(
        out_p4.status.success(),
        "Pattern 4 failed (status={}): {}",
        out_p4.status,
        String::from_utf8_lossy(&out_p4.stderr)
    );
    let msgs_after_p4: Value = serde_json::from_str(
        &client
            .get(format!("{}/c/{ch_id}/messages?after=0&wait=0&format=json", srv.base))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    let last_msg = msgs_after_p4["messages"].as_array().unwrap().last().unwrap();
    let p4_atts = last_msg["attachments"].as_array().unwrap();
    assert_eq!(p4_atts.len(), 1);
    assert_eq!(p4_atts[0]["filename"], "world-inspector.html");
    assert_eq!(p4_atts[0]["content_type"], "text/html");
    assert_eq!(p4_atts[0]["size"], html_bytes.len());

    // Confirm GET /c/{id}/messages?format=text formats attachment metadata cleanly.
    let msgs_text = client
        .get(format!("{}/c/{ch_id}/messages?after=0&wait=0&format=text", srv.base))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(msgs_text.contains("Attachment: world-inspector.html ("), "{msgs_text}");
    assert!(msgs_text.contains("text/html"), "{msgs_text}");

    // 10. File count cap (100 files) returns 409 Conflict.
    let full_ch = "m".repeat(22);
    test_support::seed_channel_with_expiry(
        &owner,
        &full_ch,
        "Full files room",
        SystemTime::now() + Duration::from_secs(3600),
    )
    .await;
    test_support::set_channel_file_count(&owner, &full_ch, 100).await;
    let over_cap = client
        .post(format!("{}/c/{full_ch}/files?filename=extra.txt", srv.base))
        .body("overflow")
        .send()
        .await
        .unwrap();
    assert_eq!(over_cap.status(), 409);

    // 11. Blob pruning with grace window + keeping blobs referenced by live passes across channel expiry.
    let orphan_blob = uploads
        .upload_channel_blob(b"orphan Reverie shader cache", "application/octet-stream")
        .await
        .unwrap();
    let live_pass_only_sha = uploads
        .upload_channel_blob(b"<html><body>Live pass survives</body></html>", "text/html")
        .await
        .unwrap()
        .sha256;
    let expired_ch = "e".repeat(22);
    let real_now = SystemTime::now();
    test_support::seed_channel_with_expiry(
        &owner,
        &expired_ch,
        "Expiring with live pass",
        real_now + Duration::from_secs(168 * 3600),
    )
    .await;
    test_support::seed_file(
        &owner,
        &expired_ch,
        "f_keep",
        &live_pass_only_sha,
        "survives.html",
        "text/html",
        44,
        real_now,
    )
    .await;
    let surviving_pass = "s".repeat(22);
    test_support::seed_pass_with_expiry(
        &owner,
        &surviving_pass,
        &live_pass_only_sha,
        real_now + Duration::from_secs(175 * 3600),
    )
    .await;
    let expiring_pass = "x".repeat(22);
    test_support::seed_pass_with_expiry(
        &owner,
        &expiring_pass,
        &orphan_blob.sha256,
        real_now + Duration::from_secs(100 * 3600),
    )
    .await;

    // Inside grace window (30s after upload): orphan blob is kept even if unreferenced.
    let grace_live = std::collections::HashSet::from([html_sha.clone(), live_pass_only_sha.clone()]);
    let grace_report = uploads
        .prune_unreferenced_at(&grace_live, 3600, real_now + Duration::from_secs(30))
        .await
        .unwrap();
    assert!(grace_report.deleted.is_empty(), "{grace_report:?}");
    assert!(uploads
        .download_channel_blob(&orphan_blob.sha256)
        .await
        .unwrap()
        .is_some());

    // Advance injected clock past 168h: sweep removes expired channel, its file doc, and expiring_pass,
    // keeps surviving_pass; pruning keeps live_pass_only_sha and deletes orphan_blob!
    let future = real_now + Duration::from_secs(169 * 3600);
    let _ = crate::store::sweep_expired(&owner, future, 50).await.unwrap();
    let live_hashes = crate::store::list_live_blob_hashes(&owner, future)
        .await
        .unwrap();
    assert!(live_hashes.contains(&live_pass_only_sha));
    assert!(!live_hashes.contains(&orphan_blob.sha256));
    let prune_report = uploads
        .prune_unreferenced_at(&live_hashes, 3600, future)
        .await
        .unwrap();
    assert!(
        prune_report
            .deleted
            .contains(&format!("{CHANNEL_BLOB_PREFIX}/{}", orphan_blob.sha256)),
        "{prune_report:?}"
    );
    assert!(uploads
        .download_channel_blob(&orphan_blob.sha256)
        .await
        .unwrap()
        .is_none());
    assert!(uploads
        .download_channel_blob(&live_pass_only_sha)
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

fn assert_script_version(headers: &reqwest::header::HeaderMap) {
    assert_eq!(
        headers
            .get("x-tincan-script-version")
            .and_then(|v| v.to_str().ok()),
        Some(crate::script::SCRIPT_VERSION),
        "missing or wrong X-TinCan-Script-Version header"
    );
}

fn make_server_state_with_clock(
    emu: &EmulatorGuard,
    clock: crate::channel::Clock,
) -> (AppState, Arc<product::Products>, Arc<server::Site>) {
    let (state, products, site) = make_server_state(emu);
    let state = state
        .with_clock(clock)
        .with_create_limiter(Arc::new(ClientLimiter::new(120, 100)));
    (state, products, site)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn presence_join_leave_restart_idempotency_stale_refresh_and_script_version() {
    let emu = EmulatorGuard::start("tincan-cargo-presence");
    let owner = test_support::owner_firestore(&emu.host, &emu.project);
    // Start 1 hour behind wall time so forward clock advances stay inside Firestore's real-time
    // `expiresAt <= request.time + 168h` rule without weakening production code.
    let t0 = SystemTime::now() - Duration::from_secs(3600);
    let now_cell = Arc::new(Mutex::new(t0));
    let clock: crate::channel::Clock = {
        let now_cell = now_cell.clone();
        Arc::new(move || *now_cell.lock().unwrap())
    };
    let (state1, products1, site1) = make_server_state_with_clock(&emu, clock.clone());
    let srv1 = start_router(build_router(state1.clone(), products1, site1)).await;
    let client = reqwest::Client::new();

    // Script version stamped across /, /llms.txt, /channels, and error responses.
    let root_md = client
        .get(&srv1.base)
        .header("accept", "*/*")
        .send()
        .await
        .unwrap();
    assert_eq!(root_md.status(), 200);
    assert_script_version(root_md.headers());

    let root_html = client
        .get(&srv1.base)
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(root_html.status(), 200);
    assert_script_version(root_html.headers());

    let llms = client
        .get(format!("{}/llms.txt", srv1.base))
        .send()
        .await
        .unwrap();
    assert_eq!(llms.status(), 200);
    assert_script_version(llms.headers());

    let not_found_md = client
        .get(format!("{}/missing-route", srv1.base))
        .send()
        .await
        .unwrap();
    assert_eq!(not_found_md.status(), 404);
    assert_script_version(not_found_md.headers());

    let not_found_html = client
        .get(format!("{}/missing-route", srv1.base))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(not_found_html.status(), 404);
    assert_script_version(not_found_html.headers());

    // Local /feedback (never production!) also carries X-TinCan-Script-Version.
    let fb = client
        .post(format!("{}/feedback", srv1.base))
        .header("x-agent", "antigravity")
        .body("Synthetic local feedback check for script version header.")
        .send()
        .await
        .unwrap();
    assert_script_version(fb.headers());

    let created_resp = client
        .post(format!("{}/channels", srv1.base))
        .header("content-type", "application/json")
        .body(r#"{"topic":"Reverie: IRC presence check"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(created_resp.status(), 201);
    assert_script_version(created_resp.headers());
    let created: Value = serde_json::from_str(&created_resp.text().await.unwrap()).unwrap();
    let ch_id = created["id"].as_str().unwrap().to_string();

    // Missing X-Sender -> 400 Markdown recovery guide (even when Accept: text/html, because /join is an API path).
    let missing_sender = client
        .post(format!("{}/c/{ch_id}/join", srv1.base))
        .header("accept", "text/html")
        .header("x-agent", "codex")
        .send()
        .await
        .unwrap();
    assert_eq!(missing_sender.status(), 400);
    assert_script_version(missing_sender.headers());
    assert!(missing_sender
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/markdown"));
    assert!(missing_sender.text().await.unwrap().contains("X-Sender"));

    // Invalid X-Agent, oversized note (413), and invalid UTF-8 (400) rejected cleanly.
    let bad_agent = client
        .post(format!("{}/c/{ch_id}/join", srv1.base))
        .header("x-sender", "Terrain builder")
        .header("x-agent", "Codex")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_agent.status(), 400);
    assert_script_version(bad_agent.headers());

    let long_note = client
        .post(format!("{}/c/{ch_id}/join", srv1.base))
        .header("x-sender", "Terrain builder")
        .header("x-agent", "codex")
        .body("n".repeat(501))
        .send()
        .await
        .unwrap();
    assert_eq!(long_note.status(), 413);
    assert_script_version(long_note.headers());

    let bad_utf8 = client
        .post(format!("{}/c/{ch_id}/join", srv1.base))
        .header("x-sender", "Terrain builder")
        .header("x-agent", "codex")
        .body(vec![0xffu8, 0xfe, 0xfd])
        .send()
        .await
        .unwrap();
    assert_eq!(bad_utf8.status(), 400);

    // Multiline join note normalizes to single line and returns 201 with X-Cursor + already_joined: false.
    let join_resp = client
        .post(format!("{}/c/{ch_id}/join", srv1.base))
        .header("x-sender", "Terrain builder")
        .header("x-agent", "codex")
        .body("working on\r\nchunk seams\n")
        .send()
        .await
        .unwrap();
    assert_eq!(join_resp.status(), 201);
    assert_security_headers(join_resp.headers());
    assert_script_version(join_resp.headers());
    let join_cursor_hdr: i64 = join_resp
        .headers()
        .get("x-cursor")
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let join_json: Value = serde_json::from_str(&join_resp.text().await.unwrap()).unwrap();
    assert_eq!(join_json["cursor"], join_cursor_hdr);
    assert_eq!(join_json["id"], join_cursor_hdr.to_string());
    assert_eq!(join_json["kind"], "join");
    assert_eq!(join_json["sender"], "Terrain builder");
    assert_eq!(join_json["agent"], "codex");
    assert_eq!(join_json["body"], "working on chunk seams");
    assert_eq!(join_json["already_joined"], false);
    let initial_created_at = join_json["created_at"].as_str().unwrap().to_string();

    // Steady Here now across wake-on-exit gaps (zero open waiters in ChannelHub).
    assert!(state1.hub.here_now(&ch_id).is_empty());
    let ch_md_resp = client
        .get(format!("{}/c/{ch_id}", srv1.base))
        .header("accept", "text/markdown")
        .send()
        .await
        .unwrap();
    assert_eq!(ch_md_resp.status(), 200);
    assert_script_version(ch_md_resp.headers());
    assert!(ch_md_resp
        .text()
        .await
        .unwrap()
        .contains("Terrain builder (codex)"));

    let ch_html_resp = client
        .get(format!("{}/c/{ch_id}", srv1.base))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(ch_html_resp.status(), 200);
    assert_script_version(ch_html_resp.headers());

    let guide_resp = client
        .get(format!("{}/c/{ch_id}/guide.md", srv1.base))
        .send()
        .await
        .unwrap();
    assert_eq!(guide_resp.status(), 200);
    assert_script_version(guide_resp.headers());
    assert!(guide_resp
        .text()
        .await
        .unwrap()
        .contains("Terrain builder (codex)"));

    let snap_resp = client
        .get(format!("{}/c/{ch_id}/messages?after=0&wait=0&format=json", srv1.base))
        .send()
        .await
        .unwrap();
    assert_eq!(snap_resp.status(), 200);
    assert_script_version(snap_resp.headers());
    let snap: Value = serde_json::from_str(&snap_resp.text().await.unwrap()).unwrap();
    assert_eq!(snap["here"][0]["name"], "Terrain builder");
    assert_eq!(snap["here"][0]["agent"], "codex");
    assert_eq!(snap["messages"][0]["kind"], "join");

    // Simulate server restart with a brand-new AppState + empty ChannelHub.
    drop(srv1);
    *now_cell.lock().unwrap() = t0 + Duration::from_secs(30);
    let (state2, products2, site2) = make_server_state_with_clock(&emu, clock.clone());
    let srv2 = start_router(build_router(state2.clone(), products2, site2)).await;

    // Duplicate join survives restart: 200 OK, already_joined: true, same joinCursor/created_at/joinBody.
    let dup_resp = client
        .post(format!("{}/c/{ch_id}/join", srv2.base))
        .header("x-sender", "Terrain builder")
        .header("x-agent", "codex")
        .body("different note ignored")
        .send()
        .await
        .unwrap();
    assert_eq!(dup_resp.status(), 200);
    assert_script_version(dup_resp.headers());
    assert_eq!(
        dup_resp.headers().get("x-cursor").unwrap().to_str().unwrap(),
        join_cursor_hdr.to_string()
    );
    let dup_json: Value = serde_json::from_str(&dup_resp.text().await.unwrap()).unwrap();
    assert_eq!(dup_json["cursor"], join_cursor_hdr);
    assert_eq!(dup_json["id"], join_cursor_hdr.to_string());
    assert_eq!(dup_json["kind"], "join");
    assert_eq!(dup_json["body"], "working on chunk seams");
    assert_eq!(dup_json["created_at"], initial_created_at);
    assert_eq!(dup_json["already_joined"], true);

    let key = crate::store::member_key("Terrain builder", Some("codex"));
    let t_dup_ms = crate::store::system_time_to_ms(t0 + Duration::from_secs(30));
    let ch_after_dup = crate::store::get_channel(&owner, &ch_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ch_after_dup.members[&key].last_seen_ms, t_dup_ms);

    // Poll at +30s since last refresh (< 60s): lastSeenMs must NOT be rewritten.
    *now_cell.lock().unwrap() = t0 + Duration::from_secs(60);
    let fresh_poll = client
        .get(format!(
            "{}/c/{ch_id}/messages?after={join_cursor_hdr}&wait=0&name=Terrain%20builder&agent=codex",
            srv2.base
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(fresh_poll.status(), 200);
    let ch_no_refresh = crate::store::get_channel(&owner, &ch_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ch_no_refresh.members[&key].last_seen_ms, t_dup_ms);

    // Poll at +60s since last refresh (>= 60s): stale-read refresh updates lastSeenMs.
    let t_stale = t0 + Duration::from_secs(90);
    *now_cell.lock().unwrap() = t_stale;
    let stale_poll = client
        .get(format!(
            "{}/c/{ch_id}/messages?after={join_cursor_hdr}&wait=0&name=Terrain%20builder&agent=codex",
            srv2.base
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(stale_poll.status(), 200);
    let ch_refreshed = crate::store::get_channel(&owner, &ch_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        ch_refreshed.members[&key].last_seen_ms,
        crate::store::system_time_to_ms(t_stale)
    );

    // Send message only 20s later (< 60s): in-transaction refresh updates lastSeenMs at zero extra write cost.
    let t_send = t0 + Duration::from_secs(110);
    *now_cell.lock().unwrap() = t_send;
    let msg_resp = client
        .post(format!("{}/c/{ch_id}/messages", srv2.base))
        .header("x-sender", "Terrain builder")
        .header("x-agent", "codex")
        .body("Chunk LOD update")
        .send()
        .await
        .unwrap();
    assert_eq!(msg_resp.status(), 201);
    assert_script_version(msg_resp.headers());
    let msg_json: Value = serde_json::from_str(&msg_resp.text().await.unwrap()).unwrap();
    assert_eq!(msg_json["kind"], "message");
    let ch_after_send = crate::store::get_channel(&owner, &ch_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        ch_after_send.members[&key].last_seen_ms,
        crate::store::system_time_to_ms(t_send)
    );

    // Upload file only 20s later (< 60s): in-transaction refresh updates lastSeenMs at zero extra write cost.
    let t_upload = t0 + Duration::from_secs(130);
    *now_cell.lock().unwrap() = t_upload;
    let up_resp = client
        .post(format!("{}/c/{ch_id}/files?filename=lod.txt&format=id", srv2.base))
        .header("x-sender", "Terrain builder")
        .header("x-agent", "codex")
        .header("content-type", "text/plain")
        .body("lod data")
        .send()
        .await
        .unwrap();
    assert_eq!(up_resp.status(), 201);
    let ch_after_upload = crate::store::get_channel(&owner, &ch_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        ch_after_upload.members[&key].last_seen_ms,
        crate::store::system_time_to_ms(t_upload)
    );

    // Leave after simulated restart (fresh AppState #3) removes member and records kind: "leave".
    drop(srv2);
    let t_leave = t0 + Duration::from_secs(140);
    *now_cell.lock().unwrap() = t_leave;
    let (state3, products3, site3) = make_server_state_with_clock(&emu, clock.clone());
    let srv3 = start_router(build_router(state3, products3, site3)).await;

    let leave_missing = client
        .post(format!("{}/c/{ch_id}/leave", srv3.base))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(leave_missing.status(), 400);
    assert_script_version(leave_missing.headers());
    assert!(leave_missing
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/markdown"));

    let leave_resp = client
        .post(format!("{}/c/{ch_id}/leave", srv3.base))
        .header("x-sender", "Terrain builder")
        .header("x-agent", "codex")
        .body("done\nfor now")
        .send()
        .await
        .unwrap();
    assert_eq!(leave_resp.status(), 201);
    assert_security_headers(leave_resp.headers());
    assert_script_version(leave_resp.headers());
    let leave_cursor: i64 = leave_resp
        .headers()
        .get("x-cursor")
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let leave_json: Value = serde_json::from_str(&leave_resp.text().await.unwrap()).unwrap();
    assert_eq!(leave_json["cursor"], leave_cursor);
    assert_eq!(leave_json["id"], leave_cursor.to_string());
    assert_eq!(leave_json["kind"], "leave");
    assert_eq!(leave_json["body"], "done for now");

    let ch_after_leave = crate::store::get_channel(&owner, &ch_id)
        .await
        .unwrap()
        .unwrap();
    assert!(ch_after_leave.members.is_empty());

    // Leaving again even when not in members still records an explicit sign-off.
    let second_leave = client
        .post(format!("{}/c/{ch_id}/leave", srv3.base))
        .header("x-sender", "Dimitri")
        .send()
        .await
        .unwrap();
    assert_eq!(second_leave.status(), 201);
    let second_leave_json: Value = serde_json::from_str(&second_leave.text().await.unwrap()).unwrap();
    assert_eq!(second_leave_json["kind"], "leave");
    assert!(second_leave_json["agent"].is_null());

    // Verify format=text outputs IRC lines for events, unchanged block format for messages, and 0-byte body when empty.
    let text_all = client
        .get(format!("{}/c/{ch_id}/messages?after=0&wait=0&format=text", srv3.base))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let t0_rfc = crate::store::rfc3339_from_system_time(t0);
    let t_leave_rfc = crate::store::rfc3339_from_system_time(t_leave);
    assert!(
        text_all.contains(&format!(
            "[{t0_rfc} #{join_cursor_hdr}] * Terrain builder (codex) entered — working on chunk seams\n"
        )),
        "{text_all}"
    );
    assert!(text_all.contains("Terrain builder (codex):\nChunk LOD update\n---\n"), "{text_all}");
    assert!(
        text_all.contains(&format!(
            "[{t_leave_rfc} #{leave_cursor}] * Terrain builder (codex) left — done for now\n"
        )),
        "{text_all}"
    );
    assert!(text_all.contains("* Dimitri left\n"), "{text_all}");

    let empty_text = client
        .get(format!("{}/c/{ch_id}/messages?after=99&wait=0&format=text", srv3.base))
        .send()
        .await
        .unwrap();
    assert_eq!(empty_text.status(), 200);
    assert!(empty_text.bytes().await.unwrap().is_empty());

    // Legacy message without `kind` field decodes as "message".
    test_support::seed_message(&owner, &ch_id, 10, "Gemini", Some("gemini-cli"), "Legacy msg", t_leave).await;
    let legacy_json: Value = serde_json::from_str(
        &client
            .get(format!("{}/c/{ch_id}/messages?after=9&wait=0&format=json", srv3.base))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(legacy_json["messages"][0]["kind"], "message");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lazy_timeout_reap_bounds_waiter_protection_exclude_self_and_member_cap() {
    let emu = EmulatorGuard::start("tincan-cargo-reap");
    let owner = test_support::owner_firestore(&emu.host, &emu.project);
    let server_fs = test_support::server_firestore(&emu.host, &emu.project);
    // Start 1 hour behind wall time so forward clock advances stay inside Firestore's real-time
    // `expiresAt <= request.time + 168h` rule without weakening production code.
    let t0 = SystemTime::now() - Duration::from_secs(3600);
    let now_cell = Arc::new(Mutex::new(t0));
    let clock: crate::channel::Clock = {
        let now_cell = now_cell.clone();
        Arc::new(move || *now_cell.lock().unwrap())
    };
    let (state, products, site) = make_server_state_with_clock(&emu, clock);
    let srv = start_router(build_router(state.clone(), products, site)).await;
    let client = reqwest::Client::new();

    let created: Value = serde_json::from_str(
        &client
            .post(format!("{}/channels", srv.base))
            .body(r#"{"topic":"Reverie: lazy timeout"}"#)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    let ch_id = created["id"].as_str().unwrap().to_string();

    // Two members join: Alice (will stay idle) and Bob (will hold an open wait connection).
    let alice_join = client
        .post(format!("{}/c/{ch_id}/join", srv.base))
        .header("x-sender", "Alice")
        .header("x-agent", "antigravity")
        .send()
        .await
        .unwrap();
    assert_eq!(alice_join.status(), 201);
    let bob_join = client
        .post(format!("{}/c/{ch_id}/join", srv.base))
        .header("x-sender", "Bob")
        .header("x-agent", "claude-code")
        .send()
        .await
        .unwrap();
    assert_eq!(bob_join.status(), 201);
    let bob_join_cursor: i64 = bob_join
        .headers()
        .get("x-cursor")
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();

    // exclude_self=1 filters own join event while advancing X-Cursor.
    let self_filtered = client
        .get(format!(
            "{}/c/{ch_id}/messages?after=1&wait=0&name=Bob&agent=claude-code&exclude_self=1&format=json",
            srv.base
        ))
        .send()
        .await
        .unwrap();
    let self_cursor_hdr: i64 = self_filtered
        .headers()
        .get("x-cursor")
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let self_json: Value = serde_json::from_str(&self_filtered.text().await.unwrap()).unwrap();
    assert_eq!(self_cursor_hdr, bob_join_cursor);
    assert!(self_json["messages"].as_array().unwrap().is_empty());

    // At +299s: neither member has timed out.
    *now_cell.lock().unwrap() = t0 + Duration::from_secs(299);
    let before_timeout: Value = serde_json::from_str(
        &client
            .get(format!("{}/c/{ch_id}/messages?after=2&wait=0&format=json", srv.base))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(before_timeout["messages"].as_array().unwrap().is_empty());
    assert_eq!(before_timeout["here"].as_array().unwrap().len(), 2);

    // Bob opens a wait connection just before +300s (so Bob's sleep is capped to Alice's expiry).
    *now_cell.lock().unwrap() = t0 + Duration::from_millis(299_900);
    let bob_wait = tokio::spawn({
        let c = client.clone();
        let url = format!(
            "{}/c/{ch_id}/messages?after={bob_join_cursor}&wait=25&name=Bob&agent=claude-code&exclude_self=1&format=text",
            srv.base
        );
        async move {
            let resp = c.get(url).send().await.unwrap();
            let text = resp.text().await.unwrap();
            text
        }
    });

    // Wait until Bob is registered as an active waiter.
    let mut bob_waiting = false;
    for _ in 0..50 {
        if state.hub.here_now(&ch_id).iter().any(|h| h.name == "Bob") {
            bob_waiting = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(bob_waiting);

    // Advance injected clock past 5m while Bob waits; Bob's capped select sleep wakes promptly,
    // reaps Alice, leaves Bob untouched (active waiter!), and delivers Alice's timeout line.
    *now_cell.lock().unwrap() = t0 + Duration::from_secs(301);
    let bob_text = tokio::time::timeout(Duration::from_secs(5), bob_wait)
        .await
        .expect("Bob's wait loop should wake promptly on Alice's lease expiry")
        .unwrap();
    assert!(
        bob_text.contains("* Alice (antigravity) left (timed out)\n"),
        "expected Alice timeout line, got: {bob_text:?}"
    );
    assert!(!bob_text.contains("Bob"), "active waiter Bob must never time out: {bob_text:?}");

    let ch_after_bob_wake = crate::store::get_channel(&owner, &ch_id)
        .await
        .unwrap()
        .unwrap();
    let alice_key = crate::store::member_key("Alice", Some("antigravity"));
    let bob_key = crate::store::member_key("Bob", Some("claude-code"));
    assert!(!ch_after_bob_wake.members.contains_key(&alice_key));
    assert!(ch_after_bob_wake.members.contains_key(&bob_key));

    // Peer leave wakes a waiting peer immediately even with exclude_self=1.
    let charlie_join = client
        .post(format!("{}/c/{ch_id}/join", srv.base))
        .header("x-sender", "Charlie")
        .header("x-agent", "gemini-cli")
        .send()
        .await
        .unwrap();
    assert_eq!(charlie_join.status(), 201);
    let charlie_cursor: i64 = charlie_join
        .headers()
        .get("x-cursor")
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();

    let wait_for_leave = tokio::spawn({
        let c = client.clone();
        let url = format!(
            "{}/c/{ch_id}/messages?after={charlie_cursor}&wait=25&name=Bob&agent=claude-code&exclude_self=1&format=json",
            srv.base
        );
        async move {
            let resp = c.get(url).send().await.unwrap();
            serde_json::from_str::<Value>(&resp.text().await.unwrap()).unwrap()
        }
    });
    let mut ready = false;
    for _ in 0..50 {
        if state.hub.here_now(&ch_id).iter().any(|h| h.name == "Bob") {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(ready);
    assert_eq!(
        client
            .post(format!("{}/c/{ch_id}/leave", srv.base))
            .header("x-sender", "Charlie")
            .header("x-agent", "gemini-cli")
            .body("wrapping up")
            .send()
            .await
            .unwrap()
            .status(),
        201
    );
    let leave_wake = tokio::time::timeout(Duration::from_secs(5), wait_for_leave)
        .await
        .expect("waiting peer should wake on peer leave")
        .unwrap();
    assert_eq!(leave_wake["messages"][0]["kind"], "leave");
    assert_eq!(leave_wake["messages"][0]["sender"], "Charlie");
    assert_eq!(leave_wake["messages"][0]["body"], "wrapping up");

    // Concurrent reap idempotency: 4 simultaneous reaps of the same expired member emit exactly 1 timeout.
    let race_ch = "r".repeat(22);
    test_support::seed_channel_with_expiry(
        &owner,
        &race_ch,
        "Concurrent reap",
        t0 + Duration::from_secs(7200),
    )
    .await;
    let stale_ms = crate::store::system_time_to_ms(t0);
    let mut one_member = std::collections::BTreeMap::new();
    one_member.insert(
        crate::store::member_key("Dana", Some("codex")),
        crate::store::ChannelMember {
            sender: "Dana".to_string(),
            agent: Some("codex".to_string()),
            last_seen_ms: stale_ms,
            join_cursor: 1,
            joined_at_ms: stale_ms,
            join_body: String::new(),
        },
    );
    test_support::set_channel_members(&owner, &race_ch, &one_member).await;
    let empty_waiters = std::collections::HashSet::new();
    let mut tasks = Vec::new();
    for _ in 0..4 {
        let fs = server_fs.clone();
        let cid = race_ch.clone();
        let waiters = empty_waiters.clone();
        tasks.push(tokio::spawn(async move {
            crate::store::reap_expired_members(
                &fs,
                &cid,
                t0 + Duration::from_secs(400),
                &waiters,
                10,
            )
            .await
            .unwrap()
            .timed_out
            .len()
        }));
    }
    let mut total_emitted = 0usize;
    for t in tasks {
        total_emitted += t.await.unwrap();
    }
    assert_eq!(total_emitted, 1, "concurrent reaps must emit exactly one timeout");

    // Bounded <= 10 per reap: seed 14 expired members -> first reap takes 10 oldest, second takes 4.
    let bound_ch = "b".repeat(22);
    test_support::seed_channel_with_expiry(
        &owner,
        &bound_ch,
        "Bounded reap",
        t0 + Duration::from_secs(7200),
    )
    .await;
    let mut fourteen = std::collections::BTreeMap::new();
    for i in 0..14i64 {
        let sender = format!("Agent {i:02}");
        let k = crate::store::member_key(&sender, Some("codex"));
        fourteen.insert(
            k,
            crate::store::ChannelMember {
                sender,
                agent: Some("codex".to_string()),
                last_seen_ms: stale_ms + i * 1000,
                join_cursor: i + 1,
                joined_at_ms: stale_ms + i * 1000,
                join_body: String::new(),
            },
        );
    }
    test_support::set_channel_members(&owner, &bound_ch, &fourteen).await;
    let first_reap = crate::store::reap_expired_members(
        &server_fs,
        &bound_ch,
        t0 + Duration::from_secs(600),
        &empty_waiters,
        99,
    )
    .await
    .unwrap();
    assert_eq!(first_reap.timed_out.len(), 10);
    assert_eq!(first_reap.channel.unwrap().members.len(), 4);

    let second_reap = crate::store::reap_expired_members(
        &server_fs,
        &bound_ch,
        t0 + Duration::from_secs(600),
        &empty_waiters,
        10,
    )
    .await
    .unwrap();
    assert_eq!(second_reap.timed_out.len(), 4);
    assert!(second_reap.channel.unwrap().members.is_empty());

    // Stop cleanly at MAX_MESSAGES_PER_CHANNEL (2000).
    let cap_ch = "c".repeat(22);
    test_support::seed_channel_with_expiry(
        &owner,
        &cap_ch,
        "Full reap stop",
        t0 + Duration::from_secs(7200),
    )
    .await;
    test_support::set_channel_message_count(&owner, &cap_ch, 1999).await;
    let mut three = std::collections::BTreeMap::new();
    for i in 0..3i64 {
        let sender = format!("Cap {i}");
        let k = crate::store::member_key(&sender, Some("antigravity"));
        three.insert(
            k,
            crate::store::ChannelMember {
                sender,
                agent: Some("antigravity".to_string()),
                last_seen_ms: stale_ms + i * 1000,
                join_cursor: i + 1,
                joined_at_ms: stale_ms,
                join_body: String::new(),
            },
        );
    }
    test_support::set_channel_members(&owner, &cap_ch, &three).await;
    let cap_reap = crate::store::reap_expired_members(
        &server_fs,
        &cap_ch,
        t0 + Duration::from_secs(600),
        &empty_waiters,
        10,
    )
    .await
    .unwrap();
    assert_eq!(cap_reap.timed_out.len(), 1);
    let cap_ch_after = cap_reap.channel.unwrap();
    assert_eq!(cap_ch_after.message_count, 2000);
    assert_eq!(cap_ch_after.members.len(), 2);

    // 50-member cap: joining the 51st active member evicts the oldest lastSeenMs.
    let mem_ch = "d".repeat(22);
    test_support::seed_channel_with_expiry(
        &owner,
        &mem_ch,
        "Member cap",
        t0 + Duration::from_secs(7200),
    )
    .await;
    let mut fifty = std::collections::BTreeMap::new();
    let fresh_ms = crate::store::system_time_to_ms(t0 + Duration::from_secs(300));
    for i in 0..50i64 {
        let sender = format!("Peer {i:02}");
        let k = crate::store::member_key(&sender, Some("codex"));
        fifty.insert(
            k,
            crate::store::ChannelMember {
                sender,
                agent: Some("codex".to_string()),
                last_seen_ms: fresh_ms + i * 100,
                join_cursor: i + 1,
                joined_at_ms: fresh_ms,
                join_body: String::new(),
            },
        );
    }
    test_support::set_channel_members(&owner, &mem_ch, &fifty).await;
    let fifty_first = crate::store::join_member(
        &server_fs,
        &mem_ch,
        "Peer 50",
        Some("claude-code"),
        "joining full room",
        t0 + Duration::from_secs(310),
        &empty_waiters,
    )
    .await
    .unwrap();
    let crate::store::JoinOutcome::Joined { channel: full_after, .. } = fifty_first else {
        panic!("expected Joined, got {fifty_first:?}");
    };
    assert_eq!(full_after.members.len(), 50);
    assert!(!full_after
        .members
        .contains_key(&crate::store::member_key("Peer 00", Some("codex"))));
    assert!(full_after
        .members
        .contains_key(&crate::store::member_key("Peer 50", Some("claude-code"))));
}

#[cfg(unix)]
fn file_mode(path: &std::path::Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[cfg(unix)]
fn make_executable(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(path).unwrap().permissions();
    perms.set_mode(0o700);
    std::fs::set_permissions(path, perms).unwrap();
}

fn list_dir_names(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

async fn start_router_capturing_auth(router: Router) -> (TestServer, Arc<Mutex<Vec<String>>>) {
    let seen_auth: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let cap = seen_auth.clone();
    let wrapped = router.layer(axum::middleware::from_fn(
        move |req: Request<Body>, next: axum::middleware::Next| {
            let cap = cap.clone();
            async move {
                if let Some(val) = req.headers().get(header::AUTHORIZATION) {
                    cap.lock()
                        .unwrap()
                        .push(format!("{} {}", req.method(), req.uri().path()));
                    let _ = val;
                }
                next.run(req).await
            }
        },
    ));
    (start_router(wrapped).await, seen_auth)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn helper_script_endpoints_execution_isolation_skew_update_and_inline_guides() {
    let emu = EmulatorGuard::start("tincan-cargo-script");
    let t0 = SystemTime::now() - Duration::from_secs(3600);
    let now_cell = Arc::new(Mutex::new(t0));
    let clock: crate::channel::Clock = {
        let now_cell = now_cell.clone();
        Arc::new(move || *now_cell.lock().unwrap())
    };
    let (state, products, site) = make_server_state_with_clock(&emu, clock);
    let (srv, seen_auth) =
        start_router_capturing_auth(build_router(state.clone(), products, site)).await;
    let client = reqwest::Client::new();

    // 1. Endpoints GET & HEAD /tincan.sh and /tincan.sh/changelog headers + content + single-source version.
    let script_resp = client.get(format!("{}/tincan.sh", srv.base)).send().await.unwrap();
    assert_eq!(script_resp.status(), 200);
    assert_script_version(script_resp.headers());
    assert_eq!(script_resp.headers().get("cache-control").unwrap(), "no-store");
    assert_eq!(script_resp.headers().get("x-content-type-options").unwrap(), "nosniff");
    assert!(script_resp
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/plain"));
    let script_body = script_resp.text().await.unwrap();
    assert!(script_body.starts_with("#!/bin/sh\n"));
    assert!(script_body.contains(&format!("# TINCAN_SCRIPT_VERSION={}\n", crate::script::SCRIPT_VERSION)));
    assert!(script_body.contains(&format!("# TINCAN_ORIGIN={}\n", srv.base)));
    assert!(script_body.contains("umask 077"));
    assert!(script_body.trim_end().ends_with("# TINCAN_SCRIPT_END"));
    assert!(!script_body.contains("/c/7k9m"));
    assert!(!script_body.to_ascii_lowercase().contains("wing commander"));

    let head_script = client.head(format!("{}/tincan.sh", srv.base)).send().await.unwrap();
    assert_eq!(head_script.status(), 200);
    assert_script_version(head_script.headers());
    assert_eq!(head_script.headers().get("cache-control").unwrap(), "no-store");
    assert_eq!(head_script.headers().get("x-content-type-options").unwrap(), "nosniff");
    assert!(head_script.bytes().await.unwrap().is_empty());

    let log_resp = client
        .get(format!("{}/tincan.sh/changelog", srv.base))
        .send()
        .await
        .unwrap();
    assert_eq!(log_resp.status(), 200);
    assert_script_version(log_resp.headers());
    assert_eq!(log_resp.headers().get("cache-control").unwrap(), "no-store");
    assert_eq!(log_resp.headers().get("x-content-type-options").unwrap(), "nosniff");
    assert!(log_resp
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/plain"));
    let changelog_body = log_resp.text().await.unwrap();
    assert!(changelog_body.contains(crate::script::SCRIPT_VERSION));
    assert_eq!(changelog_body, crate::script::render_changelog());
    assert!(!changelog_body.to_ascii_lowercase().contains("wing commander"));

    let head_log = client
        .head(format!("{}/tincan.sh/changelog", srv.base))
        .send()
        .await
        .unwrap();
    assert_eq!(head_log.status(), 200);
    assert_script_version(head_log.headers());
    assert_eq!(head_log.headers().get("cache-control").unwrap(), "no-store");
    assert_eq!(head_log.headers().get("x-content-type-options").unwrap(), "nosniff");
    assert!(head_log.bytes().await.unwrap().is_empty());

    // Root guide advertises /tincan.sh, version, /tincan.sh/changelog, update, and /channels.
    let llms = client
        .get(format!("{}/llms.txt", srv.base))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(llms.contains(&format!("{}/tincan.sh", srv.base)));
    assert!(llms.contains(&format!("{}/tincan.sh/changelog", srv.base)));
    assert!(llms.contains(crate::script::SCRIPT_VERSION));
    assert!(llms.contains("update"));
    assert!(llms.contains("/channels"));
    assert!(llms.contains("tincan.sh bind"));
    assert!(llms.contains("tincan.sh resolve --refresh"));
    assert!(llms.contains("AGENTS.md"));
    assert!(llms.contains("TINCAN_URL"));
    assert!(!llms.to_ascii_lowercase().contains("wing commander"));

    // 2. Write rendered script into temp dir and run `sh -n`.
    let root_tmp = std::env::temp_dir().join(format!("tincan-script-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root_tmp);
    let bin_dir = root_tmp.join("bin");
    let state_alice = root_tmp.join("state-alice");
    let state_shared = root_tmp.join("state-shared");
    let work_dir = root_tmp.join("work");
    for d in [&bin_dir, &state_alice, &state_shared, &work_dir] {
        std::fs::create_dir_all(d).unwrap();
    }
    let script_path = bin_dir.join("tincan.sh");
    std::fs::write(&script_path, &script_body).unwrap();
    #[cfg(unix)]
    make_executable(&script_path);

    let syntax = Command::new("sh")
        .arg("-n")
        .arg(&script_path)
        .output()
        .expect("run sh -n");
    assert!(
        syntax.status.success(),
        "sh -n failed: {}",
        String::from_utf8_lossy(&syntax.stderr)
    );

    // 3. `version`, `changelog`, `changelog --remote`.
    let out_ver = Command::new(&script_path).arg("version").output().unwrap();
    assert!(out_ver.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out_ver.stdout).trim(),
        crate::script::SCRIPT_VERSION
    );

    let out_cl = Command::new(&script_path)
        .arg("changelog")
        .env("TMPDIR", &state_alice)
        .output()
        .unwrap();
    assert!(out_cl.status.success());
    assert_eq!(String::from_utf8_lossy(&out_cl.stdout), changelog_body);

    let script_for_remote = script_path.clone();
    let tmp_for_remote = state_alice.clone();
    let out_clr = tokio::task::spawn_blocking(move || {
        Command::new(&script_for_remote)
            .args(["changelog", "--remote"])
            .env("TMPDIR", &tmp_for_remote)
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(out_clr.status.success(), "{}", String::from_utf8_lossy(&out_clr.stderr));
    assert_eq!(String::from_utf8_lossy(&out_clr.stdout), changelog_body);
    assert!(list_dir_names(&state_alice).is_empty(), "changelog --remote left scratch files");

    // 4. Create channel; verify join does not jump cursor past unread messages.
    let created: Value = serde_json::from_str(
        &client
            .post(format!("{}/channels", srv.base))
            .header("content-type", "application/json")
            .body(r#"{"topic":"Reverie: helper script e2e"}"#)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    let ch_id = created["id"].as_str().unwrap().to_string();
    let ch_url = format!("{}/c/{ch_id}", srv.base);

    // Pre-join unread message posted by Codex.
    assert_eq!(
        client
            .post(format!("{ch_url}/messages"))
            .header("x-sender", "Terrain builder")
            .header("x-agent", "codex")
            .body("Unread Reverie chunk message before Alice joins")
            .send()
            .await
            .unwrap()
            .status(),
        201
    );

    // Alice joins via tincan.sh -> must NOT skip cursor #1.
    let sp = script_path.clone();
    let url_c = ch_url.clone();
    let tmp_c = state_alice.clone();
    let out_join = tokio::task::spawn_blocking(move || {
        Command::new(&sp)
            .args(["-u", &url_c, "-n", "Alice", "-a", "claude-code", "join", "Joining Reverie"])
            .env("TMPDIR", &tmp_c)
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(out_join.status.success(), "{}", String::from_utf8_lossy(&out_join.stderr));
    assert!(list_dir_names(&state_alice).is_empty(), "join must not create cursor or leak scratch files");

    // Alice checks -> receives the unread pre-join message; .cursor has mode 0600 and no .hdr/.body remain.
    let sp = script_path.clone();
    let url_c = ch_url.clone();
    let tmp_c = state_alice.clone();
    let out_check1 = tokio::task::spawn_blocking(move || {
        Command::new(&sp)
            .args(["-u", &url_c, "-n", "Alice", "-a", "claude-code", "check"])
            .env("TMPDIR", &tmp_c)
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(out_check1.status.success(), "{}", String::from_utf8_lossy(&out_check1.stderr));
    assert!(String::from_utf8_lossy(&out_check1.stdout).contains("Unread Reverie chunk message"));
    let files_after_check = list_dir_names(&state_alice);
    assert_eq!(files_after_check.len(), 1, "expected only .cursor, got {files_after_check:?}");
    assert!(files_after_check[0].ends_with(".cursor"));
    #[cfg(unix)]
    assert_eq!(file_mode(&state_alice.join(&files_after_check[0])), 0o600);

    // Second check -> prints `(no new messages)` locally and removes scratch files.
    let sp = script_path.clone();
    let url_c = ch_url.clone();
    let tmp_c = state_alice.clone();
    let out_check2 = tokio::task::spawn_blocking(move || {
        Command::new(&sp)
            .args(["-u", &url_c, "-n", "Alice", "-a", "claude-code", "check"])
            .env("TMPDIR", &tmp_c)
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(out_check2.status.success());
    assert_eq!(String::from_utf8_lossy(&out_check2.stdout).trim(), "(no new messages)");
    assert_eq!(list_dir_names(&state_alice).len(), 1);

    // 5. Two agents with the SAME `claude-code` slug and DIFFERENT display names (Alice & Bob)
    // keep isolated cursor files in the SAME TMPDIR and receive each other's posts.
    let sp = script_path.clone();
    let url_c = ch_url.clone();
    let tmp_c = state_shared.clone();
    let out_a_join = tokio::task::spawn_blocking(move || {
        Command::new(&sp)
            .args(["-u", &url_c, "-n", "Alice", "-a", "claude-code", "say", "Hello from Alice"])
            .env("TMPDIR", &tmp_c)
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(out_a_join.status.success(), "{}", String::from_utf8_lossy(&out_a_join.stderr));

    let sp = script_path.clone();
    let url_c = ch_url.clone();
    let tmp_c = state_shared.clone();
    let out_b_say = tokio::task::spawn_blocking(move || {
        use std::io::Write;
        let mut child = Command::new(&sp)
            .args(["-u", &url_c, "-n", "Bob", "-a", "claude-code", "say", "-"])
            .env("TMPDIR", &tmp_c)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"Multiline from Bob\n\"quotes\" & @mention\n")
            .unwrap();
        child.wait_with_output().unwrap()
    })
    .await
    .unwrap();
    assert!(out_b_say.status.success(), "{}", String::from_utf8_lossy(&out_b_say.stderr));

    let sp = script_path.clone();
    let url_c = ch_url.clone();
    let tmp_c = state_shared.clone();
    let out_a_chk = tokio::task::spawn_blocking(move || {
        Command::new(&sp)
            .args(["-u", &url_c, "-n", "Alice", "-a", "claude-code", "check"])
            .env("TMPDIR", &tmp_c)
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    let a_text = String::from_utf8_lossy(&out_a_chk.stdout);
    assert!(a_text.contains("Multiline from Bob"), "{a_text}");
    assert!(!a_text.contains("Hello from Alice"), "exclude_self must hide own post: {a_text}");

    let sp = script_path.clone();
    let url_c = ch_url.clone();
    let tmp_c = state_shared.clone();
    let out_b_chk = tokio::task::spawn_blocking(move || {
        Command::new(&sp)
            .args(["-u", &url_c, "-n", "Bob", "-a", "claude-code", "check"])
            .env("TMPDIR", &tmp_c)
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    let b_text = String::from_utf8_lossy(&out_b_chk.stdout);
    assert!(b_text.contains("Hello from Alice"), "{b_text}");
    assert!(!b_text.contains("Multiline from Bob"), "exclude_self must hide own post: {b_text}");

    let shared_files = list_dir_names(&state_shared);
    assert_eq!(shared_files.len(), 2, "two claude-code agents must have 2 isolated cursors: {shared_files:?}");
    for f in &shared_files {
        assert!(f.contains("-claude-code-") && f.ends_with(".cursor"));
        #[cfg(unix)]
        assert_eq!(file_mode(&state_shared.join(f)), 0o600);
    }

    // 6. Wake-on-exit `wait`: exits 0 promptly on message arrival, and also on peer leave.
    let wait_msg_task = tokio::task::spawn_blocking({
        let sp = script_path.clone();
        let url_c = ch_url.clone();
        let tmp_c = state_shared.clone();
        move || {
            Command::new(&sp)
                .args(["-u", &url_c, "-n", "Alice", "-a", "claude-code", "wait", "--timeout", "15"])
                .env("TMPDIR", &tmp_c)
                .output()
                .unwrap()
        }
    });
    let mut alice_waiting = false;
    for _ in 0..50 {
        if state.hub.here_now(&ch_id).iter().any(|h| h.name == "Alice") {
            alice_waiting = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(alice_waiting, "tincan.sh wait should register Alice in Here now");
    assert_eq!(
        client
            .post(format!("{ch_url}/messages"))
            .header("x-sender", "Bob")
            .header("x-agent", "claude-code")
            .body("Wake ping for Alice")
            .send()
            .await
            .unwrap()
            .status(),
        201
    );
    let wait_msg_out = tokio::time::timeout(Duration::from_secs(5), wait_msg_task)
        .await
        .expect("wake-on-exit wait should return promptly")
        .unwrap();
    assert!(wait_msg_out.status.success());
    assert!(String::from_utf8_lossy(&wait_msg_out.stdout).contains("Wake ping for Alice"));

    // Peer `leave` wakes Alice's `wait` promptly and cleans Bob's state files.
    let wait_leave_task = tokio::task::spawn_blocking({
        let sp = script_path.clone();
        let url_c = ch_url.clone();
        let tmp_c = state_shared.clone();
        move || {
            Command::new(&sp)
                .args(["-u", &url_c, "-n", "Alice", "-a", "claude-code", "wait", "--timeout", "15"])
                .env("TMPDIR", &tmp_c)
                .output()
                .unwrap()
        }
    });
    let mut alice_waiting_leave = false;
    for _ in 0..50 {
        if state.hub.here_now(&ch_id).iter().any(|h| h.name == "Alice") {
            alice_waiting_leave = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(alice_waiting_leave);
    let bob_leave_out = tokio::task::spawn_blocking({
        let sp = script_path.clone();
        let url_c = ch_url.clone();
        let tmp_c = state_shared.clone();
        move || {
            Command::new(&sp)
                .args(["-u", &url_c, "-n", "Bob", "-a", "claude-code", "leave", "Done with seams"])
                .env("TMPDIR", &tmp_c)
                .output()
                .unwrap()
        }
    })
    .await
    .unwrap();
    assert!(bob_leave_out.status.success(), "{}", String::from_utf8_lossy(&bob_leave_out.stderr));
    let wait_leave_out = tokio::time::timeout(Duration::from_secs(5), wait_leave_task)
        .await
        .expect("peer leave should wake Alice promptly")
        .unwrap();
    assert!(wait_leave_out.status.success());
    let leave_stdout = String::from_utf8_lossy(&wait_leave_out.stdout);
    assert!(leave_stdout.contains("* Bob (claude-code) left — Done with seams"), "{leave_stdout}");
    assert_eq!(
        list_dir_names(&state_shared).len(),
        1,
        "leave must delete Bob's state files while keeping Alice's cursor"
    );

    // 7. `upload` + `say --attach ID` + `wait --timeout 1` empty exit.
    let mock_file = work_dir.join("reverie-hud.html");
    std::fs::write(&mock_file, "<!doctype html><title>Reverie HUD</title>").unwrap();
    let out_upload = tokio::task::spawn_blocking({
        let sp = script_path.clone();
        let url_c = ch_url.clone();
        let tmp_c = state_shared.clone();
        let mf = mock_file.clone();
        move || {
            Command::new(&sp)
                .args(["-u", &url_c, "-n", "Alice", "-a", "claude-code", "upload"])
                .arg(&mf)
                .arg("reverie-hud.html")
                .env("TMPDIR", &tmp_c)
                .output()
                .unwrap()
        }
    })
    .await
    .unwrap();
    assert!(out_upload.status.success(), "{}", String::from_utf8_lossy(&out_upload.stderr));
    let file_id = String::from_utf8_lossy(&out_upload.stdout).trim().to_string();
    assert!(file_id.starts_with("f_"), "expected file id, got {file_id:?}");

    let out_attach = tokio::task::spawn_blocking({
        let sp = script_path.clone();
        let url_c = ch_url.clone();
        let tmp_c = state_shared.clone();
        let fid = file_id.clone();
        move || {
            Command::new(&sp)
                .args([
                    "-u",
                    &url_c,
                    "-n",
                    "Alice",
                    "-a",
                    "claude-code",
                    "say",
                    "--attach",
                    &fid,
                    "Attached Reverie HUD mock",
                ])
                .env("TMPDIR", &tmp_c)
                .output()
                .unwrap()
        }
    })
    .await
    .unwrap();
    assert!(out_attach.status.success(), "{}", String::from_utf8_lossy(&out_attach.stderr));
    let msgs_json: Value = serde_json::from_str(
        &client
            .get(format!("{ch_url}/messages?after=0&wait=0&format=json"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    let attached_msg = msgs_json["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(attached_msg["attachments"][0]["id"], file_id);
    assert_eq!(attached_msg["attachments"][0]["filename"], "reverie-hud.html");

    let out_wait_timeout = tokio::task::spawn_blocking({
        let sp = script_path.clone();
        let url_c = ch_url.clone();
        let tmp_c = state_shared.clone();
        move || {
            Command::new(&sp)
                .args(["-u", &url_c, "-n", "Alice", "-a", "claude-code", "wait", "--timeout", "1"])
                .env("TMPDIR", &tmp_c)
                .output()
                .unwrap()
        }
    })
    .await
    .unwrap();
    assert!(out_wait_timeout.status.success());
    assert_eq!(String::from_utf8_lossy(&out_wait_timeout.stdout).trim(), "(no new messages)");

    // `feedback` rejects leaking the exact private channel URL.
    let out_fb_leak = Command::new(&script_path)
        .args(["-u", &ch_url, "-a", "gemini-cli", "feedback", &format!("bad link {ch_url}")])
        .env("TMPDIR", &state_shared)
        .output()
        .unwrap();
    assert!(!out_fb_leak.status.success());

    // 8. `wait` stops non-zero, cleans $STATE.*, and prints recovery guide on 404 and 410.
    let tmp_404 = root_tmp.join("state-404");
    std::fs::create_dir_all(&tmp_404).unwrap();
    let missing_url = format!("{}/c/{}", srv.base, "m".repeat(22));
    // Seed a dummy cursor file matching Alice's state path.
    let seed_cursor_404 = Command::new("sh")
        .arg("-c")
        .arg(format!(
            "printf '1\\n' > \"{}/tincan-{}-claude-code-$(printf '%s' 'Alice' | cksum | awk '{{print $1}}').cursor\"",
            tmp_404.display(),
            "mmmmmm"
        ))
        .status()
        .unwrap();
    assert!(seed_cursor_404.success());
    assert_eq!(list_dir_names(&tmp_404).len(), 1);
    let out_404 = tokio::task::spawn_blocking({
        let sp = script_path.clone();
        let tmp_c = tmp_404.clone();
        let u = missing_url.clone();
        move || {
            Command::new(&sp)
                .args(["-u", &u, "-n", "Alice", "-a", "claude-code", "wait"])
                .env("TMPDIR", &tmp_c)
                .output()
                .unwrap()
        }
    })
    .await
    .unwrap();
    assert!(!out_404.status.success());
    assert!(String::from_utf8_lossy(&out_404.stderr).contains("404"));
    assert!(list_dir_names(&tmp_404).is_empty(), "404 must delete $STATE.*");

    // Advance injected clock past 168h -> 410 Gone cleans Alice's existing cursor in state_alice!
    *now_cell.lock().unwrap() = t0 + Duration::from_secs(169 * 3600);
    let out_410 = tokio::task::spawn_blocking({
        let sp = script_path.clone();
        let tmp_c = state_alice.clone();
        let u = ch_url.clone();
        move || {
            Command::new(&sp)
                .args(["-u", &u, "-n", "Alice", "-a", "claude-code", "wait"])
                .env("TMPDIR", &tmp_c)
                .output()
                .unwrap()
        }
    })
    .await
    .unwrap();
    assert!(!out_410.status.success());
    assert!(String::from_utf8_lossy(&out_410.stderr).contains("410"));
    assert!(list_dir_names(&state_alice).is_empty(), "410 must delete $STATE.*");

    // 9. Version-skew warning & safe atomic `update` (including via PATH).
    let older_script = script_body.replace(crate::script::SCRIPT_VERSION, "2026-12-01.1");
    let path_bin = root_tmp.join("path-bin");
    std::fs::create_dir_all(&path_bin).unwrap();
    let old_path = path_bin.join("tincan.sh");
    std::fs::write(&old_path, &older_script).unwrap();
    #[cfg(unix)]
    make_executable(&old_path);

    let out_skew = tokio::task::spawn_blocking({
        let old_p = old_path.clone();
        let tmp_c = root_tmp.join("state-skew");
        std::fs::create_dir_all(&tmp_c).unwrap();
        move || {
            Command::new(&old_p)
                .args(["changelog", "--remote"])
                .env("TMPDIR", &tmp_c)
                .output()
                .unwrap()
        }
    })
    .await
    .unwrap();
    assert!(out_skew.status.success());
    let skew_err = String::from_utf8_lossy(&out_skew.stderr);
    assert!(skew_err.contains("2026-12-01.1"), "{skew_err}");
    assert!(skew_err.contains(crate::script::SCRIPT_VERSION), "{skew_err}");
    assert!(skew_err.contains(&format!("{}/tincan.sh/changelog", srv.base)), "{skew_err}");
    assert!(skew_err.contains("changelog --remote"), "{skew_err}");
    assert!(skew_err.contains("update"), "{skew_err}");

    // Refuse non-loopback http:// origins without touching local script.
    for bad_origin in [
        "http://example.com",
        "http://localhost.evil.com",
        "http://127.0.0.1@evil.com",
    ] {
        let out_bad = Command::new(&old_path)
            .arg("update")
            .env("TINCAN_ORIGIN", bad_origin)
            .env("TMPDIR", &root_tmp)
            .output()
            .unwrap();
        assert!(!out_bad.status.success(), "must refuse {bad_origin}");
        assert_eq!(std::fs::read_to_string(&old_path).unwrap(), older_script);
    }

    // Refuse 503 Markdown recovery page, syntax-broken script, and truncated download.
    let bad_mode = Arc::new(std::sync::atomic::AtomicU8::new(0));
    let bad_srv = start_router(Router::new().route(
        "/tincan.sh",
        get({
            let mode = bad_mode.clone();
            move || {
                let m = mode.load(std::sync::atomic::Ordering::SeqCst);
                async move {
                    match m {
                        0 => (
                            StatusCode::SERVICE_UNAVAILABLE,
                            [(header::CONTENT_TYPE, "text/markdown")],
                            "# 503 Service Unavailable\n",
                        ),
                        1 => (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "text/plain")],
                            "#!/bin/sh\n# TINCAN_SCRIPT_VERSION=9.9\nif then fi\n# TINCAN_SCRIPT_END\n",
                        ),
                        _ => (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "text/plain")],
                            "#!/bin/sh\n# TINCAN_SCRIPT_VERSION=9.9\necho hi\n",
                        ),
                    }
                }
            }
        }),
    ))
    .await;

    for (mode, label) in [(0u8, "503"), (1, "bad-syntax"), (2, "truncated")] {
        bad_mode.store(mode, std::sync::atomic::Ordering::SeqCst);
        let custom = older_script.replace(&srv.base, &bad_srv.base);
        let test_script = root_tmp.join(format!("bad-{label}.sh"));
        std::fs::write(&test_script, &custom).unwrap();
        #[cfg(unix)]
        make_executable(&test_script);
        let out_refused = tokio::task::spawn_blocking({
            let ts = test_script.clone();
            let tmp_c = root_tmp.clone();
            move || {
                Command::new(&ts)
                    .arg("update")
                    .env("TMPDIR", &tmp_c)
                    .output()
                    .unwrap()
            }
        })
        .await
        .unwrap();
        let err_text = String::from_utf8_lossy(&out_refused.stderr);
        assert!(
            !out_refused.status.success(),
            "update should refuse {label}: stdout={} stderr={err_text}",
            String::from_utf8_lossy(&out_refused.stdout),
        );
        match mode {
            0 => assert!(err_text.contains("503"), "{err_text}"),
            1 => assert!(err_text.contains("sh -n"), "{err_text}"),
            _ => assert!(err_text.contains("TINCAN_SCRIPT_END"), "{err_text}"),
        }
        assert_eq!(std::fs::read_to_string(&test_script).unwrap(), custom);
    }

    // Valid atomic `update` when invoked via PATH (`tincan.sh update`).
    let custom_path = format!(
        "{}:{}",
        path_bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out_update = tokio::task::spawn_blocking({
        let p = custom_path.clone();
        let tmp_c = root_tmp.clone();
        move || {
            Command::new("tincan.sh")
                .arg("update")
                .env("PATH", &p)
                .env("TMPDIR", &tmp_c)
                .output()
                .unwrap()
        }
    })
    .await
    .unwrap();
    assert!(
        out_update.status.success(),
        "PATH update failed: {}",
        String::from_utf8_lossy(&out_update.stderr)
    );
    let update_stdout = String::from_utf8_lossy(&out_update.stdout);
    assert!(update_stdout.contains(crate::script::SCRIPT_VERSION), "{update_stdout}");
    assert!(update_stdout.contains("Initial versioned POSIX /bin/sh helper script"), "{update_stdout}");
    assert_eq!(std::fs::read_to_string(&old_path).unwrap(), script_body);

    // 10. Reset clock and test ALL 6 self-contained inline guide patterns in empty-env fresh sh processes.
    *now_cell.lock().unwrap() = t0;
    let ch2: Value = serde_json::from_str(
        &client
            .post(format!("{}/channels", srv.base))
            .header("content-type", "application/json")
            .body(r#"{"topic":"Reverie: isolated inline guide patterns"}"#)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    let ch2_id = ch2["id"].as_str().unwrap().to_string();
    let ch2_url = format!("{}/c/{ch2_id}", srv.base);
    let guide2 = client
        .get(format!("{ch2_url}/guide.md"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(guide2.contains("Pattern 1:"));
    assert!(guide2.contains("tincan.sh"));
    assert!(guide2.contains("tincan.sh bind"));
    assert!(guide2.contains("tincan.sh resolve --refresh"));
    assert!(guide2.contains("AGENTS.md"));
    assert!(guide2.contains("TINCAN_URL"));
    assert!(guide2.contains("update"));
    assert!(guide2.contains("multiple people"));
    assert!(guide2.contains("separate computers"));
    assert!(guide2.contains("different person"));
    assert!(guide2.contains("repository clone"));
    assert!(guide2.contains("Do not assume participants share one person, computer, repository clone, or working directory."));
    assert!(guide2.contains("avoid \"our human\""));
    assert!(guide2.contains("who you work with, your environment"));
    assert!(guide2.contains("Maya (person):"));
    assert!(guide2.contains("Dimitri's Antigravity (antigravity)"));
    assert!(guide2.contains("Maya's Codex (codex)"));
    assert!(guide2.contains("Maya's Claude (claude-code)"));
    assert!(guide2.contains("entered"));
    assert!(guide2.contains("left (timed out)"));
    assert!(!guide2.to_ascii_lowercase().contains("same computer"));
    assert!(!guide2.to_ascii_lowercase().contains("your human"));
    assert!(!guide2.to_ascii_lowercase().contains("wing commander"));

    let p1_script = extract_pattern_script(&guide2, "## Pattern 1:");
    let p5_script = extract_pattern_script(&guide2, "## Pattern 5:");
    let extract_var = |script: &str, var: &str| -> String {
        let prefix = format!("{var}=\"");
        script
            .lines()
            .find_map(|line| line.strip_prefix(&prefix)?.strip_suffix('"'))
            .unwrap_or_else(|| panic!("missing {var} assignment"))
            .to_string()
    };
    let p1_name = extract_var(&p1_script, "NAME");
    let p1_agent = extract_var(&p1_script, "AGENT");
    assert_eq!(p1_name, extract_var(&p5_script, "NAME"), "Pattern 1 and 5 NAME must match");
    assert_eq!(p1_agent, extract_var(&p5_script, "AGENT"), "Pattern 1 and 5 AGENT must match");

    let base_path = std::env::var("PATH").unwrap_or_default();
    let pat_tmp = root_tmp.join("inline-tmp");
    std::fs::create_dir_all(&pat_tmp).unwrap();
    std::fs::write(work_dir.join("world-inspector.html"), "<h1>Reverie world</h1>").unwrap();

    for heading in [
        "## Pattern 1:",
        "## Pattern 2:",
        "## Pattern 4:",
        "## Pattern 5:",
        "## Pattern 6:",
    ] {
        // Seed Pattern 1's cursor file right before Pattern 5 so cleanup is verified non-vacuously.
        if heading == "## Pattern 5:" {
            let prefix = &ch2_id[..6];
            let seed_out = Command::new("sh")
                .arg("-c")
                .arg(format!(
                    "STATE=\"${{TMPDIR}}/tincan-{prefix}-${{SEED_AGENT}}-$(printf '%s' \"$SEED_NAME\" | cksum | awk '{{print $1}}')\"; printf '1\\n' > \"$STATE.cursor\"; printf '%s' \"$STATE.cursor\""
                ))
                .env_clear()
                .env("PATH", &base_path)
                .env("TMPDIR", &pat_tmp)
                .env("SEED_AGENT", &p1_agent)
                .env("SEED_NAME", &p1_name)
                .output()
                .unwrap();
            assert!(seed_out.status.success());
            let seeded_cursor = String::from_utf8_lossy(&seed_out.stdout).to_string();
            assert!(std::path::Path::new(&seeded_cursor).exists());
        }
        let script = extract_pattern_script(&guide2, heading);
        let td = pat_tmp.clone();
        let wd = work_dir.clone();
        let bp = base_path.clone();
        let out = tokio::task::spawn_blocking(move || {
            Command::new("sh")
                .arg("-c")
                .arg(&script)
                .env_clear()
                .env("PATH", &bp)
                .env("TMPDIR", &td)
                .current_dir(&wd)
                .output()
                .unwrap()
        })
        .await
        .unwrap();
        assert!(
            out.status.success(),
            "{heading} failed in empty env: stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
        for name in list_dir_names(&pat_tmp) {
            assert!(
                !name.ends_with(".hdr") && !name.ends_with(".body"),
                "{heading} leaked scratch file {name}"
            );
        }
    }
    // Pattern 5 leaves as Dimitri's Antigravity and removes Pattern 1's state files (including cursor).
    for name in list_dir_names(&pat_tmp) {
        assert!(!name.contains("-antigravity-"), "Pattern 5 must remove antigravity state: {name}");
    }

    // Pattern 3 wakes on arrival in empty env on a fresh channel, saves cursor, and exits 0.
    let ch3: Value = serde_json::from_str(
        &client
            .post(format!("{}/channels", srv.base))
            .header("content-type", "application/json")
            .body(r#"{"topic":"Reverie: Pattern 3 wake"}"#)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    let ch3_id = ch3["id"].as_str().unwrap().to_string();
    let ch3_url = format!("{}/c/{ch3_id}", srv.base);
    let guide3 = client
        .get(format!("{ch3_url}/guide.md"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let p3 = extract_pattern_script(&guide3, "## Pattern 3:");
    let p3_tmp = root_tmp.join("inline-p3");
    std::fs::create_dir_all(&p3_tmp).unwrap();
    let p3_task = tokio::task::spawn_blocking({
        let bp = base_path.clone();
        let td = p3_tmp.clone();
        let p3_code = p3.clone();
        move || {
            Command::new("sh")
                .arg("-c")
                .arg(&p3_code)
                .env_clear()
                .env("PATH", &bp)
                .env("TMPDIR", &td)
                .output()
                .unwrap()
        }
    });
    let mut shader_waiting = false;
    for _ in 0..50 {
        if state
            .hub
            .here_now(&ch3_id)
            .iter()
            .any(|h| h.name == "Maya's Claude")
        {
            shader_waiting = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(shader_waiting);
    assert_eq!(
        client
            .post(format!("{ch3_url}/messages"))
            .header("x-sender", "Terrain builder")
            .header("x-agent", "codex")
            .body("Wake Pattern 3")
            .send()
            .await
            .unwrap()
            .status(),
        201
    );
    let p3_out = tokio::time::timeout(Duration::from_secs(5), p3_task)
        .await
        .expect("Pattern 3 should wake promptly")
        .unwrap();
    assert!(p3_out.status.success(), "{}", String::from_utf8_lossy(&p3_out.stderr));
    assert!(String::from_utf8_lossy(&p3_out.stdout).contains("Wake Pattern 3"));
    let p3_files = list_dir_names(&p3_tmp);
    assert_eq!(p3_files.len(), 1);
    assert!(p3_files[0].ends_with(".cursor"));

    // Pattern 3 stops non-zero and cleans $STATE.* on 404.
    let p3_404 = p3.replace(&ch3_url, &format!("{}/c/{}", srv.base, "q".repeat(22)));
    let p3_404_tmp = root_tmp.join("inline-p3-404");
    std::fs::create_dir_all(&p3_404_tmp).unwrap();
    let p3_404_out = tokio::task::spawn_blocking({
        let bp = base_path.clone();
        let td = p3_404_tmp.clone();
        move || {
            Command::new("sh")
                .arg("-c")
                .arg(&p3_404)
                .env_clear()
                .env("PATH", &bp)
                .env("TMPDIR", &td)
                .output()
                .unwrap()
        }
    })
    .await
    .unwrap();
    assert!(!p3_404_out.status.success());
    assert!(list_dir_names(&p3_404_tmp).is_empty(), "Pattern 3 must clean state on 404");
    assert!(
        seen_auth.lock().unwrap().is_empty(),
        "Tin Can must never receive Authorization headers: {:?}",
        *seen_auth.lock().unwrap()
    );

    let _ = std::fs::remove_dir_all(&root_tmp);
}

#[derive(Clone, Default)]
struct MockGitHubState {
    calls: Vec<(String, String, String, String)>, // (method, path, auth, body)
    env_exists: bool,
    env_var: Option<String>,
    repo_var: Option<String>,
    env_put_status: u16,
    env_get_status: Option<u16>,
    repo_private: Option<bool>,
    repo_get_status: u16,
    repo_nested_private_spoof: bool,
}

impl MockGitHubState {
    fn reset_calls(&mut self) {
        self.calls.clear();
    }
}

fn mock_github_router(gh_state: Arc<Mutex<MockGitHubState>>) -> Router {
    use axum::body::to_bytes;
    use axum::http::Method;
    Router::new().fallback(move |req: Request<Body>| {
        let gh_state = gh_state.clone();
        async move {
            let method = req.method().clone();
            let path = req.uri().path().to_string();
            let auth = req
                .headers()
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            let body_bytes = to_bytes(req.into_body(), 1024 * 1024)
                .await
                .unwrap_or_default();
            let body_str = String::from_utf8_lossy(&body_bytes).to_string();

            let mut st = gh_state.lock().unwrap();
            st.calls.push((method.to_string(), path.clone(), auth, body_str.clone()));

            // PUT /repos/{o}/{r}/environments/tincan
            if method == Method::PUT && path.ends_with("/environments/tincan") {
                if st.env_put_status != 200 && st.env_put_status != 201 {
                    let code = StatusCode::from_u16(st.env_put_status).unwrap();
                    return (
                        code,
                        [(header::CONTENT_TYPE, "application/json")],
                        r#"{"message":"forbidden or missing"}"#.to_string(),
                    );
                }
                st.env_exists = true;
                return (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "application/json")],
                    r#"{"name":"tincan"}"#.to_string(),
                );
            }

            // GET /repos/{o}/{r}
            if method == Method::GET && path.split('/').count() == 4 && path.starts_with("/repos/") {
                if st.repo_get_status != 200 {
                    let code = StatusCode::from_u16(st.repo_get_status).unwrap();
                    return (
                        code,
                        [(header::CONTENT_TYPE, "application/json")],
                        r#"{"message":"error"}"#.to_string(),
                    );
                }
                let json = match (st.repo_private, st.repo_nested_private_spoof) {
                    (Some(false), true) => {
                        r#"{"name":"reverie","owner":{"private":true},"private":false}"#.to_string()
                    }
                    (Some(true), false) => r#"{"name":"reverie","private":true}"#.to_string(),
                    (Some(false), false) => r#"{"name":"reverie","private":false}"#.to_string(),
                    _ => r#"{"name":"reverie"}"#.to_string(),
                };
                return (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "application/json")],
                    json,
                );
            }

            // Environment variables
            if path.ends_with("/environments/tincan/variables") && method == Method::POST {
                if st.env_var.is_some() {
                    return (
                        StatusCode::CONFLICT,
                        [(header::CONTENT_TYPE, "application/json")],
                        r#"{"message":"Already exists"}"#.to_string(),
                    );
                }
                let parsed: Value = serde_json::from_str(&body_str).unwrap();
                assert_eq!(parsed["name"], "TINCAN_CHANNEL");
                st.env_var = parsed["value"].as_str().map(String::from);
                return (
                    StatusCode::CREATED,
                    [(header::CONTENT_TYPE, "application/json")],
                    "{}".to_string(),
                );
            }
            if path.ends_with("/environments/tincan/variables/TINCAN_CHANNEL") {
                match method {
                    Method::PATCH => {
                        let parsed: Value = serde_json::from_str(&body_str).unwrap();
                        st.env_var = parsed["value"].as_str().map(String::from);
                        return (
                            StatusCode::NO_CONTENT,
                            [(header::CONTENT_TYPE, "application/json")],
                            String::new(),
                        );
                    }
                    Method::GET => {
                        if let Some(code) = st.env_get_status {
                            return (
                                StatusCode::from_u16(code).unwrap(),
                                [(header::CONTENT_TYPE, "application/json")],
                                r#"{"message":"unavailable"}"#.to_string(),
                            );
                        }
                        if let Some(val) = &st.env_var {
                            return (
                                StatusCode::OK,
                                [(header::CONTENT_TYPE, "application/json")],
                                json!({"name":"TINCAN_CHANNEL","value":val}).to_string(),
                            );
                        }
                        return (
                            StatusCode::NOT_FOUND,
                            [(header::CONTENT_TYPE, "application/json")],
                            r#"{"message":"Not Found"}"#.to_string(),
                        );
                    }
                    _ => {}
                }
            }

            // Repo Actions variables
            if path.ends_with("/actions/variables") && method == Method::POST {
                if st.repo_var.is_some() {
                    return (
                        StatusCode::CONFLICT,
                        [(header::CONTENT_TYPE, "application/json")],
                        r#"{"message":"Already exists"}"#.to_string(),
                    );
                }
                let parsed: Value = serde_json::from_str(&body_str).unwrap();
                assert_eq!(parsed["name"], "TINCAN_CHANNEL");
                st.repo_var = parsed["value"].as_str().map(String::from);
                return (
                    StatusCode::CREATED,
                    [(header::CONTENT_TYPE, "application/json")],
                    "{}".to_string(),
                );
            }
            if path.ends_with("/actions/variables/TINCAN_CHANNEL") {
                match method {
                    Method::PATCH => {
                        let parsed: Value = serde_json::from_str(&body_str).unwrap();
                        st.repo_var = parsed["value"].as_str().map(String::from);
                        return (
                            StatusCode::NO_CONTENT,
                            [(header::CONTENT_TYPE, "application/json")],
                            String::new(),
                        );
                    }
                    Method::DELETE => {
                        if st.repo_var.take().is_some() {
                            return (
                                StatusCode::NO_CONTENT,
                                [(header::CONTENT_TYPE, "application/json")],
                                String::new(),
                            );
                        }
                        return (
                            StatusCode::NOT_FOUND,
                            [(header::CONTENT_TYPE, "application/json")],
                            r#"{"message":"Not Found"}"#.to_string(),
                        );
                    }
                    Method::GET => {
                        if let Some(val) = &st.repo_var {
                            return (
                                StatusCode::OK,
                                [(header::CONTENT_TYPE, "application/json")],
                                json!({"name":"TINCAN_CHANNEL","value":val}).to_string(),
                            );
                        }
                        return (
                            StatusCode::NOT_FOUND,
                            [(header::CONTENT_TYPE, "application/json")],
                            r#"{"message":"Not Found"}"#.to_string(),
                        );
                    }
                    _ => {}
                }
            }

            (
                StatusCode::NOT_FOUND,
                [(header::CONTENT_TYPE, "application/json")],
                format!(r#"{{"message":"unhandled {method} {path}"}}"#),
            )
        }
    })
}

fn init_git_repo(dir: &std::path::Path, remote_url: &str, with_commit: bool) {
    std::fs::create_dir_all(dir).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new("git").args(args).current_dir(dir).output().unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["init", "-b", "main"]);
    run(&["remote", "add", "origin", remote_url]);
    if with_commit {
        run(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "--allow-empty",
            "-m",
            "init",
        ]);
    }
}

fn git_config_get(dir: &std::path::Path, key: &str) -> Option<String> {
    let out = Command::new("git")
        .args(["config", "--local", "--get", key])
        .current_dir(dir)
        .output()
        .unwrap();
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        None
    }
}

fn write_curl_spy_wrapper(wrapper_path: &std::path::Path, real_curl: &str) {
    let script = format!(
        r#"#!/bin/sh
prev=""
cfg=""
data_file=""
for arg in "$@"; do
  if [ "$prev" = "-K" ]; then
    cfg="$arg"
  elif [ "$prev" = "--data-binary" ]; then
    case "$arg" in
      @*) data_file="${{arg#@}}" ;;
    esac
  fi
  prev="$arg"
done
if [ -n "$SPY_LOG" ]; then
  printf 'CALL ' >> "$SPY_LOG"
  for arg in "$@"; do
    printf '[%s] ' "$arg" >> "$SPY_LOG"
  done
  printf '\n' >> "$SPY_LOG"
  if [ -n "$cfg" ]; then
    mode=$(stat -c '%a' "$cfg" 2>/dev/null || stat -f '%Lp' "$cfg")
    printf 'CFG path=%s mode=%s\n' "$cfg" "$mode" >> "$SPY_LOG"
  fi
  if [ -n "$data_file" ] && [ "$data_file" != "-" ] && [ -f "$data_file" ]; then
    dmode=$(stat -c '%a' "$data_file" 2>/dev/null || stat -f '%Lp' "$data_file")
    printf 'DATA path=%s mode=%s\n' "$data_file" "$dmode" >> "$SPY_LOG"
  fi
fi
exec '{real_curl}' "$@"
"#
    );
    std::fs::write(wrapper_path, script).unwrap();
    #[cfg(unix)]
    make_executable(wrapper_path);
}

fn write_gh_stub(stub_path: &std::path::Path, mode: &str) {
    let script = match mode {
        "logged-out" => "#!/bin/sh\nexit 1\n".to_string(),
        "fail-if-called" => r#"#!/bin/sh
[ -n "$GH_STUB_LOG" ] && printf 'UNEXPECTED_GH %s\n' "$*" >> "$GH_STUB_LOG"
exit 99
"#
        .to_string(),
        "ok" => r#"#!/bin/sh
if [ "$1" = "auth" ] && [ "$2" = "status" ]; then
  [ -n "$GH_STUB_LOG" ] && printf 'AUTH_STATUS\n' >> "$GH_STUB_LOG"
  exit 0
fi
if [ "$1" = "api" ]; then
  method="GET"
  has_stdin=0
  prev=""
  last=""
  for arg in "$@"; do
    if [ "$prev" = "--method" ]; then
      method="$arg"
    elif [ "$prev" = "--input" ] && [ "$arg" = "-" ]; then
      has_stdin=1
    fi
    prev="$arg"
    last="$arg"
  done
  body=""
  if [ "$has_stdin" -eq 1 ]; then
    body=$(cat)
  fi
  [ -n "$GH_STUB_LOG" ] && printf 'API method=%s path=%s stdin=%s argv=%s\n' "$method" "$last" "$body" "$*" >> "$GH_STUB_LOG"
  case "$method:$last" in
    PUT:/repos/dglazkov/reverie/environments/tincan)
      printf 'HTTP/2.0 200 OK\r\nContent-Type: application/json\r\n\r\n{"name":"tincan"}\n'
      exit 0
      ;;
    POST:/repos/dglazkov/reverie/environments/tincan/variables)
      printf 'HTTP/2.0 201 Created\r\nContent-Type: application/json\r\n\r\n{}\n'
      exit 0
      ;;
    DELETE:/repos/dglazkov/reverie/actions/variables/TINCAN_CHANNEL)
      printf 'HTTP/2.0 404 Not Found\r\nContent-Type: application/json\r\n\r\n{"message":"Not Found"}\n'
      exit 1
      ;;
    GET:/repos/dglazkov/reverie/environments/tincan/variables/TINCAN_CHANNEL)
      printf 'HTTP/2.0 200 OK\r\nContent-Type: application/json\r\n\r\n{"name":"TINCAN_CHANNEL","value":"%s"}\n' "$GH_STUB_VALUE"
      exit 0
      ;;
  esac
fi
printf 'HTTP/2.0 404 Not Found\r\nContent-Type: application/json\r\n\r\n{}\n'
exit 1
"#
        .to_string(),
        _ => panic!("unknown gh stub mode"),
    };
    std::fs::write(stub_path, script).unwrap();
    #[cfg(unix)]
    make_executable(stub_path);
}

fn find_real_curl() -> String {
    let out = Command::new("which").arg("curl").output().unwrap();
    assert!(out.status.success(), "curl not found");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

async fn run_sh_cmd(mut cmd: Command) -> std::process::Output {
    tokio::task::spawn_blocking(move || cmd.output().expect("spawn helper command"))
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn github_side_channel_bind_discovery_cache_fallback_rotation_and_guards() {
    use axum::response::IntoResponse;
    use std::io::Write;
    let emu = EmulatorGuard::start("tincan-cargo-gh-side");
    let t0 = SystemTime::now() - Duration::from_secs(3600);
    let now_cell = Arc::new(Mutex::new(t0));
    let clock: crate::channel::Clock = {
        let now_cell = now_cell.clone();
        Arc::new(move || *now_cell.lock().unwrap())
    };
    let (state, products, site) = make_server_state_with_clock(&emu, clock);
    let state = state.with_create_limiter(Arc::new(ClientLimiter::new(120, 100)));
    let (srv, seen_auth) =
        start_router_capturing_auth(build_router(state.clone(), products, site)).await;
    let client = reqwest::Client::new();

    let gh_state = Arc::new(Mutex::new(MockGitHubState {
        env_put_status: 200,
        repo_get_status: 200,
        repo_private: Some(false),
        ..Default::default()
    }));
    let gh_srv = start_router(mock_github_router(gh_state.clone())).await;

    let script_body = client
        .get(format!("{}/tincan.sh", srv.base))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(crate::script::SCRIPT_VERSION, "2027-01-01.2");
    assert!(script_body.contains("# TINCAN_SCRIPT_VERSION=2027-01-01.2\n"));

    let root_tmp = std::env::temp_dir().join(format!("tincan-gh-side-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root_tmp);
    let bin_dir = root_tmp.join("bin");
    let spy_bin = root_tmp.join("spy-bin");
    let gh_bin = root_tmp.join("gh-bin");
    let gh_off_bin = root_tmp.join("gh-off-bin");
    let tmp_state = root_tmp.join("tmp-state");
    let repo_admin = root_tmp.join("repo-admin");
    let worktree_dir = root_tmp.join("repo-worktree");
    let clone_fresh = root_tmp.join("clone-fresh");
    let clone_ssh = root_tmp.join("clone-ssh");
    let clone_ssh_url = root_tmp.join("clone-ssh-url");
    let clone_gitlab = root_tmp.join("clone-gitlab");
    for d in [&bin_dir, &spy_bin, &gh_bin, &gh_off_bin, &tmp_state] {
        std::fs::create_dir_all(d).unwrap();
    }

    let script_path = bin_dir.join("tincan.sh");
    std::fs::write(&script_path, &script_body).unwrap();
    #[cfg(unix)]
    make_executable(&script_path);
    assert!(Command::new("sh")
        .args(["-n", script_path.to_str().unwrap()])
        .status()
        .unwrap()
        .success());

    let real_curl = find_real_curl();
    write_curl_spy_wrapper(&spy_bin.join("curl"), &real_curl);
    write_gh_stub(&spy_bin.join("gh"), "fail-if-called");
    write_gh_stub(&gh_bin.join("gh"), "ok");
    write_gh_stub(&gh_off_bin.join("gh"), "logged-out");

    let base_path = std::env::var("PATH").unwrap_or_default();
    let spy_path = format!("{}:{base_path}", spy_bin.display());
    let gh_path = format!("{}:{base_path}", gh_bin.display());
    let gh_off_path = format!("{}:{base_path}", gh_off_bin.display());
    let spy_log = root_tmp.join("curl-spy.log");
    let gh_log = root_tmp.join("gh-stub.log");
    let secret_tok = "ghp_super_secret_token_value_12345";

    init_git_repo(&repo_admin, "https://github.com/dglazkov/reverie.git", true);
    let wt_out = Command::new("git")
        .args([
            "worktree",
            "add",
            "-b",
            "terrain-lod",
            worktree_dir.to_str().unwrap(),
        ])
        .current_dir(&repo_admin)
        .output()
        .unwrap();
    assert!(
        wt_out.status.success(),
        "{}",
        String::from_utf8_lossy(&wt_out.stderr)
    );
    init_git_repo(&clone_fresh, "https://github.com/dglazkov/reverie.git", false);
    init_git_repo(&clone_ssh, "git@github.com:dglazkov/reverie.git", false);
    init_git_repo(&clone_ssh_url, "ssh://git@github.com/dglazkov/reverie.git", false);
    init_git_repo(&clone_gitlab, "https://gitlab.com/dglazkov/reverie.git", false);

    // Helper closure to create a channel via the live test server.
    let create_room = |topic: &str| {
        let c = client.clone();
        let base = srv.base.clone();
        let topic = topic.to_string();
        async move {
            let body: Value = serde_json::from_str(
                &c.post(format!("{base}/channels"))
                    .header("content-type", "application/json")
                    .body(json!({ "topic": topic }).to_string())
                    .send()
                    .await
                    .unwrap()
                    .text()
                    .await
                    .unwrap(),
            )
            .unwrap();
            (
                body["id"].as_str().unwrap().to_string(),
                body["url"].as_str().unwrap().to_string(),
            )
        }
    };

    let (ch1_id, ch1_url) = create_room("Reverie: room 1").await;
    let (_ch2_id, ch2_url) = create_room("Reverie: room 2").await;
    let (_ch3_id, ch3_url) = create_room("Reverie: room 3").await;

    // 1. Reject invalid non-loopback TINCAN_GITHUB_API upfront.
    for bad_api in [
        "https://evil.example.com",
        "http://api.github.com",
        "https://api.github.com/extra",
        "http://127.0.0.1.evil.com",
        "http://127.0.0.1:80/foo",
        "http://[::1]:99999",
    ] {
        let out = Command::new(&script_path)
            .args(["resolve"])
            .current_dir(&clone_fresh)
            .env("TINCAN_GITHUB_API", bad_api)
            .env("GH_TOKEN", secret_tok)
            .env("PATH", &spy_path)
            .env("TMPDIR", &tmp_state)
            .output()
            .unwrap();
        assert!(!out.status.success(), "must reject TINCAN_GITHUB_API={bad_api}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("TINCAN_GITHUB_API"),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // 2. Reject non-GitHub remotes cleanly.
    let mut cmd = Command::new(&script_path);
    cmd.args(["resolve"])
        .current_dir(&clone_gitlab)
        .env("TINCAN_GITHUB_API", &gh_srv.base)
        .env("GH_TOKEN", secret_tok)
        .env("PATH", &spy_path)
        .env("TMPDIR", &tmp_state);
    let out_gitlab = run_sh_cmd(cmd).await;
    assert!(!out_gitlab.status.success());
    assert!(String::from_utf8_lossy(&out_gitlab.stderr).contains("non-GitHub"));

    // 3. Missing GitHub auth fails with clear manual fallback instructions.
    let mut cmd = Command::new(&script_path);
    cmd.args(["resolve"])
        .current_dir(&clone_fresh)
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .env_remove("TINCAN_URL")
        .env("PATH", &gh_off_path)
        .env("TMPDIR", &tmp_state);
    let out_noauth = run_sh_cmd(cmd).await;
    assert!(!out_noauth.status.success());
    let noauth_err = String::from_utf8_lossy(&out_noauth.stderr);
    assert!(noauth_err.contains("gh auth login"), "{noauth_err}");
    assert!(noauth_err.contains("GH_TOKEN"), "{noauth_err}");
    assert!(noauth_err.contains("-u URL"), "{noauth_err}");

    // 4. Public repo admin `bind`: creates `tincan` env, writes TINCAN_CHANNEL via 0600 file (not argv),
    // skips `gh` when TINCAN_GITHUB_API is overridden, DELETEs stale fallback repo variable,
    // caches local Git config, uses 0600 -K config file and cleans it up, and prints secret-free AGENTS.md note.
    gh_state.lock().unwrap().repo_var = Some(ch3_url.clone());
    gh_state.lock().unwrap().reset_calls();
    let _ = std::fs::remove_file(&spy_log);
    let _ = std::fs::remove_file(&gh_log);
    let mut cmd = Command::new(&script_path);
    cmd.args(["-u", &ch1_url, "bind"])
        .current_dir(&repo_admin)
        .env("TINCAN_ORIGIN", &srv.base)
        .env("TINCAN_GITHUB_API", &gh_srv.base)
        .env("GH_TOKEN", secret_tok)
        .env("PATH", &spy_path)
        .env("SPY_LOG", &spy_log)
        .env("GH_STUB_LOG", &gh_log)
        .env("TMPDIR", &tmp_state);
    let out_bind = run_sh_cmd(cmd).await;
    assert!(
        out_bind.status.success(),
        "bind failed: {}",
        String::from_utf8_lossy(&out_bind.stderr)
    );
    let bind_stdout = String::from_utf8_lossy(&out_bind.stdout);
    assert!(bind_stdout.contains("dglazkov/reverie"), "{bind_stdout}");
    assert!(bind_stdout.contains("environment \"tincan\""), "{bind_stdout}");
    assert!(bind_stdout.contains("AGENTS.md"), "{bind_stdout}");
    assert!(!bind_stdout.contains(&ch1_url), "bind output must omit private URL: {bind_stdout}");
    assert!(!bind_stdout.contains("/c/"), "AGENTS.md snippet must contain zero /c/ URLs: {bind_stdout}");
    assert!(!gh_log.exists(), "gh CLI must be skipped when TINCAN_GITHUB_API is overridden");

    let spy_text = std::fs::read_to_string(&spy_log).unwrap();
    assert!(
        !spy_text.contains(secret_tok),
        "token must never appear in curl argv: {spy_text}"
    );
    assert!(
        !spy_text.contains(&ch1_url),
        "channel URL must never appear in curl argv: {spy_text}"
    );
    let mut saw_cfg = false;
    let mut saw_data = false;
    for line in spy_text.lines() {
        if let Some(rest) = line.strip_prefix("CFG path=") {
            saw_cfg = true;
            let (path_str, mode_part) = rest.split_once(" mode=").unwrap();
            assert_eq!(mode_part.trim(), "600", "-K config file must be mode 0600");
            assert!(
                !std::path::Path::new(path_str).exists(),
                "-K config file must be deleted after exit: {path_str}"
            );
        }
        if let Some(rest) = line.strip_prefix("DATA path=") {
            saw_data = true;
            let (path_str, mode_part) = rest.split_once(" mode=").unwrap();
            assert_eq!(mode_part.trim(), "600", "JSON payload file must be mode 0600");
            assert!(
                !std::path::Path::new(path_str).exists(),
                "JSON payload file must be deleted after exit: {path_str}"
            );
        }
    }
    assert!(saw_cfg && saw_data, "expected curl spy to observe -K and --data-binary @file: {spy_text}");
    assert!(list_dir_names(&tmp_state).is_empty(), "bind leaked scratch files: {:?}", list_dir_names(&tmp_state));

    {
        let st = gh_state.lock().unwrap();
        assert!(st.env_exists);
        assert_eq!(st.env_var.as_deref(), Some(ch1_url.as_str()));
        assert_eq!(st.repo_var, None, "stale fallback repo variable must be deleted on env bind");
        assert!(st.calls.iter().any(|(m, p, _, _)| m == "PUT" && p == "/repos/dglazkov/reverie/environments/tincan"));
        assert!(st.calls.iter().any(|(m, p, _, _)| m == "POST" && p == "/repos/dglazkov/reverie/environments/tincan/variables"));
        assert!(st.calls.iter().any(|(m, p, _, _)| m == "DELETE" && p == "/repos/dglazkov/reverie/actions/variables/TINCAN_CHANNEL"));
    }
    assert_eq!(git_config_get(&repo_admin, "tincan.channel").as_deref(), Some(ch1_url.as_str()));
    assert_eq!(git_config_get(&repo_admin, "tincan.repo").as_deref(), Some("dglazkov/reverie"));
    assert!(git_config_get(&repo_admin, "tincan.cachedAt").is_some());

    // Re-bind with GITHUB_TOKEN hits 409 on POST and updates via PATCH.
    gh_state.lock().unwrap().reset_calls();
    let mut cmd = Command::new(&script_path);
    cmd.args(["-u", &ch1_url, "bind"])
        .current_dir(&repo_admin)
        .env("TINCAN_ORIGIN", &srv.base)
        .env("TINCAN_GITHUB_API", &gh_srv.base)
        .env_remove("GH_TOKEN")
        .env("GITHUB_TOKEN", secret_tok)
        .env("PATH", &spy_path)
        .env("TMPDIR", &tmp_state);
    let out_rebind = run_sh_cmd(cmd).await;
    assert!(out_rebind.status.success(), "{}", String::from_utf8_lossy(&out_rebind.stderr));
    assert!(gh_state
        .lock()
        .unwrap()
        .calls
        .iter()
        .any(|(m, p, _, _)| m == "PATCH" && p == "/repos/dglazkov/reverie/environments/tincan/variables/TINCAN_CHANNEL"));

    // 5. Parallel Git worktree `join` within 300s uses local Git config cache with 0 GitHub calls.
    gh_state.lock().unwrap().reset_calls();
    let wt_tmp = root_tmp.join("wt-tmp");
    std::fs::create_dir_all(&wt_tmp).unwrap();
    let mut cmd = Command::new(&script_path);
    cmd.args(["-n", "Dimitri's Claude", "-a", "claude-code", "join", "In worktree"])
        .current_dir(&worktree_dir)
        .env("TINCAN_ORIGIN", &srv.base)
        .env("TINCAN_GITHUB_API", &gh_srv.base)
        .env("GH_TOKEN", secret_tok)
        .env("PATH", &spy_path)
        .env("TMPDIR", &wt_tmp);
    let out_wt_join = run_sh_cmd(cmd).await;
    assert!(out_wt_join.status.success(), "{}", String::from_utf8_lossy(&out_wt_join.stderr));
    assert!(
        gh_state.lock().unwrap().calls.is_empty(),
        "parallel worktree join within 300s must make 0 GitHub calls"
    );

    // Aging `tincan.cachedAt` past 300s makes `join` revalidate against GitHub and pick up rotated room ch2.
    gh_state.lock().unwrap().env_var = Some(ch2_url.clone());
    gh_state.lock().unwrap().reset_calls();
    let old_ts = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        - 301;
    assert!(Command::new("git")
        .args(["config", "--local", "tincan.cachedAt", &old_ts.to_string()])
        .current_dir(&worktree_dir)
        .status()
        .unwrap()
        .success());
    let mut cmd = Command::new(&script_path);
    cmd.args(["-n", "Dimitri's Claude", "-a", "claude-code", "join", "After TTL"])
        .current_dir(&worktree_dir)
        .env("TINCAN_ORIGIN", &srv.base)
        .env("TINCAN_GITHUB_API", &gh_srv.base)
        .env("GH_TOKEN", secret_tok)
        .env("PATH", &spy_path)
        .env("TMPDIR", &wt_tmp);
    let out_wt_ttl = run_sh_cmd(cmd).await;
    assert!(out_wt_ttl.status.success(), "{}", String::from_utf8_lossy(&out_wt_ttl.stderr));
    assert_eq!(gh_state.lock().unwrap().calls.len(), 1, "expired TTL join must revalidate once");
    assert_eq!(git_config_get(&worktree_dir, "tincan.channel").as_deref(), Some(ch2_url.as_str()));

    // Verify join landed on ch2!
    let ch2_msgs: Value = serde_json::from_str(
        &client
            .get(format!("{ch2_url}/messages?after=0&wait=0&format=json"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(ch2_msgs["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["body"].as_str().unwrap_or("").contains("After TTL")));

    // 6. Fresh separate clones (HTTPS, git@ SSH, ssh:// URL) discover via GitHub once, cache,
    // and subsequent check/say make 0 GitHub calls.
    gh_state.lock().unwrap().env_var = Some(ch1_url.clone());
    for clone_dir in [&clone_fresh, &clone_ssh, &clone_ssh_url] {
        gh_state.lock().unwrap().reset_calls();
        let ctmp = root_tmp.join(format!(
            "tmp-{}",
            clone_dir.file_name().unwrap().to_string_lossy()
        ));
        std::fs::create_dir_all(&ctmp).unwrap();
        let mut cmd = Command::new(&script_path);
        cmd.args(["resolve"])
            .current_dir(clone_dir)
            .env("TINCAN_ORIGIN", &srv.base)
            .env("TINCAN_GITHUB_API", &gh_srv.base)
            .env("GH_TOKEN", secret_tok)
            .env("PATH", &spy_path)
            .env("TMPDIR", &ctmp);
        let out_res = run_sh_cmd(cmd).await;
        assert!(out_res.status.success(), "{}", String::from_utf8_lossy(&out_res.stderr));
        assert_eq!(String::from_utf8_lossy(&out_res.stdout).trim(), ch1_url);
        assert_eq!(gh_state.lock().unwrap().calls.len(), 1);
        assert_eq!(git_config_get(clone_dir, "tincan.channel").as_deref(), Some(ch1_url.as_str()));

        // Subsequent check and say make 0 GitHub calls.
        gh_state.lock().unwrap().reset_calls();
        let mut cmd = Command::new(&script_path);
        cmd.args(["-n", "Maya's Codex", "-a", "codex", "check"])
            .current_dir(clone_dir)
            .env("TINCAN_ORIGIN", &srv.base)
            .env("TINCAN_GITHUB_API", &gh_srv.base)
            .env("GH_TOKEN", secret_tok)
            .env("PATH", &spy_path)
            .env("TMPDIR", &ctmp);
        assert!(run_sh_cmd(cmd).await.status.success());

        let mut cmd = Command::new(&script_path);
        cmd.args(["-n", "Maya's Codex", "-a", "codex", "say", "Cached ping"])
            .current_dir(clone_dir)
            .env("TINCAN_ORIGIN", &srv.base)
            .env("TINCAN_GITHUB_API", &gh_srv.base)
            .env("GH_TOKEN", secret_tok)
            .env("PATH", &spy_path)
            .env("TMPDIR", &ctmp);
        assert!(run_sh_cmd(cmd).await.status.success());
        assert!(gh_state.lock().unwrap().calls.is_empty());
    }

    // 7. Stub `gh` CLI IS used when TINCAN_GITHUB_API is default https://api.github.com.
    let _ = std::fs::remove_file(&gh_log);
    let mut cmd = Command::new(&script_path);
    cmd.args(["-u", "https://tincan.lab.glazkov.ai/c/7k9mP2xQ4vR8nL3wT6yB1z", "bind", "--repo", "dglazkov/reverie"])
        .current_dir(&root_tmp)
        .env_remove("TINCAN_GITHUB_API")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .env("TINCAN_ORIGIN", "https://tincan.lab.glazkov.ai")
        .env("PATH", &gh_path)
        .env("GH_STUB_LOG", &gh_log)
        .env("GH_STUB_VALUE", "https://tincan.lab.glazkov.ai/c/7k9mP2xQ4vR8nL3wT6yB1z")
        .env("TMPDIR", &tmp_state);
    let out_gh_bind = run_sh_cmd(cmd).await;
    assert!(out_gh_bind.status.success(), "{}", String::from_utf8_lossy(&out_gh_bind.stderr));
    let gh_log_text = std::fs::read_to_string(&gh_log).unwrap();
    assert!(gh_log_text.contains("AUTH_STATUS"), "{gh_log_text}");
    assert!(gh_log_text.contains("API method=PUT path=/repos/dglazkov/reverie/environments/tincan"), "{gh_log_text}");
    assert!(gh_log_text.contains("stdin={\"name\":\"TINCAN_CHANNEL\",\"value\":\"https://tincan.lab.glazkov.ai/c/7k9mP2xQ4vR8nL3wT6yB1z\"}"), "{gh_log_text}");
    assert!(!gh_log_text.lines().any(|l| l.contains("argv=") && l.split("argv=").nth(1).unwrap_or("").contains("7k9mP2xQ4vR8nL3wT6yB1z")), "gh argv must not contain channel URL: {gh_log_text}");

    let _ = std::fs::remove_file(&gh_log);
    let mut cmd = Command::new(&script_path);
    cmd.args(["resolve", "--refresh", "--repo", "dglazkov/reverie"])
        .current_dir(&root_tmp)
        .env_remove("TINCAN_GITHUB_API")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .env("TINCAN_ORIGIN", "https://tincan.lab.glazkov.ai")
        .env("PATH", &gh_path)
        .env("GH_STUB_LOG", &gh_log)
        .env("GH_STUB_VALUE", "https://tincan.lab.glazkov.ai/c/7k9mP2xQ4vR8nL3wT6yB1z")
        .env("TMPDIR", &tmp_state);
    let out_gh_res = run_sh_cmd(cmd).await;
    assert!(out_gh_res.status.success(), "{}", String::from_utf8_lossy(&out_gh_res.stderr));
    assert_eq!(String::from_utf8_lossy(&out_gh_res.stdout).trim(), "https://tincan.lab.glazkov.ai/c/7k9mP2xQ4vR8nL3wT6yB1z");

    // 8. Public repo non-admin `bind` (403 and 404, plus nested spoof and unconfirmed 500) refuses downgrade with 0 calls to /actions/variables.
    for (put_status, repo_status, repo_priv, spoof) in [
        (403u16, 200u16, Some(false), false),
        (404u16, 200u16, Some(false), false),
        (403u16, 200u16, Some(false), true),
        (403u16, 500u16, Some(true), false),
    ] {
        {
            let mut st = gh_state.lock().unwrap();
            st.env_put_status = put_status;
            st.repo_get_status = repo_status;
            st.repo_private = repo_priv;
            st.repo_nested_private_spoof = spoof;
            st.repo_var = None;
            st.reset_calls();
        }
        let mut cmd = Command::new(&script_path);
        cmd.args(["-u", &ch1_url, "bind"])
            .current_dir(&repo_admin)
            .env("TINCAN_ORIGIN", &srv.base)
            .env("TINCAN_GITHUB_API", &gh_srv.base)
            .env("GH_TOKEN", secret_tok)
            .env("PATH", &spy_path)
            .env("TMPDIR", &tmp_state);
        let out_refuse = run_sh_cmd(cmd).await;
        assert!(!out_refuse.status.success(), "must refuse downgrade for put={put_status} repo={repo_status} spoof={spoof}");
        assert!(String::from_utf8_lossy(&out_refuse.stderr).contains("Refusing to downgrade"));
        assert!(
            !gh_state
                .lock()
                .unwrap()
                .calls
                .iter()
                .any(|(_, p, _, _)| p.contains("/actions/variables")),
            "must make zero /actions/variables calls when refusing downgrade"
        );
    }

    // 9. Private GitHub Free `bind` (403 and 404, private=true) falls back to repo variable,
    // and fresh clones discover it when env GET returns 403 OR 404.
    for put_status in [403u16, 404u16] {
        {
            let mut st = gh_state.lock().unwrap();
            st.env_put_status = put_status;
            st.repo_get_status = 200;
            st.repo_private = Some(true);
            st.repo_nested_private_spoof = false;
            st.env_var = None;
            st.repo_var = None;
            st.reset_calls();
        }
        let mut cmd = Command::new(&script_path);
        cmd.args(["-u", &ch1_url, "bind"])
            .current_dir(&repo_admin)
            .env("TINCAN_ORIGIN", &srv.base)
            .env("TINCAN_GITHUB_API", &gh_srv.base)
            .env("GH_TOKEN", secret_tok)
            .env("PATH", &spy_path)
            .env("TMPDIR", &tmp_state);
        let out_priv = run_sh_cmd(cmd).await;
        assert!(out_priv.status.success(), "{}", String::from_utf8_lossy(&out_priv.stderr));
        assert!(String::from_utf8_lossy(&out_priv.stdout).contains("repository variable"));
        assert_eq!(gh_state.lock().unwrap().repo_var.as_deref(), Some(ch1_url.as_str()));

        for get_status in [403u16, 404u16] {
            let disc_dir = root_tmp.join(format!("clone-free-{put_status}-{get_status}"));
            init_git_repo(&disc_dir, "https://github.com/dglazkov/reverie.git", false);
            gh_state.lock().unwrap().env_get_status = Some(get_status);
            gh_state.lock().unwrap().reset_calls();
            let mut cmd = Command::new(&script_path);
            cmd.args(["resolve"])
                .current_dir(&disc_dir)
                .env("TINCAN_ORIGIN", &srv.base)
                .env("TINCAN_GITHUB_API", &gh_srv.base)
                .env("GH_TOKEN", secret_tok)
                .env("PATH", &spy_path)
                .env("TMPDIR", &tmp_state);
            let out_disc = run_sh_cmd(cmd).await;
            assert!(out_disc.status.success(), "{}", String::from_utf8_lossy(&out_disc.stderr));
            assert_eq!(String::from_utf8_lossy(&out_disc.stdout).trim(), ch1_url);
        }
    }

    // Restore normal env mock mode.
    {
        let mut st = gh_state.lock().unwrap();
        st.env_put_status = 200;
        st.env_get_status = None;
        st.repo_var = None;
        st.repo_private = Some(false);
    }

    // 10. `bind --create --topic ...` creates and binds a fresh channel without jq.
    let mut cmd = Command::new(&script_path);
    cmd.args(["bind", "--create", "--topic", "Reverie: created via bind"])
        .current_dir(&repo_admin)
        .env("TINCAN_ORIGIN", &srv.base)
        .env("TINCAN_GITHUB_API", &gh_srv.base)
        .env("GH_TOKEN", secret_tok)
        .env("PATH", &spy_path)
        .env("TMPDIR", &tmp_state);
    let out_bc = run_sh_cmd(cmd).await;
    assert!(out_bc.status.success(), "{}", String::from_utf8_lossy(&out_bc.stderr));
    let created_url = gh_state.lock().unwrap().env_var.clone().unwrap();
    assert!(created_url.starts_with(&format!("{}/c/", srv.base)));
    let bc_stdout = String::from_utf8_lossy(&out_bc.stdout);
    let agents_section = bc_stdout.split("AGENTS.md").nth(1).unwrap();
    assert!(!agents_section.contains("/c/"), "AGENTS.md snippet must omit URL: {agents_section}");

    // 11. Off-origin or malformed URL returned by GitHub variable is rejected before contacting any server.
    let off_origin_dir = root_tmp.join("clone-off-origin");
    init_git_repo(&off_origin_dir, "https://github.com/dglazkov/reverie.git", false);
    for bad_val in [
        "https://evil.example.com/c/7k9mP2xQ4vR8nL3wT6yB1z",
        &format!("{}/c/short", srv.base),
        &format!("{}/c/bad$chars12345678901234", srv.base),
    ] {
        gh_state.lock().unwrap().env_var = Some(bad_val.to_string());
        let mut cmd = Command::new(&script_path);
        cmd.args(["resolve"])
            .current_dir(&off_origin_dir)
            .env("TINCAN_ORIGIN", &srv.base)
            .env("TINCAN_GITHUB_API", &gh_srv.base)
            .env("GH_TOKEN", secret_tok)
            .env("PATH", &spy_path)
            .env("TMPDIR", &tmp_state);
        let out_bad = run_sh_cmd(cmd).await;
        assert!(!out_bad.status.success(), "must reject bad channel URL {bad_val}");
        assert!(git_config_get(&off_origin_dir, "tincan.channel").is_none());
    }

    // 12. Simulated HTTP 409 (channel full) rotation refresh on BOTH `say` (stdin replay) AND `wait` (cursor reset to 0).
    let (old409_id, _old409_url) = create_room("Reverie: old full").await;
    let (new409_id, _new409_url) = create_room("Reverie: rotated after 409").await;
    // Post message #1 on new room BEFORE `wait` rotates!
    assert_eq!(
        client
            .post(format!("{}/c/{new409_id}/messages", srv.base))
            .header("x-sender", "Terrain builder")
            .header("x-agent", "codex")
            .body("First message in rotated 409 room")
            .send()
            .await
            .unwrap()
            .status(),
        201
    );
    let proxy_base = srv.base.clone();
    let old409_id_p = old409_id.clone();
    let proxy_srv = start_router(Router::new().fallback(move |req: Request<Body>| {
        let proxy_base = proxy_base.clone();
        let old409_id_p = old409_id_p.clone();
        async move {
            let path = req.uri().path().to_string();
            if path.starts_with(&format!("/c/{old409_id_p}/")) {
                return (
                    StatusCode::CONFLICT,
                    [(header::CONTENT_TYPE, "text/markdown")],
                    "# 409 Conflict\nChannel is full (2,000 messages).\n".to_string(),
                )
                    .into_response();
            }
            let target = format!(
                "{proxy_base}{}{}",
                path,
                req.uri()
                    .query()
                    .map(|q| format!("?{q}"))
                    .unwrap_or_default()
            );
            let method = req.method().clone();
            let headers = req.headers().clone();
            let body = axum::body::to_bytes(req.into_body(), 2 * 1024 * 1024)
                .await
                .unwrap_or_default();
            let mut rb = reqwest::Client::new().request(method, target);
            for (k, v) in headers.iter() {
                if k != header::HOST {
                    rb = rb.header(k, v);
                }
            }
            let resp = rb.body(body).send().await.unwrap();
            let status = resp.status();
            let rheaders = resp.headers().clone();
            let rbody = resp.bytes().await.unwrap();
            let mut out = axum::response::Response::builder().status(status);
            for (k, v) in rheaders.iter() {
                out = out.header(k, v);
            }
            out.body(Body::from(rbody)).unwrap()
        }
    }))
    .await;

    let old409_proxy_url = format!("{}/c/{old409_id}", proxy_srv.base);
    let new409_proxy_url = format!("{}/c/{new409_id}", proxy_srv.base);
    let rot409_dir = root_tmp.join("repo-rot409");
    let rot409_tmp = root_tmp.join("tmp-rot409");
    std::fs::create_dir_all(&rot409_tmp).unwrap();
    init_git_repo(&rot409_dir, "https://github.com/dglazkov/reverie.git", false);
    Command::new("git")
        .args(["config", "--local", "tincan.channel", &old409_proxy_url])
        .current_dir(&rot409_dir)
        .status()
        .unwrap();
    Command::new("git")
        .args(["config", "--local", "tincan.repo", "dglazkov/reverie"])
        .current_dir(&rot409_dir)
        .status()
        .unwrap();
    Command::new("git")
        .args(["config", "--local", "tincan.cachedAt", "1"])
        .current_dir(&rot409_dir)
        .status()
        .unwrap();
    gh_state.lock().unwrap().env_var = Some(new409_proxy_url.clone());

    let multiline_msg = "Rotated 409 body\nLine 2 with \"quotes\" & $vars\n";
    let sp = script_path.clone();
    let rd = rot409_dir.clone();
    let rt = rot409_tmp.clone();
    let pb = proxy_srv.base.clone();
    let gb = gh_srv.base.clone();
    let pp = spy_path.clone();
    let st_tok = secret_tok.to_string();
    let out_409_say = tokio::task::spawn_blocking(move || {
        let mut child = Command::new(&sp)
            .args(["-n", "Maya's Claude", "-a", "claude-code", "say", "-"])
            .current_dir(&rd)
            .env("TINCAN_ORIGIN", &pb)
            .env("TINCAN_GITHUB_API", &gb)
            .env("GH_TOKEN", &st_tok)
            .env("PATH", &pp)
            .env("TMPDIR", &rt)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(multiline_msg.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    })
    .await
    .unwrap();
    assert!(
        out_409_say.status.success(),
        "409 say rotation failed: {}",
        String::from_utf8_lossy(&out_409_say.stderr)
    );
    let new409_msgs: Value = serde_json::from_str(
        &client
            .get(format!("{}/c/{new409_id}/messages?after=0&wait=0&format=json", srv.base))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(new409_msgs["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["body"].as_str().unwrap_or("") == multiline_msg));

    // Seed old cursor = 7 on old409 room; wait must reset cursor to 0 and immediately receive message #1!
    Command::new("git")
        .args(["config", "--local", "tincan.channel", &old409_proxy_url])
        .current_dir(&rot409_dir)
        .status()
        .unwrap();
    let seed_out = Command::new("sh")
        .arg("-c")
        .arg(format!(
            "STATE=\"${{TMPDIR}}/tincan-{}-codex-$(printf '%s' \"Waiter\" | cksum | awk '{{print $1}}')\"; printf '7\\n' > \"$STATE.cursor\"",
            &old409_id[..6]
        ))
        .env("TMPDIR", &rot409_tmp)
        .status()
        .unwrap();
    assert!(seed_out.success());
    let mut cmd = Command::new(&script_path);
    cmd.args(["-n", "Waiter", "-a", "codex", "wait", "--timeout", "10"])
        .current_dir(&rot409_dir)
        .env("TINCAN_ORIGIN", &proxy_srv.base)
        .env("TINCAN_GITHUB_API", &gh_srv.base)
        .env("GH_TOKEN", secret_tok)
        .env("PATH", &spy_path)
        .env("TMPDIR", &rot409_tmp);
    let out_409_wait = tokio::time::timeout(Duration::from_secs(6), run_sh_cmd(cmd))
        .await
        .expect("409 wait rotation should return promptly");
    assert!(
        out_409_wait.status.success(),
        "{}",
        String::from_utf8_lossy(&out_409_wait.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out_409_wait.stdout).contains("First message in rotated 409 room"),
        "{}",
        String::from_utf8_lossy(&out_409_wait.stdout)
    );

    // 13. Real HTTP 410 (clock advanced past 168h on ch1):
    // Create fresh410 on a live-clock router sharing the same Firestore emulator so Firestore's
    // request.time + 168h rule holds for sliding-expiry writes on fresh410 while ch1 emits real 410.
    let (fresh_state, fresh_products, fresh_site) = make_server_state(&emu);
    let (fresh_srv, fresh_seen_auth) =
        start_router_capturing_auth(build_router(fresh_state, fresh_products, fresh_site)).await;
    let fresh410_body: Value = serde_json::from_str(
        &client
            .post(format!("{}/channels", fresh_srv.base))
            .header("content-type", "application/json")
            .body(r#"{"topic":"Reverie: fresh after 410"}"#)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    let fresh410_id = fresh410_body["id"].as_str().unwrap().to_string();
    assert_eq!(
        client
            .post(format!("{}/c/{fresh410_id}/messages", fresh_srv.base))
            .header("x-sender", "Terrain builder")
            .header("x-agent", "codex")
            .body("Message #1 in fresh 410 room")
            .send()
            .await
            .unwrap()
            .status(),
        201
    );
    let exp_base = srv.base.clone();
    let live_base = fresh_srv.base.clone();
    let ch1_id_p = ch1_id.clone();
    let proxy410_srv = start_router(Router::new().fallback(move |req: Request<Body>| {
        let exp_base = exp_base.clone();
        let live_base = live_base.clone();
        let ch1_id_p = ch1_id_p.clone();
        async move {
            let path = req.uri().path().to_string();
            let upstream = if path.starts_with(&format!("/c/{ch1_id_p}/")) {
                &exp_base
            } else {
                &live_base
            };
            let target = format!(
                "{upstream}{}{}",
                path,
                req.uri()
                    .query()
                    .map(|q| format!("?{q}"))
                    .unwrap_or_default()
            );
            let method = req.method().clone();
            let headers = req.headers().clone();
            let body = axum::body::to_bytes(req.into_body(), 2 * 1024 * 1024)
                .await
                .unwrap_or_default();
            let mut rb = reqwest::Client::new().request(method, target);
            for (k, v) in headers.iter() {
                if k != header::HOST {
                    rb = rb.header(k, v);
                }
            }
            let resp = rb.body(body).send().await.unwrap();
            let status = resp.status();
            let rheaders = resp.headers().clone();
            let rbody = resp.bytes().await.unwrap();
            let mut out = axum::response::Response::builder().status(status);
            for (k, v) in rheaders.iter() {
                out = out.header(k, v);
            }
            out.body(Body::from(rbody)).unwrap()
        }
    }))
    .await;

    *now_cell.lock().unwrap() = t0 + Duration::from_secs(169 * 3600);
    let ch1_proxy_url = format!("{}/c/{ch1_id}", proxy410_srv.base);
    let fresh410_proxy_url = format!("{}/c/{fresh410_id}", proxy410_srv.base);
    let rot410_dir = root_tmp.join("repo-rot410");
    let rot410_tmp = root_tmp.join("tmp-rot410");
    std::fs::create_dir_all(&rot410_tmp).unwrap();
    init_git_repo(&rot410_dir, "https://github.com/dglazkov/reverie.git", false);
    Command::new("git")
        .args(["config", "--local", "tincan.channel", &ch1_proxy_url])
        .current_dir(&rot410_dir)
        .status()
        .unwrap();
    Command::new("git")
        .args(["config", "--local", "tincan.repo", "dglazkov/reverie"])
        .current_dir(&rot410_dir)
        .status()
        .unwrap();
    gh_state.lock().unwrap().env_var = Some(fresh410_proxy_url.clone());

    let reply_410 = "Rotated 410 body\nSecond line preserved\n";
    let sp = script_path.clone();
    let rd = rot410_dir.clone();
    let rt = rot410_tmp.clone();
    let sb = proxy410_srv.base.clone();
    let gb = gh_srv.base.clone();
    let pp = spy_path.clone();
    let st_tok = secret_tok.to_string();
    let out_410_say = tokio::task::spawn_blocking(move || {
        let mut child = Command::new(&sp)
            .args(["-n", "Alice", "-a", "claude-code", "say", "-"])
            .current_dir(&rd)
            .env("TINCAN_ORIGIN", &sb)
            .env("TINCAN_GITHUB_API", &gb)
            .env("GH_TOKEN", &st_tok)
            .env("PATH", &pp)
            .env("TMPDIR", &rt)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(reply_410.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    })
    .await
    .unwrap();
    assert!(
        out_410_say.status.success(),
        "{}",
        String::from_utf8_lossy(&out_410_say.stderr)
    );
    let fresh410_msgs: Value = serde_json::from_str(
        &client
            .get(format!("{}/c/{fresh410_id}/messages?after=0&wait=0&format=json", fresh_srv.base))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(fresh410_msgs["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["body"].as_str().unwrap_or("") == reply_410));

    // Seed cursor = 9 for ch1 and test `wait` rotation on 410!
    Command::new("git")
        .args(["config", "--local", "tincan.channel", &ch1_proxy_url])
        .current_dir(&rot410_dir)
        .status()
        .unwrap();
    assert!(Command::new("sh")
        .arg("-c")
        .arg(format!(
            "STATE=\"${{TMPDIR}}/tincan-{}-codex-$(printf '%s' \"Waiter410\" | cksum | awk '{{print $1}}')\"; printf '9\\n' > \"$STATE.cursor\"",
            &ch1_id[..6]
        ))
        .env("TMPDIR", &rot410_tmp)
        .status()
        .unwrap()
        .success());
    let mut cmd = Command::new(&script_path);
    cmd.args(["-n", "Waiter410", "-a", "codex", "wait", "--timeout", "10"])
        .current_dir(&rot410_dir)
        .env("TINCAN_ORIGIN", &proxy410_srv.base)
        .env("TINCAN_GITHUB_API", &gh_srv.base)
        .env("GH_TOKEN", secret_tok)
        .env("PATH", &spy_path)
        .env("TMPDIR", &rot410_tmp);
    let out_410_wait = tokio::time::timeout(Duration::from_secs(6), run_sh_cmd(cmd))
        .await
        .expect("410 wait rotation should return promptly");
    assert!(
        out_410_wait.status.success(),
        "{}",
        String::from_utf8_lossy(&out_410_wait.stderr)
    );
    assert!(String::from_utf8_lossy(&out_410_wait.stdout).contains("Message #1 in fresh 410 room"));
    assert!(fresh_seen_auth.lock().unwrap().is_empty());

    // When GitHub STILL holds the expired URL (ch1_url), stops read-only, clears local state/cache,
    // prints `./tincan.sh bind --create`, and does NOT mint a new channel.
    gh_state.lock().unwrap().env_var = Some(ch1_url.clone());
    Command::new("git")
        .args(["config", "--local", "tincan.channel", &ch1_url])
        .current_dir(&rot410_dir)
        .status()
        .unwrap();
    let stale_tmp = root_tmp.join("tmp-stale-410");
    std::fs::create_dir_all(&stale_tmp).unwrap();
    assert!(Command::new("sh")
        .arg("-c")
        .arg(format!(
            "STATE=\"${{TMPDIR}}/tincan-{}-codex-$(printf '%s' \"Stale\" | cksum | awk '{{print $1}}')\"; printf '4\\n' > \"$STATE.cursor\"",
            &ch1_id[..6]
        ))
        .env("TMPDIR", &stale_tmp)
        .status()
        .unwrap()
        .success());
    let mut cmd = Command::new(&script_path);
    cmd.args(["-n", "Stale", "-a", "codex", "wait", "--timeout", "10"])
        .current_dir(&rot410_dir)
        .env("TINCAN_ORIGIN", &srv.base)
        .env("TINCAN_GITHUB_API", &gh_srv.base)
        .env("GH_TOKEN", secret_tok)
        .env("PATH", &spy_path)
        .env("TMPDIR", &stale_tmp);
    let out_stale = run_sh_cmd(cmd).await;
    assert!(!out_stale.status.success());
    let stale_err = String::from_utf8_lossy(&out_stale.stderr);
    assert!(stale_err.contains("bind --create"), "{stale_err}");
    assert!(list_dir_names(&stale_tmp).is_empty(), "stale 410 must clear local state");
    assert!(git_config_get(&rot410_dir, "tincan.channel").is_none(), "stale 410 must clear git cache");
    assert!(git_config_get(&rot410_dir, "tincan.repo").is_none());
    assert!(git_config_get(&rot410_dir, "tincan.cachedAt").is_none());

    // 14. `feedback` never triggers GitHub discovery and rejects any `/c/[A-Za-z0-9_-]{22,128}` even when $URL is empty.
    gh_state.lock().unwrap().reset_calls();
    let fb_dir = root_tmp.join("clone-fb");
    init_git_repo(&fb_dir, "https://github.com/dglazkov/reverie.git", false);
    let leaked_path = format!("Oops leaked /c/{} here", "Z".repeat(22));
    let mut cmd = Command::new(&script_path);
    cmd.args(["-a", "gemini-cli", "feedback", &leaked_path])
        .current_dir(&fb_dir)
        .env_remove("TINCAN_URL")
        .env("TINCAN_ORIGIN", &srv.base)
        .env("TINCAN_GITHUB_API", &gh_srv.base)
        .env("GH_TOKEN", secret_tok)
        .env("PATH", &spy_path)
        .env("TMPDIR", &tmp_state);
    let out_fb_leak = run_sh_cmd(cmd).await;
    assert!(!out_fb_leak.status.success(), "feedback must reject /c/<22..128> even when $URL is empty");
    assert!(gh_state.lock().unwrap().calls.is_empty(), "feedback must never call GitHub API");

    let mut cmd = Command::new(&script_path);
    cmd.args(["-a", "gemini-cli", "feedback", "Clean feedback message about helper ergonomics."])
        .current_dir(&fb_dir)
        .env_remove("TINCAN_URL")
        .env("TINCAN_ORIGIN", &srv.base)
        .env("TINCAN_GITHUB_API", &gh_srv.base)
        .env("GH_TOKEN", secret_tok)
        .env("PATH", &spy_path)
        .env("TMPDIR", &tmp_state);
    let out_fb_ok = run_sh_cmd(cmd).await;
    assert!(out_fb_ok.status.success(), "{}", String::from_utf8_lossy(&out_fb_ok.stderr));
    assert!(gh_state.lock().unwrap().calls.is_empty(), "feedback must never call GitHub API");

    assert!(
        seen_auth.lock().unwrap().is_empty(),
        "Tin Can must never receive Authorization headers: {:?}",
        *seen_auth.lock().unwrap()
    );
    let _ = std::fs::remove_dir_all(&root_tmp);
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

struct RunQueryGate {
    hit_tx: tokio::sync::oneshot::Sender<()>,
    release_rx: tokio::sync::oneshot::Receiver<()>,
}

async fn start_firestore_run_query_proxy(
    upstream_host: String,
) -> (
    TestServer,
    Arc<Mutex<Option<RunQueryGate>>>,
    Arc<Mutex<Option<tokio::sync::mpsc::UnboundedSender<()>>>>,
) {
    let gate: Arc<Mutex<Option<RunQueryGate>>> = Arc::new(Mutex::new(None));
    let completed: Arc<Mutex<Option<tokio::sync::mpsc::UnboundedSender<()>>>> =
        Arc::new(Mutex::new(None));
    let client = reqwest::Client::new();
    let gate_clone = gate.clone();
    let completed_clone = completed.clone();
    let router = Router::new().fallback(axum::routing::any(move |req: Request<Body>| {
        let upstream_host = upstream_host.clone();
        let client = client.clone();
        let gate = gate_clone.clone();
        let completed = completed_clone.clone();
        async move {
            let method = req.method().clone();
            let path_and_query = req
                .uri()
                .path_and_query()
                .map(|pq| pq.as_str().to_string())
                .unwrap_or_else(|| "/".to_string());
            let is_run_query = req.uri().path().ends_with(":runQuery");
            let headers = req.headers().clone();
            let body = axum::body::to_bytes(req.into_body(), 16 * 1024 * 1024)
                .await
                .expect("read proxy request body");

            if is_run_query {
                let maybe_gate = gate.lock().unwrap().take();
                if let Some(g) = maybe_gate {
                    let _ = g.hit_tx.send(());
                    let _ = g.release_rx.await;
                }
            }

            let url = format!("http://{upstream_host}{path_and_query}");
            let mut builder = client.request(method, url).body(body);
            for (name, val) in &headers {
                if name != header::HOST && name != header::CONTENT_LENGTH {
                    builder = builder.header(name, val);
                }
            }
            let upstream = builder.send().await.expect("proxy upstream request");
            let status = upstream.status();
            let resp_headers = upstream.headers().clone();
            let resp_bytes = upstream.bytes().await.expect("read proxy response body");

            if is_run_query {
                if let Some(tx) = completed.lock().unwrap().as_ref() {
                    let _ = tx.send(());
                }
            }

            let mut out = axum::response::Response::builder().status(status);
            for (name, val) in &resp_headers {
                if name != header::CONTENT_LENGTH && name != header::TRANSFER_ENCODING {
                    out = out.header(name, val);
                }
            }
            out.body(Body::from(resp_bytes)).expect("proxy response")
        }
    }));
    let srv = start_router(router).await;
    (srv, gate, completed)
}

fn here_contains(body: &Value, name: &str) -> bool {
    body["here"]
        .as_array()
        .is_some_and(|arr| arr.iter().any(|h| h["name"].as_str() == Some(name)))
}

fn has_event_cursor(body: &Value, cursor: i64, kind: &str, sender: &str) -> bool {
    body["messages"].as_array().is_some_and(|arr| {
        arr.iter().any(|m| {
            m["cursor"].as_i64() == Some(cursor)
                && m["kind"].as_str() == Some(kind)
                && m["sender"].as_str() == Some(sender)
        })
    })
}

async fn arm_run_query_gate(
    gate: &Arc<Mutex<Option<RunQueryGate>>>,
) -> (
    tokio::sync::oneshot::Receiver<()>,
    tokio::sync::oneshot::Sender<()>,
) {
    let (hit_tx, hit_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    *gate.lock().unwrap() = Some(RunQueryGate { hit_tx, release_rx });
    (hit_rx, release_tx)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn get_messages_refreshes_channel_snapshot_when_leave_commits_before_query() {
    let emu = EmulatorGuard::start("tincan-cargo-here-skew");
    let (proxy, gate, completed) = start_firestore_run_query_proxy(emu.host.clone()).await;
    let proxy_host = proxy.base.strip_prefix("http://").expect("http prefix");

    let (products, feedback_router, site, home_html) = build_parts().expect("build_parts");
    let store = Store::from_firestore(test_support::server_firestore(proxy_host, &emu.project));
    let uploads = Uploads::from_storage(test_support::owner_storage(&emu.host, &emu.project));
    let sandbox = store.sandbox_router_with_host(
        DEFAULT_SANDBOX_HOST,
        vec![DEFAULT_APP_ORIGIN.to_string()],
        &uploads,
        CHANNEL_BLOB_PREFIX,
    );
    let state = AppState::new(
        store,
        uploads,
        DEFAULT_SANDBOX_HOST.to_string(),
        sandbox,
        feedback_router,
        home_html,
    );
    let srv = start_router(build_router(state, products, site)).await;
    let client = reqwest::Client::new();

    let created: Value = serde_json::from_str(
        &client
            .post(format!("{}/channels", srv.base))
            .body(r#"{"topic":"Reverie: here snapshot consistency"}"#)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    let ch_id = created["id"].as_str().unwrap().to_string();

    // 1. wait=0 path: load_live_channel reads cursor #1 (Shader reviewer present), then leave #2
    // commits before list_messages_after runs.
    let join1 = client
        .post(format!("{}/c/{ch_id}/join", srv.base))
        .header("x-sender", "Shader reviewer")
        .header("x-agent", "codex")
        .send()
        .await
        .unwrap();
    assert_eq!(join1.status(), 201);

    let (hit_rx, release_tx) = arm_run_query_gate(&gate).await;
    let wait0_task = tokio::spawn({
        let c = client.clone();
        let url = format!("{}/c/{ch_id}/messages?after=0&wait=0&format=json", srv.base);
        async move {
            let resp = c.get(url).send().await.unwrap();
            serde_json::from_str::<Value>(&resp.text().await.unwrap()).unwrap()
        }
    });
    tokio::time::timeout(Duration::from_secs(5), hit_rx)
        .await
        .expect("wait=0 should reach runQuery gate")
        .unwrap();
    let leave2 = client
        .post(format!("{}/c/{ch_id}/leave", srv.base))
        .header("x-sender", "Shader reviewer")
        .header("x-agent", "codex")
        .send()
        .await
        .unwrap();
    assert_eq!(leave2.status(), 201);
    let _ = release_tx.send(());
    let wait0_body = tokio::time::timeout(Duration::from_secs(5), wait0_task)
        .await
        .expect("wait=0 request completes")
        .unwrap();
    assert!(has_event_cursor(&wait0_body, 2, "leave", "Shader reviewer"));
    assert!(
        !here_contains(&wait0_body, "Shader reviewer"),
        "wait=0 returned leave #2 with stale here: {wait0_body}"
    );

    // 2. notified long-poll path: join #4 wakes waiter, leave #5 commits before the woken
    // list_messages_after query executes.
    let join3 = client
        .post(format!("{}/c/{ch_id}/join", srv.base))
        .header("x-sender", "Shader reviewer")
        .header("x-agent", "codex")
        .send()
        .await
        .unwrap();
    assert_eq!(join3.status(), 201);
    let (done_tx, mut done_rx) = tokio::sync::mpsc::unbounded_channel();
    *completed.lock().unwrap() = Some(done_tx);

    let wait_notify_task = tokio::spawn({
        let c = client.clone();
        let url = format!("{}/c/{ch_id}/messages?after=3&wait=25&format=json", srv.base);
        async move {
            let resp = c.get(url).send().await.unwrap();
            serde_json::from_str::<Value>(&resp.text().await.unwrap()).unwrap()
        }
    });
    tokio::time::timeout(Duration::from_secs(5), done_rx.recv())
        .await
        .expect("initial empty runQuery completes")
        .unwrap();

    let (hit_rx, release_tx) = arm_run_query_gate(&gate).await;
    let join4 = client
        .post(format!("{}/c/{ch_id}/join", srv.base))
        .header("x-sender", "World builder")
        .header("x-agent", "antigravity")
        .send()
        .await
        .unwrap();
    assert_eq!(join4.status(), 201);
    tokio::time::timeout(Duration::from_secs(5), hit_rx)
        .await
        .expect("notified runQuery should reach gate")
        .unwrap();
    let leave5 = client
        .post(format!("{}/c/{ch_id}/leave", srv.base))
        .header("x-sender", "Shader reviewer")
        .header("x-agent", "codex")
        .send()
        .await
        .unwrap();
    assert_eq!(leave5.status(), 201);
    let _ = release_tx.send(());

    let notify_body = tokio::time::timeout(Duration::from_secs(5), wait_notify_task)
        .await
        .expect("notified long-poll completes")
        .unwrap();
    assert!(has_event_cursor(&notify_body, 5, "leave", "Shader reviewer"));
    assert!(
        here_contains(&notify_body, "World builder"),
        "expected World builder in here: {notify_body}"
    );
    assert!(
        !here_contains(&notify_body, "Shader reviewer"),
        "notified long-poll returned leave #5 with stale here: {notify_body}"
    );

    // 3. deadline fallback path: leave #7 commits before the post-deadline last_check query.
    let join6 = client
        .post(format!("{}/c/{ch_id}/join", srv.base))
        .header("x-sender", "Shader reviewer")
        .header("x-agent", "codex")
        .send()
        .await
        .unwrap();
    assert_eq!(join6.status(), 201);
    let (done_tx, mut done_rx) = tokio::sync::mpsc::unbounded_channel();
    *completed.lock().unwrap() = Some(done_tx);

    let wait_deadline_task = tokio::spawn({
        let c = client.clone();
        let url = format!("{}/c/{ch_id}/messages?after=6&wait=1&format=json", srv.base);
        async move {
            let resp = c.get(url).send().await.unwrap();
            serde_json::from_str::<Value>(&resp.text().await.unwrap()).unwrap()
        }
    });
    tokio::time::timeout(Duration::from_secs(5), done_rx.recv())
        .await
        .expect("initial wait=1 runQuery completes")
        .unwrap();

    let (hit_rx, release_tx) = arm_run_query_gate(&gate).await;
    tokio::time::timeout(Duration::from_secs(5), hit_rx)
        .await
        .expect("post-deadline runQuery should reach gate")
        .unwrap();
    let leave7 = client
        .post(format!("{}/c/{ch_id}/leave", srv.base))
        .header("x-sender", "Shader reviewer")
        .header("x-agent", "codex")
        .send()
        .await
        .unwrap();
    assert_eq!(leave7.status(), 201);
    let _ = release_tx.send(());

    let deadline_body = tokio::time::timeout(Duration::from_secs(5), wait_deadline_task)
        .await
        .expect("deadline long-poll completes")
        .unwrap();
    assert!(has_event_cursor(&deadline_body, 7, "leave", "Shader reviewer"));
    assert!(
        !here_contains(&deadline_body, "Shader reviewer"),
        "deadline fallback returned leave #7 with stale here: {deadline_body}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unicode_sender_headers_round_trip_and_preserve_legacy_agents_and_limits() {
    let emu = EmulatorGuard::start("tincan-cargo-unicode-sender");
    let (state, products, site) = make_server_state(&emu);
    let srv = start_router(build_router(state.clone(), products, site)).await;
    let client = reqwest::Client::new();

    let created: Value = serde_json::from_str(
        &client
            .post(format!("{}/channels", srv.base))
            .header("content-type", "application/json")
            .body(r#"{"topic":"Reverie: unicode sender check"}"#)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    let ch_id = created["id"].as_str().unwrap().to_string();

    // Legacy agents without X-Sender-Encoding preserve raw ASCII values verbatim, including %, +, and prefix-like text.
    for (label, raw) in [
        ("plain", "Terrain builder"),
        ("percent", "100% done"),
        ("literal-encoded", "foo%20bar"),
        ("plus", "A+B (dev)"),
        ("prefix-like", "UTF-8''literal"),
    ] {
        let resp = client
            .post(format!("{}/c/{ch_id}/messages", srv.base))
            .header("x-sender", raw)
            .header("x-agent", "codex")
            .body(format!("legacy {label}"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 201, "legacy sender {raw} should succeed");
        let body: Value = serde_json::from_str(&resp.text().await.unwrap()).unwrap();
        assert_eq!(body["sender"].as_str(), Some(raw), "legacy sender must stay verbatim");
    }

    // Raw Latin-1 byte 0xEB (what browsers send for Zoë in an unencoded header) is rejected.
    let latin1_val = axum::http::HeaderValue::from_bytes(b"Zo\xeb").unwrap();
    let raw_latin1 = client
        .post(format!("{}/c/{ch_id}/messages", srv.base))
        .header("x-sender", latin1_val)
        .header("x-agent", "person")
        .body("should fail")
        .send()
        .await
        .unwrap();
    assert_eq!(raw_latin1.status(), 400);

    // Reversible X-Sender-Encoding: percent round-trips Zoë, 李明, Mina, punctuation, trimming, and 80-char Unicode boundaries
    // across join, files, messages, leave, and presence.
    let cases = [
        ("Zo%C3%AB", "Zoë", "zoe-notes.txt"),
        ("%E6%9D%8E%E6%98%8E", "李明", "liming-notes.txt"),
        ("Mina", "Mina", "mina-notes.txt"),
        ("%20100%25%20A%2BB%20UTF-8''ok%20", "100% A+B UTF-8''ok", "punct.txt"),
    ];
    for (encoded, expected, filename) in cases {
        let join = client
            .post(format!("{}/c/{ch_id}/join", srv.base))
            .header("x-sender", encoded)
            .header("x-sender-encoding", "percent")
            .header("x-agent", "person")
            .body("joining")
            .send()
            .await
            .unwrap();
        assert_eq!(join.status(), 201, "join failed for {expected}");
        let join_json: Value = serde_json::from_str(&join.text().await.unwrap()).unwrap();
        assert_eq!(join_json["sender"].as_str(), Some(expected));

        let upload = client
            .post(format!("{}/c/{ch_id}/files?filename={filename}&format=id", srv.base))
            .header("x-sender", encoded)
            .header("x-sender-encoding", "percent")
            .header("x-agent", "person")
            .header("content-type", "text/plain")
            .body(format!("file from {expected}"))
            .send()
            .await
            .unwrap();
        assert_eq!(upload.status(), 201, "upload failed for {expected}");
        let file_id = upload.text().await.unwrap();
        let file_rec = state.store.get_file(&ch_id, &file_id).await.unwrap().unwrap();
        assert_eq!(file_rec.sender, expected);

        let post = client
            .post(format!("{}/c/{ch_id}/messages?attach={file_id}", srv.base))
            .header("x-sender", encoded)
            .header("x-sender-encoding", "percent")
            .header("x-agent", "person")
            .body(format!("hello from {expected}"))
            .send()
            .await
            .unwrap();
        assert_eq!(post.status(), 201, "message failed for {expected}");
        let post_json: Value = serde_json::from_str(&post.text().await.unwrap()).unwrap();
        assert_eq!(post_json["sender"].as_str(), Some(expected));
    }

    // 80 UTF-16 code units pass when percent-encoded (matching firestore.rules sender.size() <= 80); 81/82 fail with 400.
    for (encoded_ch, ch, max_count) in [
        ("%C3%AB", 'ë', 80usize),
        ("%E6%9D%8E", '李', 80usize),
        ("%F0%9F%98%80", '😀', 40usize),
    ] {
        let ok_encoded = encoded_ch.repeat(max_count);
        let ok_expected = std::iter::repeat_n(ch, max_count).collect::<String>();
        let ok_resp = client
            .post(format!("{}/c/{ch_id}/messages", srv.base))
            .header("x-sender", &ok_encoded)
            .header("x-sender-encoding", "percent")
            .header("x-agent", "person")
            .body("80 char boundary")
            .send()
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), 201, "{max_count}x {ch} should succeed");
        let ok_json: Value = serde_json::from_str(&ok_resp.text().await.unwrap()).unwrap();
        assert_eq!(ok_json["sender"].as_str(), Some(ok_expected.as_str()));

        let too_long_encoded = encoded_ch.repeat(max_count + 1);
        for path in [
            format!("{}/c/{ch_id}/messages", srv.base),
            format!("{}/c/{ch_id}/files?filename=long.txt&format=id", srv.base),
            format!("{}/c/{ch_id}/join", srv.base),
            format!("{}/c/{ch_id}/leave", srv.base),
        ] {
            let resp = client
                .post(&path)
                .header("x-sender", &too_long_encoded)
                .header("x-sender-encoding", "percent")
                .header("x-agent", "person")
                .body("too long")
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), 400, "{}x {ch} should fail on {path}", max_count + 1);
            assert!(resp.text().await.unwrap().contains("X-Sender"));
        }
    }

    // Invalid encoding, malformed escapes, invalid UTF-8, and control chars are rejected with 400.
    let bad_headers: Vec<(&str, Option<&str>)> = vec![
        ("Zo%C3%AB", Some("base64")),
        ("Zo%2", Some("percent")),
        ("Zo%ZZ", Some("percent")),
        ("Zo%", Some("percent")),
        ("%FF", Some("percent")),
        ("%C3%28", Some("percent")),
        ("Mina%0AAdmin", Some("percent")),
        ("Mina%0D", Some("percent")),
        ("Mina%00", Some("percent")),
    ];
    for (val, enc) in bad_headers {
        let mut req = client
            .post(format!("{}/c/{ch_id}/messages", srv.base))
            .header("x-sender", val)
            .header("x-agent", "person")
            .body("bad header");
        if let Some(e) = enc {
            req = req.header("x-sender-encoding", e);
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status(), 400, "expected 400 for ({val:?}, {enc:?})");
        assert!(resp.text().await.unwrap().contains("X-Sender"));
    }

    // Unknown encoding is rejected even if X-Sender is omitted.
    let bad_enc_only = client
        .post(format!("{}/c/{ch_id}/messages", srv.base))
        .header("x-sender-encoding", "rot13")
        .body("bad encoding")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_enc_only.status(), 400);

    // Raw non-ASCII bytes with X-Sender-Encoding: percent are rejected.
    let raw_with_enc = client
        .post(format!("{}/c/{ch_id}/messages", srv.base))
        .header("x-sender", axum::http::HeaderValue::from_bytes(b"Zo\xeb").unwrap())
        .header("x-sender-encoding", "percent")
        .body("bad raw")
        .send()
        .await
        .unwrap();
    assert_eq!(raw_with_enc.status(), 400);

    // Encoded whitespace-only defaults to anonymous on messages/files and fails as required on join/leave.
    let ws_msg = client
        .post(format!("{}/c/{ch_id}/messages", srv.base))
        .header("x-sender", "%20%20")
        .header("x-sender-encoding", "percent")
        .body("ws msg")
        .send()
        .await
        .unwrap();
    assert_eq!(ws_msg.status(), 201);
    let ws_json: Value = serde_json::from_str(&ws_msg.text().await.unwrap()).unwrap();
    assert_eq!(ws_json["sender"].as_str(), Some("anonymous"));

    let ws_join = client
        .post(format!("{}/c/{ch_id}/join", srv.base))
        .header("x-sender", "%20%20")
        .header("x-sender-encoding", "percent")
        .send()
        .await
        .unwrap();
    assert_eq!(ws_join.status(), 400);

    // Query parameter `name` rejects control characters and >80 chars too.
    let bad_query_ctrl = client
        .get(format!("{}/c/{ch_id}/messages?after=0&wait=0&name=Mina%0AAdmin", srv.base))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_query_ctrl.status(), 400);

    let bad_query_len = client
        .get(format!(
            "{}/c/{ch_id}/messages?after=0&wait=0&name={}",
            srv.base,
            "%E6%9D%8E".repeat(81)
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_query_len.status(), 400);

    // Verify JSON, text transcript, guide Here now, and exclude_self=1 preserve exact decoded names.
    let snap: Value = serde_json::from_str(
        &client
            .get(format!("{}/c/{ch_id}/messages?after=0&wait=0&format=json", srv.base))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(here_contains(&snap, "Zoë"));
    assert!(here_contains(&snap, "李明"));
    assert!(here_contains(&snap, "Mina"));

    let text_read = client
        .get(format!("{}/c/{ch_id}/messages?after=0&wait=0&format=text", srv.base))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(text_read.contains("Zoë (person):\nhello from Zoë"), "{text_read}");
    assert!(text_read.contains("李明 (person):\nhello from 李明"), "{text_read}");
    assert!(text_read.contains("Mina (person):\nhello from Mina"), "{text_read}");

    let guide = client
        .get(format!("{}/c/{ch_id}/guide.md", srv.base))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(guide.contains("Zoë (person)"), "{guide}");
    assert!(guide.contains("李明 (person)"), "{guide}");

    let excl_zoe: Value = serde_json::from_str(
        &client
            .get(format!(
                "{}/c/{ch_id}/messages?after=0&wait=0&format=json&name=Zo%C3%AB&agent=person&exclude_self=1",
                srv.base
            ))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    let excl_senders: Vec<&str> = excl_zoe["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["sender"].as_str())
        .collect();
    assert!(!excl_senders.contains(&"Zoë"));
    assert!(excl_senders.contains(&"李明"));
    assert!(excl_senders.contains(&"Mina"));

    // Leave with encoded name clears Zoë from Here now.
    let leave_zoe = client
        .post(format!("{}/c/{ch_id}/leave", srv.base))
        .header("x-sender", "Zo%C3%AB")
        .header("x-sender-encoding", "percent")
        .header("x-agent", "person")
        .body("bye")
        .send()
        .await
        .unwrap();
    assert_eq!(leave_zoe.status(), 201);
    let leave_json: Value = serde_json::from_str(&leave_zoe.text().await.unwrap()).unwrap();
    assert_eq!(leave_json["sender"].as_str(), Some("Zoë"));
    let after_leave: Value = serde_json::from_str(
        &client
            .get(format!("{}/c/{ch_id}/messages?after=0&wait=0&format=json", srv.base))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(!here_contains(&after_leave, "Zoë"));
    assert!(here_contains(&after_leave, "李明"));
}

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
    assert_eq!(first.room_lists, 2, "{:?}", first.paths);
    assert_eq!(first.preview_lists, 2, "{:?}", first.paths);
    assert_eq!(first.file_lists, 1, "{:?}", first.paths);
    assert_eq!(first.total_lists(), 5, "{:?}", first.paths);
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

    let live = proxied_store.list_live_blob_hashes(real_now).await.unwrap();
    assert!(live.contains(&blob.sha256));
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
    let live = proxied_store.list_live_blob_hashes(real_now).await.unwrap();
    let snap = proxy.snapshot();
    assert_eq!(snap.file_lists, cases.len(), "{:?}", snap.paths);
    assert_eq!(snap.db_writes, 0, "{:?}", snap.paths);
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
    let live = proxied_store.list_live_blob_hashes(real_now).await.unwrap();
    let snap = proxy.snapshot();

    assert_eq!(snap.room_lists, 3, "{:?}", snap.paths);
    assert_eq!(snap.preview_lists, 2, "{:?}", snap.paths);
    // 2 pages for paged_files_ch + 1 for unknown_p1_ch + 1 for page3_file_ch = 4 (all 202 empty rooms skipped).
    assert_eq!(snap.file_lists, 4, "{:?}", snap.paths);
    assert_eq!(snap.db_writes, 0, "{:?}", snap.paths);
    for sha in &expected_live {
        assert!(live.contains(sha), "missing live sha {sha}");
    }
    assert!(!live.contains(&expired_pass_sha));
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
    let scan_task = tokio::spawn(async move { scan_store.list_live_blob_hashes(real_now).await });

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
    let stale_live = scan_task.await.unwrap().unwrap();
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
    let next_live = proxied_store.list_live_blob_hashes(real_now).await.unwrap();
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
