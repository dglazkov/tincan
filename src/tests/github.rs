//! GitHub side-channel bind, discovery, cache fallback, rotation, and guard tests.

use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};

use crate::build_router;
use crate::channel::ClientLimiter;

use super::{
    list_dir_names, make_executable, make_server_state, make_server_state_with_clock, start_router,
    start_router_capturing_auth, EmulatorGuard,
};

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

