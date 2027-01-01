#![cfg(feature = "replay")]

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use google::replay::{ReplayResponse, ReplayServer};
use google::{
    build_http, parse_retry_after, send_unary_bytes_once, send_unary_bytes_with_retry,
    summarize_http_error_body, Error, RetryPolicy,
};

fn temp_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "crux-google-replay-{prefix}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[tokio::test]
async fn replay_server_queues_captures_requests_and_handles_retry_after_and_errors() {
    let server = ReplayServer::from_responses([
        ReplayResponse::rate_limited(2, "quota burst"),
        ReplayResponse::error(503, "backend hiccup"),
        ReplayResponse::ok_json(&json!({ "ok": true, "step": 3 })),
    ])
    .await
    .unwrap();

    assert!(server.url().starts_with("http://127.0.0.1:"));
    assert_eq!(server.url(), server.base_url());

    let http = build_http(Duration::from_secs(2), Duration::from_secs(5));
    let policy = RetryPolicy::from_pauses([Duration::from_millis(5), Duration::from_millis(5)]);
    let url = format!("{}/v1/test", server.url());

    let (status, _, body) =
        send_unary_bytes_with_retry(&policy, Duration::from_secs(5), "test", || {
            let client = http.clone();
            let target = url.clone();
            let payload = serde_json::to_vec(&json!({ "hello": "world" })).unwrap();
            async move {
                Ok(client
                    .post(&target)
                    .header("x-custom-header", "value-1")
                    .header("content-type", "application/json")
                    .body(payload))
            }
        })
        .await
        .unwrap();

    assert_eq!(status, 200);
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap(),
        json!({ "ok": true, "step": 3 })
    );

    let captured = server.take_requests();
    assert_eq!(captured.len(), 3);
    assert_eq!(captured[0].method, "POST");
    assert_eq!(captured[0].path, "/v1/test");
    assert_eq!(captured[0].header("X-Custom-Header"), Some("value-1"));
    assert_eq!(
        captured[0].json_body.as_ref(),
        Some(&json!({ "hello": "world" }))
    );
    assert!(!captured[0].raw_body.is_empty());
    assert!(server.requests().is_empty());

    // Queue exhausted defaults to 500 JSON error.
    let (exhausted_status, _, exhausted_body) =
        send_unary_bytes_once(Duration::from_secs(2), "test", http.get(server.url()))
            .await
            .unwrap();
    assert_eq!(exhausted_status, 500);
    assert_eq!(
        summarize_http_error_body(exhausted_status, &String::from_utf8_lossy(&exhausted_body)),
        "INTERNAL: replay server queue exhausted"
    );
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn replay_server_serves_from_dir_enqueue_file_headers_and_delays() {
    let dir = temp_dir("dir");
    std::fs::write(dir.join("02_second.json"), r#"{"seq":2}"#).unwrap();
    std::fs::write(dir.join("01_first.json"), r#"{"seq":1}"#).unwrap();
    std::fs::write(dir.join("README.txt"), "ignored").unwrap();
    std::fs::create_dir_all(dir.join("nested.json")).unwrap();

    let server = ReplayServer::from_dir(&dir).await.unwrap();
    let extra = dir.join("03_extra.json");
    std::fs::write(&extra, r#"{"seq":3}"#).unwrap();
    server.enqueue_file(&extra).unwrap();
    server.enqueue(
        ReplayResponse::raw_json(201, b"plain-text-body".to_vec())
            .with_header("Content-Type", "text/plain")
            .with_header("X-Replay", "yes"),
    );
    server.enqueue(ReplayResponse::rate_limited(7, "slow down"));
    server.enqueue(
        ReplayResponse::ok_json(&json!({"delayed": true})).with_delay(Duration::from_millis(120)),
    );

    let http = build_http(Duration::from_secs(2), Duration::from_secs(5));

    // 1..=3 come from sorted .json files + enqueue_file.
    for expected in [1, 2, 3] {
        let (status, _, body) =
            send_unary_bytes_once(Duration::from_secs(2), "dir", http.get(server.url()))
                .await
                .unwrap();
        assert_eq!(status, 200);
        let parsed: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(parsed["seq"], expected);
    }

    // 4. Custom headers override default Content-Type.
    let (status, headers, body) =
        send_unary_bytes_once(Duration::from_secs(2), "hdr", http.get(server.url()))
            .await
            .unwrap();
    assert_eq!(status, 201);
    assert_eq!(headers.get("content-type").unwrap(), "text/plain");
    assert_eq!(headers.get("x-replay").unwrap(), "yes");
    assert_eq!(body.as_ref(), b"plain-text-body");

    // 5. 429 carries Retry-After header and Google JSON error shape.
    let (status, headers, body) =
        send_unary_bytes_once(Duration::from_secs(2), "rl", http.get(server.url()))
            .await
            .unwrap();
    assert_eq!(status, 429);
    assert_eq!(parse_retry_after(&headers), Some(Duration::from_secs(7)));
    assert_eq!(
        summarize_http_error_body(status, &String::from_utf8_lossy(&body)),
        "RESOURCE_EXHAUSTED: slow down"
    );

    // 6. Delayed response triggers per-attempt timeout.
    let err = send_unary_bytes_once(Duration::from_millis(20), "delay", http.get(server.url()))
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Unreached(msg) if msg.contains("timed out")));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn replay_server_start_and_chunked_request_body() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    let server = ReplayServer::start().await.unwrap();
    server.enqueue(ReplayResponse::error(400, "secret prompt leaked here"));

    let addr = server.url().strip_prefix("http://").unwrap();
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let raw_req = concat!(
        "POST /chunked HTTP/1.1\r\n",
        "Host: localhost\r\n",
        "Transfer-Encoding: chunked\r\n",
        "\r\n",
        "7\r\n{\"a\":1,\r\n",
        "6\r\n\"b\":2}\r\n",
        "0\r\n\r\n"
    );
    stream.write_all(raw_req.as_bytes()).await.unwrap();
    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).await.unwrap();
    let resp_str = String::from_utf8_lossy(&resp);
    assert!(resp_str.starts_with("HTTP/1.1 400 Bad Request\r\n"));

    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].method, "POST");
    assert_eq!(reqs[0].path, "/chunked");
    assert_eq!(reqs[0].json_body, Some(json!({ "a": 1, "b": 2 })));
}
