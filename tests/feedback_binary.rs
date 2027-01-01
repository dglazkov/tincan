//! End-to-end binary test verifying `POST /feedback`, `/nerd/feedback` channel-path blocking,
//! and stdout JSON emission on the compiled `app` executable against `firestore-emulator`.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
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

#[tokio::test]
async fn feedback_pipes_through_product_and_blocks_channel_paths_on_real_binary() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut emu = Command::new(find_emulator_bin())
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
    let emu_stdout = emu.stdout.take().expect("emulator stdout");
    let mut emu_lines = BufReader::new(emu_stdout).lines();
    let mut emu_host = None;
    for line in emu_lines.by_ref() {
        let line = line.expect("read emulator stdout");
        if let Some(rest) = line.strip_prefix("API endpoint: http://") {
            emu_host = Some(rest.trim_end_matches('/').to_string());
            break;
        }
    }
    std::thread::spawn(move || {
        for _ in emu_lines {}
    });
    let _emu_guard = ChildGuard(emu);
    let emu_host = emu_host.expect("firestore-emulator printed API endpoint");

    let mut app = Command::new(env!("CARGO_BIN_EXE_app"))
        .env("PORT", "0")
        .env("FIRESTORE_EMULATOR_HOST", &emu_host)
        .env("FIREBASE_STORAGE_EMULATOR_HOST", &emu_host)
        .env("GOOGLE_CLOUD_PROJECT", "tincan-cargo-feedback")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn app binary");
    let stdout = app.stdout.take().expect("app stdout");
    let mut lines = BufReader::new(stdout).lines();
    let listen_line = lines.next().expect("listen line").expect("read line");
    let port = listen_line
        .rsplit(':')
        .next()
        .expect("port")
        .parse::<u16>()
        .expect("u16 port");
    let base = format!("http://127.0.0.1:{port}");

    let captured = Arc::new(Mutex::new(Vec::<String>::new()));
    let cap_clone = captured.clone();
    std::thread::spawn(move || {
        for line in lines.map_while(Result::ok) {
            cap_clone.lock().unwrap().push(line);
        }
    });
    let _app_guard = ChildGuard(app);

    let client = reqwest::Client::new();

    // /nerd/feedback rejects `/c/secret` and encoded variants with 400.
    for bad_page in ["/c/secret", "/%63/secret", "/C/secret"] {
        let resp = client
            .post(format!("{base}/nerd/feedback"))
            .header("content-type", "application/json")
            .body(json!({ "words": "leak attempt", "page": bad_page }).to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 400, "page {bad_page} must be rejected");
    }

    // /nerd/event rejects `/c/secret` as well.
    let ev_resp = client
        .post(format!("{base}/nerd/event"))
        .header("content-type", "application/json")
        .body(json!([{ "name": "test.hit", "page": "/c/secret" }]).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(ev_resp.status(), 400);

    // Valid POST /feedback with X-Agent: codex emits stdout JSON with product=home, page=/agent-guide, settings=agent=codex.
    let fb_resp = client
        .post(format!("{base}/feedback"))
        .header("x-agent", "codex")
        .header("content-type", "text/plain; charset=utf-8")
        .body("Pattern 3 worked cleanly on Reverie.")
        .send()
        .await
        .unwrap();
    assert_eq!(fb_resp.status(), 204);

    // Valid POST /feedback with X-Agent: person emits page=/channel and settings=agent=person.
    let person_resp = client
        .post(format!("{base}/feedback"))
        .header("x-agent", "person")
        .header("content-type", "text/plain; charset=utf-8")
        .body("Starter prompt stayed handy in a live Reverie room.")
        .send()
        .await
        .unwrap();
    assert_eq!(person_resp.status(), 204);

    // Non-exact prefix keeps page=/agent-guide.
    let prefix_resp = client
        .post(format!("{base}/feedback"))
        .header("x-agent", "person-helper")
        .header("content-type", "text/plain; charset=utf-8")
        .body("Helper slug stays on the agent guide page.")
        .send()
        .await
        .unwrap();
    assert_eq!(prefix_resp.status(), 204);

    // Empty and >4000 UTF-16 code units feedback rejected.
    assert_eq!(
        client
            .post(format!("{base}/feedback"))
            .header("x-agent", "codex")
            .body("   ")
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    assert_eq!(
        client
            .post(format!("{base}/feedback"))
            .header("x-agent", "codex")
            .body("x".repeat(4001))
            .send()
            .await
            .unwrap()
            .status(),
        413
    );

    // Wait for all three stdout lines from the child process.
    let mut got_lines = None;
    for _ in 0..50 {
        let lines = captured.lock().unwrap().clone();
        if lines.len() >= 3 {
            got_lines = Some(lines);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let lines = got_lines.expect("expected stdout feedback lines");
    assert_eq!(lines.len(), 3, "only allowed feedback must print: {lines:?}");

    let ev_codex: Value = serde_json::from_str(&lines[0]).unwrap();
    assert_eq!(ev_codex["nerd"], "feedback");
    assert_eq!(ev_codex["product"], "home");
    assert_eq!(ev_codex["page"], "/agent-guide");
    assert_eq!(ev_codex["settings"], "agent=codex");
    assert_eq!(ev_codex["words"], "Pattern 3 worked cleanly on Reverie.");

    let ev_person: Value = serde_json::from_str(&lines[1]).unwrap();
    assert_eq!(ev_person["nerd"], "feedback");
    assert_eq!(ev_person["product"], "home");
    assert_eq!(ev_person["page"], "/channel");
    assert_eq!(ev_person["settings"], "agent=person");
    assert_eq!(
        ev_person["words"],
        "Starter prompt stayed handy in a live Reverie room."
    );

    let ev_prefix: Value = serde_json::from_str(&lines[2]).unwrap();
    assert_eq!(ev_prefix["nerd"], "feedback");
    assert_eq!(ev_prefix["product"], "home");
    assert_eq!(ev_prefix["page"], "/agent-guide");
    assert_eq!(ev_prefix["settings"], "agent=person-helper");

    for line in &lines {
        assert!(!line.contains("/c/"));
        assert!(!line.contains("secret"));
    }
}
