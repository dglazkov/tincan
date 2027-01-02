//! Presence, stale refresh, lazy timeout reap, snapshot skew, and Unicode sender header tests.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use axum::body::Body;
use axum::http::{header, Request};
use axum::Router;
use serde_json::Value;

use crate::build_parts;
use crate::build_router;
use crate::channel::AppState;
use crate::store::{test_support, Store, DEFAULT_APP_ORIGIN, DEFAULT_SANDBOX_HOST};
use crate::uploads::{Uploads, CHANNEL_BLOB_PREFIX};

use super::{
    assert_script_version, assert_security_headers, make_server_state,
    make_server_state_with_clock, start_router, EmulatorGuard, TestServer,
};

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

