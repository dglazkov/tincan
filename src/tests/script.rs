//! Helper script endpoints, execution isolation, skew update, and inline guide tests.

use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use axum::http::{header, StatusCode};
use axum::routing::get;
use axum::Router;
use serde_json::Value;

use crate::build_router;

use super::{
    assert_script_version, extract_pattern_script, list_dir_names, make_executable,
    make_server_state_with_clock, start_router, start_router_capturing_auth, EmulatorGuard,
};

#[cfg(unix)]
fn file_mode(path: &std::path::Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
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

