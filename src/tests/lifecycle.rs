//! Channel lifecycle, concurrency, wait/exclude-self, limits, and expiry sweeper tests.

use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

use crate::channel::{AppState, ClientLimiter};
use crate::store::{test_support, Store, DEFAULT_APP_ORIGIN, DEFAULT_SANDBOX_HOST};
use crate::uploads::{Uploads, CHANNEL_BLOB_PREFIX};
use crate::{build_parts, build_router};

use super::{
    assert_security_headers, extract_pattern_script, make_server_state, start_router, EmulatorGuard,
};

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

