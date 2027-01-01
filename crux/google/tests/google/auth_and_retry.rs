use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rsa::pkcs8::{EncodePrivateKey, LineEnding};
use rsa::RsaPrivateKey;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use google::auth::{TokenProvider, TokenSource, DEFAULT_METADATA_BASE, DEFAULT_OAUTH_TOKEN_URL};
use google::{
    build_http, format_reqwest_error, is_reqwest_timeout, send_unary_bytes_once,
    send_unary_bytes_until, send_unary_bytes_with_retry, Error, RetryPolicy,
};

static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct EnvGuard(Vec<(&'static str, Option<String>)>);

impl EnvGuard {
    fn set(vars: &[(&'static str, Option<&str>)]) -> Self {
        let mut prev = Vec::with_capacity(vars.len());
        for &(k, v) in vars {
            prev.push((k, std::env::var(k).ok()));
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
        Self(prev)
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (k, old) in self.0.drain(..) {
            match old {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
    }
}

fn temp_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "crux-google-{prefix}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[derive(Clone, Debug)]
struct RecordedReq {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl RecordedReq {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Clone)]
enum MockReply {
    Raw(Vec<u8>),
    Json(u16, Value),
    Text(u16, Vec<(String, String)>, String),
    StallThenJson(Duration, u16, Value),
    DropConn,
}

struct MockServer {
    base: String,
    requests: Arc<Mutex<Vec<RecordedReq>>>,
    _task: tokio::task::JoinHandle<()>,
}

impl MockServer {
    async fn start<F>(handler: F) -> Self
    where
        F: Fn(RecordedReq, usize) -> MockReply + Send + Sync + 'static,
    {
        Self::start_on("127.0.0.1", handler).await
    }

    async fn start_on<F>(ip: &str, handler: F) -> Self
    where
        F: Fn(RecordedReq, usize) -> MockReply + Send + Sync + 'static,
    {
        let listener = TcpListener::bind((ip, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let requests_bg = requests.clone();
        let handler = Arc::new(handler);
        let counter = Arc::new(AtomicUsize::new(0));

        let task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let requests_c = requests_bg.clone();
                let handler_c = handler.clone();
                let counter_c = counter.clone();
                tokio::spawn(async move {
                    let Some(req) = read_req(&mut stream).await else {
                        return;
                    };
                    let idx = counter_c.fetch_add(1, Ordering::SeqCst);
                    requests_c.lock().unwrap().push(req.clone());
                    let reply = handler_c(req, idx);
                    write_reply(&mut stream, reply).await;
                });
            }
        });

        Self {
            base: format!("http://{addr}"),
            requests,
            _task: task,
        }
    }

    async fn from_queue(replies: Vec<MockReply>) -> Self {
        let queue = Arc::new(Mutex::new(VecDeque::from(replies)));
        Self::start(move |_, _| {
            queue
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| MockReply::Text(500, vec![], "empty queue".into()))
        })
        .await
    }

    fn requests(&self) -> Vec<RecordedReq> {
        self.requests.lock().unwrap().clone()
    }
}

async fn read_req(stream: &mut TcpStream) -> Option<RecordedReq> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut tmp).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head.split("\r\n");
    let first = lines.next()?;
    let mut parts = first.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let mut headers = Vec::new();
    let mut content_len = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_string();
            let val = v.trim().to_string();
            if key.eq_ignore_ascii_case("content-length") {
                content_len = val.parse().unwrap_or(0);
            }
            headers.push((key, val));
        }
    }
    let mut body = buf[header_end + 4..].to_vec();
    while body.len() < content_len {
        let n = stream.read(&mut tmp).await.ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(content_len);
    Some(RecordedReq {
        method,
        path,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

async fn write_reply(stream: &mut TcpStream, reply: MockReply) {
    match reply {
        MockReply::Raw(bytes) => {
            let _ = stream.write_all(&bytes).await;
            let _ = stream.shutdown().await;
        }
        MockReply::DropConn => {
            let _ = stream.shutdown().await;
        }
        MockReply::Json(status, val) => {
            let body = val.to_string();
            let resp = format!(
                "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
        MockReply::Text(status, extra_headers, body) => {
            let mut extra = String::new();
            for (k, v) in extra_headers {
                extra.push_str(&format!("{k}: {v}\r\n"));
            }
            let resp = format!(
                "HTTP/1.1 {status} Status\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
        MockReply::StallThenJson(delay, status, val) => {
            tokio::time::sleep(delay).await;
            let body = val.to_string();
            let resp = format!(
                "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
    }
}

#[tokio::test]
async fn token_source_none_and_given() {
    assert_eq!(
        DEFAULT_METADATA_BASE,
        "http://metadata.google.internal/computeMetadata/v1/"
    );
    assert_eq!(
        DEFAULT_OAUTH_TOKEN_URL,
        "https://oauth2.googleapis.com/token"
    );

    let none = TokenProvider::new(TokenSource::None);
    assert_eq!(none.source(), &TokenSource::None);
    assert_eq!(none.optional_bearer_token().await.unwrap(), None);
    assert!(matches!(
        none.bearer_token().await,
        Err(Error::Unreached(_))
    ));

    let given = TokenProvider::new(TokenSource::Given("static-tok".into()));
    assert_eq!(given.bearer_token().await.unwrap(), "static-tok");
    assert_eq!(
        given.optional_bearer_token().await.unwrap().as_deref(),
        Some("static-tok")
    );
}

#[tokio::test]
async fn adc_service_account_jwt_exchange_and_caching() {
    let key = RsaPrivateKey::new(&mut rsa::rand_core::OsRng, 2048).unwrap();
    let pem = key.to_pkcs8_pem(LineEnding::LF).unwrap().to_string();

    let srv = MockServer::start(|req, idx| {
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/oauth/token");
        let pairs: Vec<(String, String)> = form_urlencoded::parse(req.body.as_bytes())
            .into_owned()
            .collect();
        assert!(pairs
            .iter()
            .any(|(k, v)| k == "grant_type" && v == "urn:ietf:params:oauth:grant-type:jwt-bearer"));
        let assertion = pairs
            .iter()
            .find(|(k, _)| k == "assertion")
            .unwrap()
            .1
            .clone();
        let jwt_parts: Vec<&str> = assertion.split('.').collect();
        assert_eq!(jwt_parts.len(), 3);
        let hdr: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(jwt_parts[0]).unwrap()).unwrap();
        assert_eq!(hdr["alg"], "RS256");
        assert_eq!(hdr["kid"], "sa-key-1");
        let claims: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(jwt_parts[1]).unwrap()).unwrap();
        assert_eq!(claims["iss"], "svc@proj.iam.gserviceaccount.com");
        assert_eq!(
            claims["scope"],
            "https://www.googleapis.com/auth/cloud-platform"
        );
        MockReply::Json(
            200,
            json!({ "access_token": format!("sa-tok-{idx}"), "expires_in": 3600 }),
        )
    })
    .await;

    let dir = temp_dir("sa");
    let sa_path = dir.join("sa.json");
    std::fs::write(
        &sa_path,
        json!({
            "type": "service_account",
            "client_email": "svc@proj.iam.gserviceaccount.com",
            "private_key": pem,
            "private_key_id": "sa-key-1",
            "token_uri": format!("{}/oauth/token", srv.base),
        })
        .to_string(),
    )
    .unwrap();

    let provider = TokenProvider::new(TokenSource::Adc)
        .with_adc_path(&sa_path)
        .with_gcloud_cli(false);

    assert_eq!(provider.bearer_token().await.unwrap(), "sa-tok-0");
    assert_eq!(provider.bearer_token().await.unwrap(), "sa-tok-0");
    assert_eq!(srv.requests().len(), 1, "token should be cached");
    assert_eq!(
        provider.service_account_email().await.unwrap(),
        "svc@proj.iam.gserviceaccount.com"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn adc_authorized_user_exchange_and_refresh_headroom() {
    let srv = MockServer::start(|req, idx| {
        assert_eq!(req.path, "/oauth/token");
        let pairs: Vec<(String, String)> = form_urlencoded::parse(req.body.as_bytes())
            .into_owned()
            .collect();
        assert!(pairs
            .iter()
            .any(|(k, v)| k == "grant_type" && v == "refresh_token"));
        assert!(pairs.iter().any(|(k, v)| k == "client_id" && v == "cid"));
        assert!(pairs
            .iter()
            .any(|(k, v)| k == "client_secret" && v == "csec"));
        assert!(pairs
            .iter()
            .any(|(k, v)| k == "refresh_token" && v == "rtok"));
        // TTL of 120s is inside the 5-minute (300s) refresh headroom, so next call refreshes.
        MockReply::Json(
            200,
            json!({ "access_token": format!("au-tok-{idx}"), "expires_in": 120 }),
        )
    })
    .await;

    let dir = temp_dir("au");
    let au_path = dir.join("au.json");
    std::fs::write(
        &au_path,
        json!({
            "type": "authorized_user",
            "client_id": "cid",
            "client_secret": "csec",
            "refresh_token": "rtok",
        })
        .to_string(),
    )
    .unwrap();

    let provider = TokenProvider::new(TokenSource::Adc)
        .with_adc_path(&au_path)
        .with_oauth_token_url(format!("{}/oauth/token", srv.base))
        .with_gcloud_cli(false);

    assert_eq!(provider.bearer_token().await.unwrap(), "au-tok-0");
    assert_eq!(provider.bearer_token().await.unwrap(), "au-tok-1");
    assert_eq!(srv.requests().len(), 2);

    let _ = std::fs::remove_dir_all(&dir);
}

/// A clone given another identity by a builder gets that identity's token, not the first one's
/// from a cache they share, and the first keeps its own (crux#629).
#[tokio::test]
async fn a_clone_with_another_identity_gets_its_own_token() {
    let srv = MockServer::start(|req, _| {
        let pairs: Vec<(String, String)> = form_urlencoded::parse(req.body.as_bytes())
            .into_owned()
            .collect();
        let rt = pairs
            .iter()
            .find(|(k, _)| k == "refresh_token")
            .map(|(_, v)| v.clone())
            .unwrap();
        MockReply::Json(
            200,
            json!({ "access_token": format!("fake-token-of-{rt}"), "expires_in": 3600 }),
        )
    })
    .await;

    let dir = temp_dir("clone-identity");
    let write_au = |name: &str, rt: &str| {
        let path = dir.join(name);
        std::fs::write(
            &path,
            json!({
                "type": "authorized_user",
                "client_id": "cid",
                "client_secret": "csec",
                "refresh_token": rt,
            })
            .to_string(),
        )
        .unwrap();
        path
    };
    let (a_path, b_path) = (
        write_au("a.json", "identity-a"),
        write_au("b.json", "identity-b"),
    );

    let a = TokenProvider::new(TokenSource::Adc)
        .with_adc_path(&a_path)
        .with_oauth_token_url(format!("{}/oauth/token", srv.base))
        .with_gcloud_cli(false);
    assert_eq!(a.bearer_token().await.unwrap(), "fake-token-of-identity-a");

    let b = a.clone().with_adc_path(&b_path);
    assert_eq!(b.bearer_token().await.unwrap(), "fake-token-of-identity-b");
    assert_eq!(srv.requests().len(), 2, "one exchange for each identity");

    // Each keeps its own token from here on, and a plain clone still shares its source's.
    assert_eq!(a.bearer_token().await.unwrap(), "fake-token-of-identity-a");
    assert_eq!(b.bearer_token().await.unwrap(), "fake-token-of-identity-b");
    assert_eq!(
        a.clone().bearer_token().await.unwrap(),
        "fake-token-of-identity-a"
    );
    assert_eq!(srv.requests().len(), 2);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn adc_env_discovery_checks_gac_cloudsdk_and_home() {
    let srv = MockServer::start(|_, idx| {
        MockReply::Json(
            200,
            json!({ "access_token": format!("env-tok-{idx}"), "expires_in": 3600 }),
        )
    })
    .await;

    let dir = temp_dir("env");
    let gac = dir.join("gac.json");
    let cfg_dir = dir.join("cloudsdk");
    let home_dir = dir.join("home");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    std::fs::create_dir_all(home_dir.join(".config/gcloud")).unwrap();

    let write_au = |path: &std::path::Path, rt: &str| {
        std::fs::write(
            path,
            json!({
                "type": "authorized_user",
                "client_id": "cid",
                "client_secret": "csec",
                "refresh_token": rt,
            })
            .to_string(),
        )
        .unwrap();
    };
    write_au(&gac, "rt-gac");
    write_au(
        &cfg_dir.join("application_default_credentials.json"),
        "rt-cloudsdk",
    );
    write_au(
        &home_dir.join(".config/gcloud/application_default_credentials.json"),
        "rt-home",
    );

    let _lock = ENV_LOCK.lock().await;
    {
        let _g = EnvGuard::set(&[
            (
                "GOOGLE_APPLICATION_CREDENTIALS",
                Some(gac.to_str().unwrap()),
            ),
            ("CLOUDSDK_CONFIG", Some(cfg_dir.to_str().unwrap())),
            ("HOME", Some(home_dir.to_str().unwrap())),
        ]);
        let p = TokenProvider::new(TokenSource::Adc)
            .with_oauth_token_url(format!("{}/oauth/token", srv.base))
            .with_gcloud_cli(false);
        assert_eq!(p.bearer_token().await.unwrap(), "env-tok-0");
    }
    {
        let _g = EnvGuard::set(&[
            ("GOOGLE_APPLICATION_CREDENTIALS", None),
            ("CLOUDSDK_CONFIG", Some(cfg_dir.to_str().unwrap())),
            ("HOME", Some(home_dir.to_str().unwrap())),
        ]);
        let p = TokenProvider::new(TokenSource::Adc)
            .with_oauth_token_url(format!("{}/oauth/token", srv.base))
            .with_gcloud_cli(false);
        assert_eq!(p.bearer_token().await.unwrap(), "env-tok-1");
    }
    {
        let _g = EnvGuard::set(&[
            ("GOOGLE_APPLICATION_CREDENTIALS", None),
            ("CLOUDSDK_CONFIG", None),
            ("HOME", Some(home_dir.to_str().unwrap())),
        ]);
        let p = TokenProvider::new(TokenSource::Adc)
            .with_oauth_token_url(format!("{}/oauth/token", srv.base))
            .with_gcloud_cli(false);
        assert_eq!(p.bearer_token().await.unwrap(), "env-tok-2");
    }

    let reqs = srv.requests();
    assert!(reqs[0].body.contains("refresh_token=rt-gac"));
    assert!(reqs[1].body.contains("refresh_token=rt-cloudsdk"));
    assert!(reqs[2].body.contains("refresh_token=rt-home"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn metadata_server_token_text_and_service_account_email() {
    let srv = MockServer::start(|req, _| {
        assert_eq!(req.header("Metadata-Flavor"), Some("Google"));
        match req.path.as_str() {
            "/computeMetadata/v1/instance/service-accounts/default/token" => MockReply::Json(
                200,
                json!({ "access_token": "meta-tok", "expires_in": 3600 }),
            ),
            "/computeMetadata/v1/instance/service-accounts/default/email" => MockReply::Text(
                200,
                vec![],
                "  run-sa@proj.iam.gserviceaccount.com \n".into(),
            ),
            "/computeMetadata/v1/project/project-id" => {
                MockReply::Text(200, vec![], "demo-proj\n".into())
            }
            _ => MockReply::Text(404, vec![], "not found".into()),
        }
    })
    .await;

    let provider = TokenProvider::new(TokenSource::Adc)
        .with_metadata_base(format!("{}/computeMetadata/v1", srv.base))
        .with_adc_files(false)
        .with_gcloud_cli(false);

    assert_eq!(provider.bearer_token().await.unwrap(), "meta-tok");
    assert_eq!(
        provider.service_account_email().await.unwrap(),
        "run-sa@proj.iam.gserviceaccount.com"
    );
    assert_eq!(
        provider.metadata_text("project/project-id").await.unwrap(),
        "demo-proj"
    );
}

#[tokio::test]
async fn gcloud_impersonation_and_config_agent_fallback() {
    let dir = temp_dir("gcloud");
    std::fs::create_dir_all(dir.join("configurations")).unwrap();
    std::fs::write(dir.join("configurations/config_agent"), "[core]\n").unwrap();

    let log_file = dir.join("gcloud.log");
    let fake_gcloud = dir.join("gcloud");
    crate::executable::write(
        &fake_gcloud,
&format!(
            "#!/bin/sh\nprintf '%s|%s\\n' \"$CLOUDSDK_ACTIVE_CONFIG_NAME\" \"$*\" >> \"{}\"\ncase \"$1\" in\n  --configuration)\n    printf 'agent-tok\\n'\n    exit 0\n    ;;\n  *)\n    if [ \"$CLOUDSDK_ACTIVE_CONFIG_NAME\" = \"custom\" ]; then\n      printf 'custom-tok\\n'\n      exit 0\n    fi\n    echo 'no active account' >&2\n    exit 1\n    ;;\nesac\n",
            log_file.display()
        ),
    );

    let fallback_provider = TokenProvider::new(TokenSource::Impersonate {
        account: "sa@proj.iam.gserviceaccount.com".into(),
    })
    .with_gcloud_bin(&fake_gcloud)
    .with_gcloud_config_dir(&dir)
    .with_gcloud_active_config(None);

    assert_eq!(fallback_provider.bearer_token().await.unwrap(), "agent-tok");
    assert_eq!(fallback_provider.bearer_token().await.unwrap(), "agent-tok");
    assert_eq!(
        fallback_provider.service_account_email().await.unwrap(),
        "sa@proj.iam.gserviceaccount.com"
    );

    let explicit_provider = TokenProvider::new(TokenSource::Impersonate {
        account: "sa@proj.iam.gserviceaccount.com".into(),
    })
    .with_gcloud_bin(&fake_gcloud)
    .with_gcloud_config_dir(&dir)
    .with_gcloud_active_config(Some("custom".into()));
    assert_eq!(
        explicit_provider.bearer_token().await.unwrap(),
        "custom-tok"
    );

    let lines: Vec<String> = std::fs::read_to_string(&log_file)
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    assert_eq!(lines.len(), 3, "cached impersonated call should not re-run");
    assert_eq!(
        lines[0],
        "|auth print-access-token --impersonate-service-account=sa@proj.iam.gserviceaccount.com --quiet"
    );
    assert_eq!(
        lines[1],
        "|--configuration agent auth print-access-token --impersonate-service-account=sa@proj.iam.gserviceaccount.com --quiet"
    );
    assert_eq!(
        lines[2],
        "custom|auth print-access-token --impersonate-service-account=sa@proj.iam.gserviceaccount.com --quiet"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn post_json_sends_bearer_and_parses_or_maps_errors() {
    let srv = MockServer::from_queue(vec![
        MockReply::Json(200, json!({ "ok": true })),
        MockReply::Text(403, vec![], "permission denied".into()),
    ])
    .await;

    let provider = TokenProvider::new(TokenSource::None);
    let url = format!("{}/rpc", srv.base);
    let out = provider
        .post_json(&url, Some("tok-123"), &json!({ "ping": 1 }))
        .await
        .unwrap();
    assert_eq!(out["ok"], true);

    let err = provider
        .post_json(&url, None, &json!({ "ping": 2 }))
        .await
        .unwrap_err();
    assert_eq!(err.status(), Some(403));
    assert!(err.is_forbidden());

    let reqs = srv.requests();
    assert_eq!(reqs[0].header("authorization"), Some("Bearer tok-123"));
    assert_eq!(reqs[0].header("content-type"), Some("application/json"));
    assert_eq!(reqs[1].header("authorization"), None);
}

#[tokio::test]
async fn retry_handles_transient_statuses_retry_after_and_truncated_content_length() {
    let srv = MockServer::from_queue(vec![
        MockReply::Text(
            429,
            vec![("Retry-After".into(), "1".into())],
            "rate limited".into(),
        ),
        MockReply::Raw(
            b"HTTP/1.1 200 OK\r\nContent-Length: 20\r\nConnection: close\r\n\r\nshort".to_vec(),
        ),
        MockReply::DropConn,
        MockReply::Json(200, json!({ "done": true })),
    ])
    .await;

    let http = build_http(Duration::from_secs(2), Duration::from_secs(5));
    let policy = RetryPolicy::from_pauses([
        Duration::from_millis(5),
        Duration::from_millis(5),
        Duration::from_millis(5),
    ]);
    let url = format!("{}/data", srv.base);
    let (status, _, body) =
        send_unary_bytes_with_retry(&policy, Duration::from_secs(2), "svc", || {
            let client = http.clone();
            let target = url.clone();
            async move { Ok(client.get(target)) }
        })
        .await
        .unwrap();
    assert_eq!(status, 200);
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap(),
        json!({ "done": true })
    );
    assert_eq!(srv.requests().len(), 4);

    // Exhausting retries on persistent truncated Content-Length returns Unreached.
    let trunc_srv = MockServer::from_queue(vec![
        MockReply::Raw(
            b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nabc".to_vec(),
        ),
        MockReply::Raw(
            b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\ndef".to_vec(),
        ),
    ])
    .await;
    let url2 = format!("{}/trunc", trunc_srv.base);
    let err = send_unary_bytes_with_retry(
        &RetryPolicy::from_pauses([Duration::from_millis(2)]),
        Duration::from_secs(2),
        "svc",
        || {
            let client = http.clone();
            let target = url2.clone();
            async move { Ok(client.get(target)) }
        },
    )
    .await
    .unwrap_err();
    assert!(
        matches!(err, Error::Unreached(_)),
        "unexpected error: {err:?}"
    );
    assert_eq!(trunc_srv.requests().len(), 2);

    // Non-transient 404 is returned directly without retrying.
    let not_found_srv =
        MockServer::from_queue(vec![MockReply::Text(404, vec![], "nope".into())]).await;
    let url3 = format!("{}/missing", not_found_srv.base);
    let (s, _, b) = send_unary_bytes_with_retry(
        &RetryPolicy::from_pauses([Duration::from_millis(2)]),
        Duration::from_secs(2),
        "svc",
        || {
            let client = http.clone();
            let target = url3.clone();
            async move { Ok(client.get(target)) }
        },
    )
    .await
    .unwrap();
    assert_eq!(s, 404);
    assert_eq!(b.as_ref(), b"nope");
    assert_eq!(not_found_srv.requests().len(), 1);
}

#[tokio::test]
async fn send_unary_bytes_once_timeout_and_reqwest_error_helpers() {
    let srv = MockServer::from_queue(vec![MockReply::StallThenJson(
        Duration::from_millis(200),
        200,
        json!({"late": true}),
    )])
    .await;
    let http = build_http(Duration::from_secs(2), Duration::from_secs(5));
    let err = send_unary_bytes_once(
        Duration::from_millis(25),
        "vertex",
        http.get(format!("{}/slow", srv.base)),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, Error::Unreached(msg) if msg.contains("vertex request timed out")));

    // Verify reqwest timeout classification on a direct reqwest timeout error.
    let short_http = build_http(Duration::from_secs(2), Duration::from_millis(20));
    let slow_srv = MockServer::from_queue(vec![MockReply::StallThenJson(
        Duration::from_millis(200),
        200,
        json!({"late": true}),
    )])
    .await;
    let req_err = short_http
        .get(format!("{}/slow", slow_srv.base))
        .send()
        .await
        .unwrap_err();
    assert!(is_reqwest_timeout(&req_err));
    assert!(!format_reqwest_error(&req_err).is_empty());
}

#[tokio::test(start_paused = true)]
async fn retry_respects_retry_after_header_delay() {
    let srv = MockServer::from_queue(vec![
        MockReply::Text(
            429,
            vec![("Retry-After".into(), "1".into())],
            "slow down".into(),
        ),
        MockReply::Json(200, json!({ "ok": true })),
    ])
    .await;
    let http = build_http(Duration::from_secs(2), Duration::from_secs(5));
    let policy = RetryPolicy::new(2, Duration::from_millis(5), Duration::from_millis(200))
        .with_jitter(false);
    let start = tokio::time::Instant::now();
    let url = format!("{}/retry-after", srv.base);
    let (status, _, _) =
        send_unary_bytes_with_retry(&policy, Duration::from_secs(5), "svc", || {
            let client = http.clone();
            let target = url.clone();
            async move { Ok(client.get(target)) }
        })
        .await
        .unwrap();
    assert_eq!(status, 200);
    assert_eq!(srv.requests().len(), 2);
    assert!(start.elapsed() >= Duration::from_millis(200));
}

#[tokio::test(start_paused = true)]
async fn send_unary_bytes_until_enforces_deadline_and_skips_overflowing_pauses() {
    let http = build_http(Duration::from_secs(2), Duration::from_secs(60));

    // 1. Retry pause (500ms) exceeds remaining deadline (100ms): skips sleep and returns 503 after 1 attempt.
    let srv1 = MockServer::from_queue(vec![
        MockReply::Text(503, vec![], "busy".into()),
        MockReply::Json(200, json!({"ok": true})),
    ])
    .await;
    let policy1 = RetryPolicy::from_pauses([Duration::from_millis(500)]);
    let start1 = tokio::time::Instant::now();
    let url1 = format!("{}/deadline-skip", srv1.base);
    let err1 = send_unary_bytes_until(
        &policy1,
        Duration::from_secs(30),
        start1 + Duration::from_millis(100),
        "vertex",
        || {
            let client = http.clone();
            let target = url1.clone();
            async move { Ok(client.get(target)) }
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err1, Error::Said(503, "busy".into()));
    assert_eq!(srv1.requests().len(), 1);
    assert!(start1.elapsed() < Duration::from_millis(100));

    // 2. Short retry pause (20ms) fits inside deadline (200ms): retries and succeeds on attempt 2.
    let srv2 = MockServer::from_queue(vec![
        MockReply::Text(503, vec![], "retry me".into()),
        MockReply::Json(200, json!({"ok": true})),
    ])
    .await;
    let policy2 = RetryPolicy::from_pauses([Duration::from_millis(20)]);
    let url2 = format!("{}/deadline-ok", srv2.base);
    let (status, _, _) = send_unary_bytes_until(
        &policy2,
        Duration::from_secs(30),
        tokio::time::Instant::now() + Duration::from_millis(200),
        "vertex",
        || {
            let client = http.clone();
            let target = url2.clone();
            async move { Ok(client.get(target)) }
        },
    )
    .await
    .unwrap();
    assert_eq!(status, 200);
    assert_eq!(srv2.requests().len(), 2);

    // 3. Stalled attempt is cut short by the overall deadline even when attempt_timeout is larger.
    let srv3 = MockServer::from_queue(vec![MockReply::StallThenJson(
        Duration::from_secs(10),
        200,
        json!({"late": true}),
    )])
    .await;
    let policy3 = RetryPolicy::from_pauses([Duration::from_millis(5)]);
    let start3 = tokio::time::Instant::now();
    let url3 = format!("{}/deadline-stall", srv3.base);
    let err3 = send_unary_bytes_until(
        &policy3,
        Duration::from_secs(30),
        start3 + Duration::from_millis(50),
        "vertex",
        || {
            let client = http.clone();
            let target = url3.clone();
            async move { Ok(client.get(target)) }
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(err3, Error::Unreached(msg) if msg.contains("vertex request timed out")));
    assert_eq!(srv3.requests().len(), 1);
    assert_eq!(start3.elapsed(), Duration::from_millis(50));

    // 4. Already-expired deadline fails immediately without issuing a request.
    let srv4 = MockServer::from_queue(vec![MockReply::Json(200, json!({"ok": true}))]).await;
    let url4 = format!("{}/expired", srv4.base);
    let expired = tokio::time::Instant::now() - Duration::from_millis(1);
    let err4 = send_unary_bytes_until(
        &RetryPolicy::default(),
        Duration::from_secs(30),
        expired,
        "vertex",
        || {
            let client = http.clone();
            let target = url4.clone();
            async move { Ok(client.get(target)) }
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(err4, Error::Unreached(msg) if msg.contains("deadline exceeded")));
    assert_eq!(srv4.requests().len(), 0);
}

#[test]
fn debug_never_says_a_given_token() {
    let source = TokenSource::Given("SECRET_BEARER".into());
    let provider = TokenProvider::new(source.clone());
    for said in [format!("{source:?}"), format!("{provider:#?}")] {
        assert!(!said.contains("SECRET_BEARER"), "{said}");
        assert!(said.contains("Given(<redacted>)"), "{said}");
    }
    let impersonate = TokenSource::Impersonate {
        account: "a@p.iam".into(),
    };
    assert_eq!(
        format!("{impersonate:?}"),
        r#"Impersonate { account: "a@p.iam" }"#
    );
}

#[tokio::test]
async fn errors_never_say_url_query_or_userinfo_secrets() {
    let srv = MockServer::from_queue(vec![
        MockReply::DropConn,
        MockReply::Text(200, vec![], "not json".into()),
        MockReply::DropConn,
    ])
    .await;
    let host_port = srv.base.strip_prefix("http://").unwrap();
    let provider = TokenProvider::new(TokenSource::None);
    let url = format!("http://user:SECRET_PASS@{host_port}/v1/accounts:signInWithCustomToken?key=SECRET_API_KEY#frag");

    for attempt in 0..2 {
        let err = provider
            .post_json(&url, None, &json!({ "ping": attempt }))
            .await
            .unwrap_err();
        let msg = format!("{err:?} | {err}");
        assert!(!msg.contains("SECRET_API_KEY"), "attempt {attempt}: {msg}");
        assert!(!msg.contains("SECRET_PASS"), "attempt {attempt}: {msg}");
        assert!(msg.contains("?key=<redacted>"), "attempt {attempt}: {msg}");
    }

    let req_err = build_http(Duration::from_secs(2), Duration::from_secs(5))
        .get(&url)
        .send()
        .await
        .unwrap_err();
    let formatted = format_reqwest_error(&req_err);
    assert!(!formatted.contains("SECRET_API_KEY"), "{formatted}");
    assert!(!formatted.contains("SECRET_PASS"), "{formatted}");
    assert!(formatted.contains("?key=<redacted>"), "{formatted}");
}

#[tokio::test]
async fn oauth_exchange_errors_redact_posted_secrets() {
    let srv = MockServer::start(|req, _| {
        let pairs: Vec<(String, String)> = form_urlencoded::parse(req.body.as_bytes())
            .into_owned()
            .collect();
        let echoed = pairs
            .iter()
            .find_map(|(k, v)| (k == "client_secret" || k == "assertion").then_some(v.as_str()))
            .unwrap_or("missing");
        let rt = pairs
            .iter()
            .find_map(|(k, v)| (k == "refresh_token").then_some(v.as_str()))
            .unwrap_or("");
        MockReply::Text(
            400,
            vec![],
            format!(r#"{{"error":"invalid_grant","error_description":"rejected {echoed} {rt}"}}"#),
        )
    })
    .await;

    let dir = temp_dir("oauth-redact");

    // authorized_user error must redact client_secret and refresh_token.
    let au_path = dir.join("au.json");
    std::fs::write(
        &au_path,
        json!({
            "type": "authorized_user",
            "client_id": "cid-1",
            "client_secret": "SECRET_CLIENT_SECRET_XYZ",
            "refresh_token": "SECRET_REFRESH_TOKEN_XYZ",
        })
        .to_string(),
    )
    .unwrap();
    let au_provider = TokenProvider::new(TokenSource::Adc)
        .with_adc_path(&au_path)
        .with_oauth_token_url(format!("{}/oauth/token", srv.base));
    let au_err = au_provider.bearer_token().await.unwrap_err();
    let au_msg = format!("{au_err:?} | {au_err}");
    assert!(!au_msg.contains("SECRET_CLIENT_SECRET_XYZ"), "{au_msg}");
    assert!(!au_msg.contains("SECRET_REFRESH_TOKEN_XYZ"), "{au_msg}");
    assert!(au_msg.contains("<redacted>"), "{au_msg}");

    // service_account error must redact the signed JWT assertion.
    let key = RsaPrivateKey::new(&mut rsa::rand_core::OsRng, 2048).unwrap();
    let pem = key.to_pkcs8_pem(LineEnding::LF).unwrap().to_string();
    let sa_path = dir.join("sa.json");
    std::fs::write(
        &sa_path,
        json!({
            "type": "service_account",
            "client_email": "svc@proj.iam.gserviceaccount.com",
            "private_key": pem,
            "token_uri": format!("{}/oauth/token", srv.base),
        })
        .to_string(),
    )
    .unwrap();
    let sa_provider = TokenProvider::new(TokenSource::Adc).with_adc_path(&sa_path);
    let sa_err = sa_provider.bearer_token().await.unwrap_err();
    let sa_msg = format!("{sa_err:?} | {sa_err}");
    assert!(sa_msg.contains("<redacted>"), "{sa_msg}");
    assert!(!sa_msg.contains("eyJ"), "{sa_msg}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn http_clients_do_not_follow_cross_origin_redirects() {
    let target = TcpListener::bind("127.0.0.2:0").await.unwrap();
    let target_addr = target.local_addr().unwrap();
    let leaked = Arc::new(Mutex::new(Vec::<String>::new()));
    let leaked_bg = leaked.clone();
    let target_task = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = target.accept().await else {
                break;
            };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).await.unwrap_or(0);
            leaked_bg
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(&buf[..n]).into_owned());
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .await;
        }
    });

    let location = format!("http://{target_addr}/leak");
    let srv = MockServer::start(move |_, _| {
        MockReply::Text(
            307,
            vec![("Location".into(), location.clone())],
            "redirected".into(),
        )
    })
    .await;

    // 1. google::build_http must return 307 directly without contacting 127.0.0.2.
    let api_key = "FAKE-KEY-REDIRECT-TEST";
    let resp = build_http(Duration::from_secs(2), Duration::from_secs(5))
        .post(format!("{}/v1/test", srv.base))
        .header("x-goog-api-key", api_key)
        .body(r#"{"prompt":"secret prompt"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 307);

    // 2. TokenProvider::new OAuth form POST must not redirect client_secret or refresh_token.
    let dir = temp_dir("oauth-redirect");
    let au_path = dir.join("au.json");
    let client_secret = "FAKE-CLIENT-SECRET-REDIRECT";
    let refresh_token = "FAKE-REFRESH-TOKEN-REDIRECT";
    std::fs::write(
        &au_path,
        json!({
            "type": "authorized_user",
            "client_id": "cid-redirect",
            "client_secret": client_secret,
            "refresh_token": refresh_token,
        })
        .to_string(),
    )
    .unwrap();
    let au_provider = TokenProvider::new(TokenSource::Adc)
        .with_adc_path(&au_path)
        .with_oauth_token_url(format!("{}/oauth/token", srv.base));
    let oauth_err = au_provider.bearer_token().await.unwrap_err();
    assert!(matches!(oauth_err, Error::Said(307, _)), "{oauth_err:?}");
    let oauth_msg = format!("{oauth_err:?} | {oauth_err}");
    assert!(!oauth_msg.contains(client_secret), "{oauth_msg}");
    assert!(!oauth_msg.contains(refresh_token), "{oauth_msg}");

    // 3. TokenProvider post_json and metadata_text must also stop at 307.
    let provider = TokenProvider::new(TokenSource::None).with_metadata_base(&srv.base);
    let json_err = provider
        .post_json(
            &format!("{}/v1/post", srv.base),
            Some("FAKE-BEARER-REDIRECT"),
            &json!({ "hello": "world" }),
        )
        .await
        .unwrap_err();
    assert!(matches!(json_err, Error::Said(307, _)), "{json_err:?}");

    let meta_err = provider
        .metadata_text("instance/service-accounts/default/token")
        .await
        .unwrap_err();
    assert!(matches!(meta_err, Error::Said(307, _)), "{meta_err:?}");

    target_task.abort();
    let _ = std::fs::remove_dir_all(&dir);
    let seen = leaked.lock().unwrap();
    assert!(
        seen.is_empty(),
        "307 redirect leaked {} request(s) to 127.0.0.2: {seen:?}",
        seen.len()
    );
}

/// crux#738: 127.0.0.2 stands for another machine, as the guard takes only 127.0.0.1, [::1] and localhost for this one.
#[tokio::test]
async fn no_credential_goes_in_clear_text_off_loopback() {
    let other = MockServer::start_on("127.0.0.2", |_, _| {
        MockReply::Json(200, json!({ "access_token": "tok", "expires_in": 3600 }))
    })
    .await;
    let url = format!("{}/token", other.base);
    let dir = temp_dir("clear-text");
    let user = dir.join("user.json");
    std::fs::write(
        &user,
        json!({
            "type": "authorized_user",
            "client_id": "cid",
            "client_secret": "FAKE-CLIENT-SECRET",
            "refresh_token": "FAKE-REFRESH-TOKEN",
        })
        .to_string(),
    )
    .unwrap();
    let key = RsaPrivateKey::new(&mut rsa::rand_core::OsRng, 2048).unwrap();
    let mut account = json!({
        "type": "service_account",
        "client_email": "svc@proj.iam.gserviceaccount.com",
        "private_key": key.to_pkcs8_pem(LineEnding::LF).unwrap().to_string(),
    });
    let account_without_uri = dir.join("account-without-uri.json");
    std::fs::write(&account_without_uri, account.to_string()).unwrap();
    account["token_uri"] = json!(url);
    let account_with_uri = dir.join("account.json");
    std::fs::write(&account_with_uri, account.to_string()).unwrap();

    let adc = |path: &PathBuf| TokenProvider::new(TokenSource::Adc).with_adc_path(path);
    let none = TokenProvider::new(TokenSource::None);
    let answers = [
        (
            "a refresh token",
            adc(&user).with_oauth_token_url(&url).bearer_token().await,
        ),
        (
            "an assertion to token_uri",
            adc(&account_with_uri).bearer_token().await,
        ),
        (
            "an assertion to with_oauth_token_url",
            adc(&account_without_uri)
                .with_oauth_token_url(&url)
                .bearer_token()
                .await,
        ),
        (
            "a bearer",
            none.post_json(&url, Some("FAKE-BEARER"), &json!({}))
                .await
                .map(|v| v.to_string()),
        ),
    ];
    let _ = std::fs::remove_dir_all(&dir);
    let sent: Vec<_> = other.requests().into_iter().map(|r| r.body).collect();
    assert!(sent.is_empty(), "{} sent: {sent:?}", sent.len());
    for (what, answer) in answers {
        let Err(Error::Unreached(why)) = answer else {
            panic!("{what}: {answer:?}");
        };
        assert!(
            why.contains("may use http:// only for 127.0.0.1"),
            "{what}: {why}"
        );
        assert!(!why.contains("FAKE-"), "{what}: {why}");
    }

    // With no token there is nothing to keep, and the listener does hear what is sent to it.
    none.post_json(&url, None, &json!({})).await.unwrap();
    assert_eq!(other.requests().len(), 1);
}
