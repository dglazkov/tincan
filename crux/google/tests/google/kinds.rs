//! Which kind of failure an `Unreached` is (crux#856): each is made for real, with the words projects match on. Where
//! some of the words are the system's or a library's, only ours and `reqwest`'s are held.

use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use google::{
    build_http, refuse_clear_text, send_unary_bytes_once, send_unary_bytes_until,
    send_unary_bytes_with_retry, Error, RetryPolicy, TokenProvider, TokenSource,
};
use reqwest::dns::{Name, Resolve, Resolving};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::time::Instant;

/// Long enough never to pass in a test.
const LONG: Duration = Duration::from_secs(600);
const SHORT: Duration = Duration::from_millis(50);

#[derive(Debug, PartialEq)]
enum Kind {
    Timeout,
    Network,
    Unbuilt,
}

/// The kinds whose method says yes.
fn kinds(err: &Error) -> Vec<Kind> {
    [
        (err.is_timeout(), Kind::Timeout),
        (err.is_network(), Kind::Network),
        (err.is_unbuilt(), Kind::Unbuilt),
    ]
    .into_iter()
    .filter_map(|(is, kind)| is.then_some(kind))
    .collect()
}

/// Holds that `err` is an `Unreached` of this kind alone, whose words begin and end so.
#[track_caller]
fn holds(err: Error, kind: Kind, begins: &str, ends: &str) {
    assert_eq!(kinds(&err), [kind], "{err:?}");
    let Error::Unreached(why) = &err else {
        panic!("{err:?}");
    };
    assert!(why.starts_with(begins) && why.ends_with(ends), "{why}");
}

/// A server that does this with each connection.
async fn server<F, Fut>(does: F) -> String
where
    F: Fn(TcpStream) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(does(stream));
        }
    });
    addr
}

/// A server that reads and never answers.
async fn silent() -> String {
    server(|mut stream| async move {
        let mut some = [0u8; 1024];
        while matches!(stream.read(&mut some).await, Ok(n) if n > 0) {}
    })
    .await
}

/// A server that reads a request, writes this and hangs up.
async fn says(answer: &'static str) -> String {
    server(move |mut stream| async move {
        let mut some = [0u8; 1024];
        let _ = stream.read(&mut some).await;
        let _ = stream.write_all(answer.as_bytes()).await;
    })
    .await
}

async fn once(within: Duration, req: reqwest::RequestBuilder) -> Error {
    send_unary_bytes_once(within, "svc", req).await.unwrap_err()
}

#[tokio::test]
async fn time_that_ran_out_is_a_timeout() {
    let url = format!("http://{}/", silent().await);
    let http = build_http(LONG, LONG);

    // An attempt's time, and a call's deadline: in an attempt, whose time is cut to what is left, in making the
    // request, and before it.
    holds(
        once(SHORT, http.get(&url)).await,
        Kind::Timeout,
        "svc request timed out after 50ms",
        "",
    );
    let until = |deadline, hangs: bool| {
        let (http, url) = (http.clone(), url.clone());
        async move {
            let none = RetryPolicy::none();
            send_unary_bytes_until(&none, LONG, deadline, "svc", || async {
                if hangs {
                    std::future::pending::<()>().await;
                }
                Ok(http.get(&url))
            })
            .await
            .unwrap_err()
        }
    };
    holds(
        until(Instant::now() + SHORT, false).await,
        Kind::Timeout,
        "svc request ",
        "",
    );
    for deadline in [Instant::now() + SHORT, Instant::now()] {
        assert_eq!(
            until(deadline, true).await,
            Error::Unreached("svc request deadline exceeded".into())
        );
    }
    assert_eq!(
        kinds(&Error::Unreached("svc request deadline exceeded".into())),
        [Kind::Timeout]
    );

    // The HTTP client's own time, and its connection's, as TLS waits on a server that says nothing.
    holds(
        once(LONG, build_http(LONG, SHORT).get(&url)).await,
        Kind::Timeout,
        "error sending request for url (http://127.0.0.1:",
        "operation timed out",
    );
    let tls = format!("https://{}/", silent().await);
    holds(
        once(LONG, build_http(SHORT, LONG).get(tls)).await,
        Kind::Timeout,
        "error sending request for url (https://127.0.0.1:",
        "",
    );

    // A connection's again, where the machine there takes no more: hyper's own words.
    let sock = TcpSocket::new_v4().unwrap();
    sock.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let full = sock.listen(0).unwrap();
    let addr = full.local_addr().unwrap();
    let mut held = Vec::new();
    while let Ok(taken) = tokio::time::timeout(SHORT, TcpStream::connect(addr)).await {
        held.push(taken.unwrap());
    }
    let http = build_http(SHORT, LONG);
    holds(
        once(LONG, http.get(format!("http://{addr}/"))).await,
        Kind::Timeout,
        "error sending request for url (http://127.0.0.1:",
        "",
    );

    // An answer cut short by time, once it has begun.
    let begins = server(|mut stream| async move {
        let mut some = [0u8; 1024];
        let _ = stream.read(&mut some).await;
        let head = "HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nhalf";
        let _ = stream.write_all(head.as_bytes()).await;
        std::future::pending::<()>().await;
    })
    .await;
    let begins = format!("http://{begins}/");
    holds(
        once(LONG, build_http(LONG, SHORT * 4).get(begins)).await,
        Kind::Timeout,
        "error ",
        "operation timed out",
    );
}

/// Fails as a machine with no network does.
struct NoAddress;

impl Resolve for NoAddress {
    fn resolve(&self, _: Name) -> Resolving {
        Box::pin(async { Err("failed to lookup address information".into()) })
    }
}

#[tokio::test]
async fn a_connection_not_made_or_lost_is_the_network() {
    let http = build_http(LONG, LONG);
    // No address.
    let lost = reqwest::Client::builder()
        .dns_resolver(Arc::new(NoAddress))
        .build()
        .unwrap();
    holds(
        once(LONG, lost.get("https://example.invalid/")).await,
        Kind::Network,
        "error sending request for url (https://example.invalid/): client error (Connect): dns error",
        "failed to lookup address information",
    );
    // Refused: nothing listens on port 1.
    holds(
        once(LONG, http.get("http://127.0.0.1:1/")).await,
        Kind::Network,
        "error sending request for url (http://127.0.0.1:1/): client error (Connect): ",
        "",
    );
    // Hung up on before an answer, part way through one, and with one that is not TLS.
    let none = format!("http://{}/", says("").await);
    holds(
        once(LONG, http.get(none)).await,
        Kind::Network,
        "error sending request for url (http://127.0.0.1:",
        "",
    );
    let cut = says("HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nhalf").await;
    holds(
        once(LONG, http.get(format!("http://{cut}/"))).await,
        Kind::Network,
        "error decoding response body: request or response body error: ",
        "",
    );
    let plain = says("HTTP/1.1 400 Bad Request\r\n\r\n").await;
    holds(
        once(LONG, http.get(format!("https://{plain}/"))).await,
        Kind::Network,
        "error sending request for url (https://127.0.0.1:",
        "",
    );
}

#[tokio::test]
async fn a_request_that_cannot_be_built_is_unbuilt() {
    let http = build_http(LONG, LONG);
    for (req, begins) in [
        (
            http.get("not a url"),
            "builder error: relative URL without a base",
        ),
        (
            http.get("ftp://127.0.0.1/"),
            "builder error for url (ftp://127.0.0.1/)",
        ),
        (
            http.get("http://127.0.0.1:1/")
                .header("x-goog-api-key", "fake\nkey"),
            "builder error: failed to parse header value",
        ),
        (
            http.get("http://127.0.0.1:1/").bearer_auth("fake\ntoken"),
            "builder error: failed to parse header value",
        ),
    ] {
        holds(once(LONG, req).await, Kind::Unbuilt, begins, "");
    }

    // A credential refused in clear text, by itself and by the calls that hold one.
    let refused = "may use http:// only for 127.0.0.1, [::1] or localhost; use https:// (http://example.com/)";
    let err = refuse_clear_text("http://example.com/", "the host").unwrap_err();
    assert_eq!(err, Error::Unreached(format!("the host {refused}")));
    holds(err, Kind::Unbuilt, "", "");
    let err = refuse_clear_text("not a url", "the host").unwrap_err();
    holds(err, Kind::Unbuilt, "the host is not a URL: ", "(not a url)");
    let tokens = TokenProvider::new(TokenSource::None);
    let body = json!({});
    let post = |url, bearer| tokens.post_json(url, bearer, &body);
    let err = post("http://example.com/", Some("fake")).await;
    holds(
        err.unwrap_err(),
        Kind::Unbuilt,
        "a URL sent a bearer token may use ",
        "",
    );
    let err = post("https://example.invalid/", Some("fake\ntoken")).await;
    holds(
        err.unwrap_err(),
        Kind::Unbuilt,
        "https://example.invalid/: builder error",
        "",
    );
}

#[tokio::test(start_paused = true)]
async fn a_request_that_cannot_be_built_is_tried_once() {
    let http = build_http(LONG, LONG);
    // The same call is tried 3 times where the network fails.
    for (header, tries) in [("fake\nkey", 1), ("fake-key", 3)] {
        let made = AtomicUsize::new(0);
        let came =
            send_unary_bytes_with_retry(&RetryPolicy::default(), LONG * 100, "svc", || async {
                made.fetch_add(1, Ordering::Relaxed);
                Ok(http.get("http://127.0.0.1:1/").header("x-key", header))
            })
            .await;
        let err = came.unwrap_err();
        assert_eq!(err.is_unbuilt(), tries == 1, "{err:?}");
        assert_eq!(made.into_inner(), tries, "{err:?}");
    }
}

#[tokio::test]
async fn an_answer_and_a_sign_in_not_set_up_are_none_of_the_three() {
    // An answer has a status, whatever its words.
    for status in [400, 408, 504] {
        for words in ["request deadline exceeded", "timed out", "builder error"] {
            assert_eq!(kinds(&Error::Said(status, words.into())), []);
        }
    }
    let none = TokenProvider::new(TokenSource::None);
    let err = none.bearer_token().await.unwrap_err();
    assert!(matches!(err, Error::Unreached(_)), "{err:?}");
    assert_eq!(kinds(&err), [], "{err:?}");
}
