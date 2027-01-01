use std::time::{Duration, UNIX_EPOCH};

use reqwest::header::{HeaderMap, HeaderValue, CONTENT_ENCODING, CONTENT_LENGTH, RETRY_AFTER};

use super::*;

#[test]
fn error_helpers_and_display() {
    let not_found = Error::Said(404, "missing".into());
    assert_eq!(not_found.status(), Some(404));
    assert!(not_found.is_not_found());
    assert!(!not_found.is_forbidden());
    assert_eq!(not_found.to_string(), "google returned 404: missing");

    let forbidden = Error::Said(403, "denied".into());
    assert_eq!(forbidden.status(), Some(403));
    assert!(forbidden.is_forbidden());
    assert!(!forbidden.is_not_found());

    let unreached = Error::Unreached("timed out".into());
    assert_eq!(unreached.status(), None);
    assert!(!unreached.is_not_found());
    assert!(!unreached.is_forbidden());
    assert_eq!(unreached.to_string(), "google error: timed out");
}

#[test]
fn retry_policy_backoff_is_bounded_and_respects_retry_after() {
    let policy = RetryPolicy::new(4, Duration::from_millis(20), Duration::from_millis(50))
        .with_jitter(false);
    assert_eq!(policy.delay_for(0, None), Duration::from_millis(20));
    assert_eq!(policy.delay_for(1, None), Duration::from_millis(40));
    assert_eq!(policy.delay_for(2, None), Duration::from_millis(50));
    assert_eq!(
        policy.delay_for(0, Some(Duration::from_secs(60))),
        Duration::from_millis(50)
    );

    let jittered = RetryPolicy::new(4, Duration::from_millis(20), Duration::from_millis(100));
    for _ in 0..16 {
        let d = jittered.delay_for(1, None);
        assert!(d >= Duration::from_millis(20) && d <= Duration::from_millis(40));
    }

    let from_pauses =
        RetryPolicy::from_pauses([Duration::from_millis(10), Duration::from_millis(30)]);
    assert_eq!(from_pauses.max_attempts, 3);
    assert_eq!(from_pauses.delay_for(0, None), Duration::from_millis(10));
    assert_eq!(from_pauses.delay_for(1, None), Duration::from_millis(30));
    assert_eq!(
        from_pauses.delay_for(0, Some(Duration::from_secs(5))),
        Duration::from_millis(30)
    );

    let none = RetryPolicy::none();
    assert_eq!(none.max_attempts, 1);
    assert_eq!(
        none.delay_for(0, Some(Duration::from_secs(5))),
        Duration::ZERO
    );

    let def = RetryPolicy::default();
    assert_eq!(def, RetryPolicy::from_pauses(DEFAULT_RETRY_PAUSES.to_vec()));
}

#[test]
fn status_and_header_helpers() {
    assert!(is_transient_status(408));
    assert!(is_transient_status(429));
    assert!(is_transient_status(500));
    assert!(is_transient_status(503));
    assert!(is_transient_status(599));
    assert!(!is_transient_status(200));
    assert!(!is_transient_status(400));
    assert!(!is_transient_status(403));
    assert!(!is_transient_status(404));

    let mut headers = HeaderMap::new();
    assert_eq!(parse_retry_after(&headers), None);
    headers.insert(RETRY_AFTER, HeaderValue::from_static(" 12 "));
    assert_eq!(parse_retry_after(&headers), Some(Duration::from_secs(12)));
    headers.insert(RETRY_AFTER, HeaderValue::from_static("not-an-int"));
    assert_eq!(parse_retry_after(&headers), None);

    headers.insert(CONTENT_LENGTH, HeaderValue::from_static(" 42 "));
    assert_eq!(parse_content_length_header(&headers), Some(42));
    assert!(check_content_length(&headers, 42).is_ok());
    let err = check_content_length(&headers, 10).unwrap_err();
    assert!(err.is_network() && !err.is_timeout() && !err.is_unbuilt());
    let words = "truncated response body: expected 42 bytes, got 10";
    assert_eq!(err, Error::Unreached(words.into()));

    headers.insert(CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    assert!(check_content_length(&headers, 10).is_ok());
}

#[test]
fn pct_encode_and_time_and_env_helpers() {
    assert_eq!(pct_encode("a b/c?d~1_2-3.4"), "a%20b%2Fc%3Fd~1_2-3.4");
    assert_eq!(pct_encode("café"), "caf%C3%A9");

    assert_eq!(unix_seconds(UNIX_EPOCH), 0);
    assert_eq!(
        unix_seconds(UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
        1_700_000_000
    );

    // Non-existent env var returns None.
    assert_eq!(env_nonempty("CRUX_GOOGLE_TEST_DEFINITELY_UNSET_VAR"), None);
}

#[test]
fn redact_url_strips_userinfo_query_and_fragment() {
    assert_eq!(
        redact_url_str("https://example.com/v1/rpc"),
        "https://example.com/v1/rpc"
    );
    assert_eq!(
        redact_url_str("https://user:secret@example.com/v1/rpc?key=SECRET#frag"),
        "https://example.com/v1/rpc?key=<redacted>"
    );
    assert_eq!(
        redact_url_str("https://example.com/v1/documents/post_bodies?pageSize=300"),
        "https://example.com/v1/documents/post_bodies?pageSize=300"
    );
    assert_eq!(
        redact_url_str(
            "https://example.com/upload/storage/v1/b/test/o?uploadType=resumable&upload_id=SECRET#frag"
        ),
        "https://example.com/upload/storage/v1/b/test/o?uploadType=resumable&upload_id=<redacted>"
    );
    assert_eq!(
        redact_url_str("https://example.com/v1/rpc?SECRET"),
        "https://example.com/v1/rpc?<redacted>"
    );
    assert_eq!(
        redact_url_str("https://user:secret@example.com/v1/rpc#frag"),
        "https://example.com/v1/rpc"
    );
    assert_eq!(
        redact_url_str("http://user:secret@bad host/path?token=SECRET#frag"),
        "http://bad host/path?token=<redacted>"
    );
}

#[test]
fn summarize_http_error_body_redacts_400_and_non_json_and_clips_to_200_chars() {
    let secret = "SECRET_PROMPT_OR_KEY_VALUE";

    // Call-level statuses include both /error/status and /error/message.
    for status in [401u16, 403, 404, 408, 429, 500, 503, 599] {
        let body = format!(
            r#"{{"error":{{"code":{status},"message":"Call failed on\n\tline two","status":"SOME_STATUS"}}}}"#
        );
        assert_eq!(
            summarize_http_error_body(status, &body),
            "SOME_STATUS: Call failed on line two",
            "status {status}"
        );
    }

    // 400 and other non-call statuses must never echo /error/message.
    let bad_req = format!(
        r#"{{"error":{{"code":400,"message":"Invalid value '{secret}'","status":"INVALID_ARGUMENT"}}}}"#
    );
    assert_eq!(summarize_http_error_body(400, &bad_req), "INVALID_ARGUMENT");
    let bad_req_no_status = format!(r#"{{"error":{{"code":400,"message":"Invalid '{secret}'"}}}}"#);
    assert_eq!(
        summarize_http_error_body(400, &bad_req_no_status),
        "error body not said"
    );
    let conflict = format!(
        r#"{{"error":{{"code":409,"message":"Conflict '{secret}'","status":"ALREADY_EXISTS"}}}}"#
    );
    assert_eq!(summarize_http_error_body(409, &conflict), "ALREADY_EXISTS");

    // Message without status (on call-level status) and status without message.
    assert_eq!(
        summarize_http_error_body(503, r#"{"error":{"message":"temporarily overloaded"}}"#),
        "temporarily overloaded"
    );
    assert_eq!(
        summarize_http_error_body(503, r#"{"error":{"status":"UNAVAILABLE","message":"   "}}"#),
        "UNAVAILABLE"
    );
    assert_eq!(
        summarize_http_error_body(500, r#"{"unexpected":true}"#),
        "error body not said"
    );

    // Non-JSON and empty bodies.
    assert_eq!(
        summarize_http_error_body(502, &format!("<html>{secret}</html>")),
        "error body not said"
    );
    assert_eq!(
        summarize_http_error_body(500, "   \r\n\t "),
        "empty error body"
    );

    // Single-line clipping to <= 200 characters.
    let long_msg = "x".repeat(260);
    let long_body =
        format!(r#"{{"error":{{"status":"RESOURCE_EXHAUSTED","message":"{long_msg}"}}}}"#);
    let clipped = summarize_http_error_body(429, &long_body);
    assert!(!clipped.contains('\n'));
    assert!(
        clipped.chars().count() <= 200,
        "len={}",
        clipped.chars().count()
    );
    assert!(clipped.ends_with("..."), "{clipped}");
    assert!(clipped.starts_with("RESOURCE_EXHAUSTED: x"), "{clipped}");
}

#[test]
fn a_credential_goes_in_clear_text_only_to_this_machine() {
    // Judged as `reqwest` reads each: `HTTP://`, a tab and a backslash are no way past.
    for url in [
        "http://127.0.0.2:8080/v1/",
        "http://203.0.113.7",
        "http://0.0.0.0:8080",
        "http://firestore.googleapis.com/v1/x?key=FAKE-KEY",
        "HTTP://example.com",
        "ht\ttp://example.com",
        " http://example.com",
        "http:example.com",
        "http:\\\\example.com\\a",
        "http://localhost.example.com",
        "http://127.0.0.1.example.com:80",
        "http://localhost@example.com",
        "http://127.0.0.1:80@example.com",
        "http://[::2]:80",
        "http://[::ffff:203.0.113.7]",
        "ws://example.com",
    ] {
        let why = match refuse_clear_text(url, "the host") {
            Err(Error::Unreached(why)) => why,
            other => panic!("{url}: {other:?}"),
        };
        assert!(
            why.starts_with("the host may use ") && why.contains(" only for 127.0.0.1"),
            "{why}"
        );
        assert!(!why.contains("FAKE-KEY"), "{why}");
    }
    for url in ["", "127.0.0.1:8080", "http://", "http://127.0.0.1:80x"] {
        assert!(refuse_clear_text(url, "the host").is_err(), "{url}");
    }
    for url in [
        "https://firestore.googleapis.com/v1/",
        "https://203.0.113.7:8443",
        "HTTPS://example.com",
        "wss://example.com",
        "http://127.0.0.1:8080/v1/a?b=c#d",
        "HTTP://LOCALHOST:8080",
        "http://localhost",
        "http://[::1]:8080/x",
        "ws://localhost:9",
    ] {
        assert_eq!(refuse_clear_text(url, "the host"), Ok(()), "{url}");
    }
}

#[test]
fn normalize_host_says_what_is_wrong_with_a_host() {
    let web = ["http://", "https://"];
    let host = |raw: &str| normalize_host(raw, "api_host", &web);
    assert_eq!(
        host(" https://example.com/ ").as_deref(),
        Ok("https://example.com")
    );
    assert_eq!(host("http://[::1]:9/").as_deref(), Ok("http://[::1]:9"));
    for (raw, why) in [
        (" / ", "api_host cannot be empty"),
        (
            "https://example.com?a",
            "api_host cannot contain query, fragment, or whitespace",
        ),
        (
            "https://exam ple.com",
            "api_host cannot contain query, fragment, or whitespace",
        ),
        (
            "example.com",
            "api_host must start with one of http:// or https://",
        ),
        ("https://a@example.com", "api_host cannot contain userinfo"),
        (
            "http://example.com",
            "api_host may use http:// only for 127.0.0.1, [::1] or localhost; use https://",
        ),
    ] {
        assert_eq!(host(raw).unwrap_err(), why, "{raw}");
    }
    assert_eq!(
        normalize_host("ws://example.com", "ws_host", &["ws://", "wss://"]).unwrap_err(),
        "ws_host may use ws:// only for 127.0.0.1, [::1] or localhost; use wss://"
    );
}

#[test]
fn an_error_body_is_redacted_as_written_and_as_parsed() {
    let secrets = ["FAKE/SECRET"];
    let redact = |body: &str| Error::Said(400, body.into()).redact_secrets(&secrets);
    let said = |body: &str| Error::Said(400, body.into());
    assert_eq!(redact("no FAKE/SECRET"), said("no <redacted>"));
    assert_eq!(redact("no FAKE%2FSECRET"), said("no <redacted>"));
    assert_eq!(
        redact(r#"{"a":[{"b":"\u0046AKE\/SECRET"}]}"#),
        said(r#"{"a":[{"b":"<redacted>"}]}"#)
    );
    // A body that says no secret stays as written.
    let plain = r#"{ "a" : "\u0046AKE" }"#;
    assert_eq!(redact(plain), said(plain));
}

#[tokio::test(start_paused = true)]
async fn a_provider_says_the_tokens_it_gave_out() {
    let given = TokenProvider::new(TokenSource::Given("FAKE-GIVEN".into()));
    assert_eq!(given.secrets(), ["FAKE-GIVEN"]);
    assert!(TokenProvider::new(TokenSource::None).secrets().is_empty());
    assert!(TokenProvider::new(TokenSource::Adc).secrets().is_empty());

    // The cache keeps the token it replaced, which a call still going was sent with.
    let cache = TokenCache::new();
    let life = Duration::from_secs(600);
    for (token, held) in [
        ("one", vec!["one"]),
        ("two", vec!["two", "one"]),
        ("three", vec!["three", "two"]),
    ] {
        let got = cache.token(|| async { Ok(Fresh::stated(token, life)) });
        assert_eq!(got.await.unwrap(), token);
        assert_eq!(cache.secrets(), held);
        tokio::time::advance(life).await;
    }
}
