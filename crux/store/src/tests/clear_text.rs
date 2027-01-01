//! No token leaves this machine in clear text (crux#733): `Firestore`, `Storage`, the signed URL minter and the IAM
//! custom-token sign-in refuse an `http://` host off loopback before they fetch a token or connect, while the
//! emulator's own words (`Owner`, `EmulatorToken`) go to any host. An error's text says no token either.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use serde_json::{json, Map};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use crate::{
    Error, Expect, Firestore, Precondition, Query, RetryPolicy, SignedUrlMinter, Storage,
    TokenProvider, TokenSource, UploadOptions, WriteOp,
};

const GIVEN: &str = "FAKE-GIVEN-TOKEN-clear-text";
const ADC: &str = "FAKE-ADC-TOKEN-clear-text";

/// Answers every request with one reply, and keeps what each said.
struct Listener {
    addr: std::net::SocketAddr,
    seen: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Listener {
    async fn start(ip: &str, status: u16, body: &str) -> Self {
        let listener = TcpListener::bind((ip, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (kept, reply) = (
            seen.clone(),
            format!(
                "HTTP/1.1 {status} Said\r\nLocation: /session\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
        );
        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                kept.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&buf[..n]).into_owned());
                let _ = stream.write_all(reply.as_bytes()).await;
            }
        });
        Self { addr, seen, task }
    }

    fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// An ADC file whose refresh token `oauth`, on loopback, trades for an access token.
struct AdcFile(std::path::PathBuf);

impl AdcFile {
    fn write(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("crux-store-{name}-{}.json", std::process::id()));
        let adc = json!({
            "type": "authorized_user",
            "client_id": "cid",
            "client_secret": "FAKE-CLIENT-SECRET",
            "refresh_token": "FAKE-REFRESH-TOKEN",
        });
        std::fs::write(&path, adc.to_string()).unwrap();
        Self(path)
    }

    fn provider(&self, source: TokenSource, oauth: &Listener) -> TokenProvider {
        TokenProvider::new(source)
            .with_adc_path(&self.0)
            .with_oauth_token_url(oauth.url())
            .with_metadata_base(oauth.url())
            .with_gcloud_cli(false)
    }
}

impl Drop for AdcFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn adc_answer() -> String {
    json!({ "access_token": ADC, "expires_in": 3600 }).to_string()
}

fn user() -> TokenSource {
    TokenSource::emulator_user("p", "alice", Map::new())
}

/// Every way `Firestore` sends a request, by name, and its error.
async fn firestore_calls(fs: &Firestore) -> Vec<(&'static str, Option<Error>)> {
    let doc = json!({ "a": 1 });
    vec![
        ("get", fs.get_raw("c/d").await.err()),
        ("batch_get", fs.batch_get(&["c/d"]).await.err()),
        ("query", fs.query_raw(&Query::collection("c")).await.err()),
        ("set", fs.set("c/d", &doc).await.err()),
        (
            "delete",
            fs.delete("c/d", Some(Precondition::Exists(true)))
                .await
                .err(),
        ),
        (
            "commit",
            fs.commit(vec![WriteOp::Delete {
                path: "c/d".into(),
                precondition: None,
            }])
            .await
            .err(),
        ),
        ("list", fs.list_raw("c", Default::default()).await.err()),
        (
            "patch",
            fs.patch("c/d", doc.as_object().unwrap().clone())
                .await
                .err(),
        ),
    ]
}

/// Every way `Storage` sends a request, by name, and its error.
async fn storage_calls(st: &Storage) -> Vec<(&'static str, Option<Error>)> {
    let opts = || UploadOptions::with_content_type("text/plain");
    vec![
        ("metadata", st.metadata("o").await.err()),
        (
            "remove_download_tokens",
            st.remove_download_tokens("o").await.err(),
        ),
        ("download", st.download("o").await.err()),
        ("download_stream", st.download_stream("o", None).await.err()),
        ("list", st.list("").await.err()),
        ("delete", st.delete("o").await.err()),
        (
            "upload_blob",
            st.upload_blob(b"x", "text/plain").await.err(),
        ),
        (
            "upload_object",
            st.upload_object("o", b"x", opts()).await.err(),
        ),
        (
            "upload_object_if",
            st.upload_object_if("o", b"x", opts(), Expect::At("7"))
                .await
                .err(),
        ),
        (
            "upload_resumable_stream",
            st.upload_resumable_stream("o", &b"xyz"[..], opts())
                .await
                .err(),
        ),
        (
            "upload_stream",
            st.upload_stream(
                "o",
                Some(1),
                "text/plain",
                super::storage::TestChunkStream(vec![Ok(bytes::Bytes::from_static(b"x"))]),
            )
            .await
            .err(),
        ),
    ]
}

fn assert_refused(who: &str, calls: Vec<(&'static str, Option<Error>)>) {
    for (call, err) in calls {
        match err {
            Some(Error::Unreached(why)) if why.contains("only for 127.0.0.1") => {
                assert!(!why.contains("FAKE"), "{who} {call}: {why}");
            }
            other => panic!("{who} {call} was not refused: {other:?}"),
        }
    }
}

#[tokio::test]
async fn firestore_and_storage_send_no_token_in_clear_off_loopback() {
    let away = Listener::start("127.0.0.2", 200, "{}").await;
    let oauth = Listener::start("127.0.0.1", 200, &adc_answer()).await;
    let file = AdcFile::write("clear-text-adc");

    let mut results = Vec::new();
    for (who, source) in [
        ("given", TokenSource::Given(GIVEN.into())),
        ("adc", TokenSource::Adc),
        (
            "impersonate",
            TokenSource::Impersonate {
                account: "sa@p.iam.gserviceaccount.com".into(),
            },
        ),
        (
            "iam custom token",
            TokenSource::iam_custom_token("FAKE-API-KEY", "alice", Map::new(), None),
        ),
        (
            "iam custom token as",
            TokenSource::iam_custom_token(
                "FAKE-API-KEY",
                "alice",
                Map::new(),
                Some("sa@p.iam.gserviceaccount.com".into()),
            ),
        ),
    ] {
        let provider = file.provider(source.clone(), &oauth);
        // Each way a host is named: an emulator's `host:port`, its URL, and a base URL.
        for host in [away.addr.to_string(), away.url()] {
            let fs = Firestore::emulator(&host, "p")
                .with_retry_policy(RetryPolicy::none())
                .with_token_provider(provider.clone());
            results.push((format!("{who} firestore"), firestore_calls(&fs).await));
            let st = Storage::emulator(&host, "b")
                .with_retry_policy(RetryPolicy::none())
                .with_token_provider(provider.clone());
            results.push((format!("{who} storage"), storage_calls(&st).await));
        }
        let spelled = format!("HTTP://{}", away.addr);
        let fs = Firestore::google("p", TokenSource::Owner)
            .with_token_provider(provider.clone())
            .with_retry_policy(RetryPolicy::none())
            .with_base_url(format!("{spelled}/v1"));
        results.push((format!("{who} firestore base"), firestore_calls(&fs).await));
        let st = Storage::google("b", TokenSource::Owner)
            .with_token_provider(provider)
            .with_retry_policy(RetryPolicy::none())
            .with_base_url(&spelled);
        results.push((format!("{who} storage base"), storage_calls(&st).await));
    }

    let seen = away.seen();
    let sent: Vec<_> = seen
        .iter()
        .filter(|r| r.to_ascii_lowercase().contains("authorization:"))
        .collect();
    assert!(
        sent.is_empty(),
        "{} request(s) carried a token to 127.0.0.2 in clear, the first: {}",
        sent.len(),
        sent[0]
    );
    assert!(seen.is_empty(), "127.0.0.2 was reached: {seen:?}");
    for (who, calls) in results {
        assert_refused(&who, calls);
    }
    assert!(oauth.seen().is_empty(), "a refused call fetched a token");
}

#[tokio::test]
async fn with_auth_guards_an_emulator_host_too() {
    let away = Listener::start("127.0.0.2", 200, "{}").await;
    let given = || TokenSource::Given(GIVEN.into());
    let fs = Firestore::emulator(away.addr.to_string(), "p").with_auth(given());
    let st = Storage::emulator(away.addr.to_string(), "b").with_auth(given());
    let calls = vec![
        ("get", fs.get_raw("c/d").await.err()),
        ("metadata", st.metadata("o").await.err()),
    ];
    assert!(away.seen().is_empty(), "{:?}", away.seen());
    assert_refused("with_auth", calls);
}

#[tokio::test]
async fn emulator_identities_reach_any_emulator_host() {
    for source in [TokenSource::Owner, user()] {
        let away = Listener::start("127.0.0.2", 200, "{}").await;
        let fs = Firestore::emulator(away.addr.to_string(), "p").with_auth(source.clone());
        fs.get_raw("c/d").await.unwrap();
        let st = Storage::emulator(away.addr.to_string(), "b").with_auth(source.clone());
        st.metadata("o").await.unwrap();
        let seen = away.seen();
        assert_eq!(seen.len(), 2, "{source:?}: {seen:?}");
        for request in seen {
            let request = request.to_ascii_lowercase();
            assert!(request.contains("authorization: bearer "), "{request}");
        }
    }
}

#[tokio::test]
async fn real_tokens_still_reach_a_loopback_host() {
    let here = Listener::start("127.0.0.1", 200, "{}").await;
    let oauth = Listener::start("127.0.0.1", 200, &adc_answer()).await;
    let file = AdcFile::write("loopback-adc");
    for (source, token) in [
        (TokenSource::Given(GIVEN.into()), GIVEN),
        (TokenSource::Adc, ADC),
    ] {
        let provider = file.provider(source, &oauth);
        for host in ["127.0.0.1", "localhost"] {
            let host = format!("{host}:{}", here.addr.port());
            let fs = Firestore::emulator(&host, "p").with_token_provider(provider.clone());
            fs.get_raw("c/d").await.unwrap();
            let st = Storage::emulator(&host, "b").with_token_provider(provider.clone());
            st.metadata("o").await.unwrap();
        }
        let seen = here.seen();
        let carried = seen.iter().filter(|r| r.contains(token)).count();
        assert_eq!(carried, 4, "{seen:?}");
    }
}

#[tokio::test]
async fn signing_and_custom_token_sign_in_refuse_clear_text_hosts() {
    let away = Listener::start("127.0.0.2", 200, "{}").await;
    let here = Listener::start(
        "127.0.0.1",
        200,
        &json!({ "access_token": ADC, "expires_in": 3600, "signedJwt": "FAKE-SIGNED-JWT" })
            .to_string(),
    )
    .await;
    let given = TokenProvider::new(TokenSource::Given(GIVEN.into()))
        .with_service_account_email("sa@p.iam.gserviceaccount.com");
    let signed = SignedUrlMinter::iam("b", given)
        .with_iam_base(away.url())
        .sign("GET", "o", None, SystemTime::now())
        .await
        .err();

    let custom = || {
        TokenProvider::new(TokenSource::iam_custom_token(
            "FAKE-API-KEY",
            "alice",
            Map::new(),
            None,
        ))
        .with_service_account_email("sa@p.iam.gserviceaccount.com")
        .with_metadata_base(here.url())
    };
    let sign_jwt = custom()
        .with_iam_base(away.url())
        .with_identity_toolkit_base(here.url())
        .bearer_token()
        .await
        .err();
    let sign_in = custom()
        .with_iam_base(here.url())
        .with_identity_toolkit_base(away.url())
        .bearer_token()
        .await
        .err();

    let seen = away.seen();
    assert!(seen.is_empty(), "sent in clear to 127.0.0.2: {seen:?}");
    assert_refused(
        "iam",
        vec![
            ("signBlob", signed),
            ("signJwt", sign_jwt),
            ("signInWithCustomToken", sign_in),
        ],
    );
}

#[tokio::test]
async fn errors_say_no_token_however_the_answer_spells_it() {
    let oauth = Listener::start("127.0.0.1", 200, &adc_answer()).await;
    let file = AdcFile::write("redacted-adc");
    for (source, token) in [
        (TokenSource::Given(GIVEN.into()), GIVEN),
        (TokenSource::Adc, ADC),
    ] {
        // As written, and with its first letter as a JSON escape. 503 comes back through the
        // retries, 400 from the call itself.
        let escaped = format!("\\u0046{}", &token[1..]);
        for (status, spelled) in [(400, token), (503, token), (400, &escaped), (503, &escaped)] {
            let body = format!(r#"{{"error":{{"message":"bad token {spelled}"}}}}"#);
            let here = Listener::start("127.0.0.1", status, &body).await;
            let provider = file.provider(source.clone(), &oauth);
            let fs = Firestore::emulator(here.url(), "p")
                .with_retry_policy(RetryPolicy::none())
                .with_token_provider(provider.clone());
            let st = Storage::emulator(here.url(), "b")
                .with_retry_policy(RetryPolicy::none())
                .with_timeout(Duration::from_secs(20))
                .with_token_provider(provider.clone());
            let mut calls = firestore_calls(&fs).await;
            calls.extend(storage_calls(&st).await);
            let minter = SignedUrlMinter::iam(
                "b",
                provider.with_service_account_email("sa@p.iam.gserviceaccount.com"),
            )
            .with_iam_base(here.url());
            calls.push(("signBlob", minter.sign_get("o", None).await.err()));
            for (call, err) in calls {
                let said = match err {
                    Some(Error::Said(s, said)) if s == status => said,
                    other => panic!("{call} {status}: {other:?}"),
                };
                assert!(said.contains("bad token <redacted>"), "{call}: {said}");
                assert!(!said.contains(&token[1..]), "{call}: {said}");
            }
        }
    }

    // The emulator's `owner` is a word, not a secret.
    let here = Listener::start("127.0.0.1", 403, "owner may not").await;
    let fs = Firestore::emulator(here.url(), "p");
    let err = fs.get_raw("c/d").await.unwrap_err();
    assert!(err.to_string().contains("owner may not"), "{err}");
}
