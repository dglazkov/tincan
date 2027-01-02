//! End-to-end integration tests for Tin Can against a live `firestore-emulator`.

mod cleanup;
mod errors_assets;
mod files_preview;
mod github;
mod lifecycle;
mod presence;
mod script;

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{header, Request};
use axum::Router;
use tokio::net::TcpListener;

use crate::build_parts;
use crate::channel::{AppState, ClientLimiter};
use crate::store::{test_support, Store, DEFAULT_APP_ORIGIN, DEFAULT_SANDBOX_HOST};
use crate::uploads::{Uploads, CHANNEL_BLOB_PREFIX};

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

