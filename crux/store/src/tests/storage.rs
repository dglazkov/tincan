//! Cloud Storage retry, timeout, streaming download, byte-range, conditional write, and token-removal tests.

use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use futures_core::Stream;
use serde_json::{json, Value};

use crate::{
    ByteRange, ByteStream, ContentRange, Error, Expect, RangeRead, RetryPolicy, Storage,
    UploadOptions, DEFAULT_ATTEMPT_TIMEOUT, DEFAULT_RETRY_PAUSES,
};

use super::fault_server::{fast_client, Fault, FaultServer, HeldClock};

pub(super) struct TestChunkStream(pub(super) Vec<Result<bytes::Bytes, std::io::Error>>);

impl Stream for TestChunkStream {
    type Item = Result<bytes::Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.0.is_empty() {
            Poll::Ready(None)
        } else {
            Poll::Ready(Some(self.0.remove(0)))
        }
    }
}

#[tokio::test]
async fn retries_on_429_5xx_408_and_dropped_connections_and_stops_on_4xx() {
    let srv = FaultServer::start().await;
    srv.put_object("audio/clip.wav", "audio/wav", b"RIFF-audio-data".to_vec());
    let storage = fast_client(&srv);

    // 1. Metadata recovers across dropped connection, 429, 503, 500, and 408.
    srv.push_faults([
        Fault::DropConnection,
        Fault::Status {
            status: 429,
            retry_after: Some(0),
            body: "rate limited".into(),
        },
        Fault::Status {
            status: 503,
            retry_after: None,
            body: "unavailable".into(),
        },
        Fault::Status {
            status: 500,
            retry_after: None,
            body: "internal".into(),
        },
    ]);
    let meta = storage
        .metadata("audio/clip.wav")
        .await
        .unwrap()
        .expect("object exists");
    assert_eq!(meta.size, 15);
    assert_eq!(srv.request_count(), 5);

    // 2. Buffered download recovers from 408 and mid-body dropped connection.
    srv.push_faults([
        Fault::Status {
            status: 408,
            retry_after: None,
            body: "request timeout".into(),
        },
        Fault::DropAfterPartialBody {
            total_len: 15,
            partial: b"RIFF".to_vec(),
        },
    ]);
    let bytes = storage.download("audio/clip.wav").await.unwrap();
    assert_eq!(bytes.as_ref(), b"RIFF-audio-data");
    assert_eq!(srv.request_count(), 8);

    // 3. List retries on 503.
    srv.push_faults([Fault::Status {
        status: 503,
        retry_after: None,
        body: "retry list".into(),
    }]);
    let items = storage.list("audio/").await.unwrap();
    assert_eq!(items.len(), 1);

    // 4. Non-retryable 403 fails on attempt 1 without retrying.
    let before = srv.request_count();
    srv.push_faults([Fault::Status {
        status: 403,
        retry_after: None,
        body: "forbidden".into(),
    }]);
    let err = storage.metadata("audio/clip.wav").await.unwrap_err();
    assert!(err.is_forbidden());
    assert_eq!(srv.request_count() - before, 1);

    // 5. Exhausting bounded retries returns the last transient error.
    let limited = fast_client(&srv).with_retry_policy(RetryPolicy::new(
        3,
        Duration::from_millis(1),
        Duration::from_millis(5),
    ));
    let before_exhaust = srv.request_count();
    srv.push_faults([
        Fault::Status {
            status: 503,
            retry_after: None,
            body: "fail-1".into(),
        },
        Fault::Status {
            status: 503,
            retry_after: None,
            body: "fail-2".into(),
        },
        Fault::Status {
            status: 503,
            retry_after: None,
            body: "fail-3".into(),
        },
    ]);
    let err = limited.download("audio/clip.wav").await.unwrap_err();
    assert!(matches!(err, Error::Said(503, ref s) if s == "fail-3"));
    assert_eq!(srv.request_count() - before_exhaust, 3);
}

#[tokio::test]
async fn per_attempt_timeout_retries_stalled_rpcs_but_allows_slow_streams() {
    let clock = HeldClock::hold();
    let srv = FaultServer::start().await;
    srv.put_object("track.bin", "application/octet-stream", b"abc".to_vec());

    let limit = Duration::from_millis(75);
    let storage = fast_client(&srv)
        .with_attempt_timeout(limit)
        .with_retry_policy(RetryPolicy::from_pauses([Duration::ZERO, Duration::ZERO]));

    // First two attempts stall past 75ms attempt_timeout, third succeeds.
    srv.push_faults([Fault::Stall, Fault::Stall]);
    let meta = clock
        .at_limits(&srv, limit, 2, storage.metadata("track.bin"))
        .await;
    assert_eq!(meta.unwrap().unwrap().name, "track.bin");
    assert_eq!(srv.request_count(), 3);

    // Streaming download whose total duration (4 * 45ms = 180ms) exceeds attempt_timeout (75ms),
    // while each chunk arrives within stream_read_timeout (75ms) -> succeeds!
    let delay = Duration::from_millis(45);
    srv.push_faults([Fault::StreamChunks {
        content_type: "audio/flac".into(),
        total_len: 12,
        chunks: vec![
            (delay, b"aaa".to_vec()),
            (delay, b"bbb".to_vec()),
            (delay, b"ccc".to_vec()),
            (delay, b"ddd".to_vec()),
        ],
        stall_forever_after: false,
    }]);
    let stream_started = tokio::time::Instant::now();
    let mut stream = storage.download_stream("track.bin", None).await.unwrap();
    assert_eq!(stream.content_type.as_deref(), Some("audio/flac"));
    assert_eq!(stream.len, Some(12));
    assert_eq!(stream.total, Some(12));
    assert_eq!(stream.etag(), Some("\"stream-etag\""));
    let one_delay = || async {
        srv.holds().await;
        clock.pass(delay).await;
    };
    for want in [b"aaa", b"bbb", b"ccc"] {
        let (chunk, ()) = tokio::join!(stream.next_chunk(), one_delay());
        assert_eq!(chunk.unwrap().unwrap().as_ref(), want);
    }
    let (rest, ()) = tokio::join!(stream.collect(), one_delay());
    assert_eq!(rest.unwrap().as_ref(), b"ddd");
    assert!(stream_started.elapsed() >= Duration::from_millis(180));

    // Mid-stream stall exceeding stream_read_timeout fails as it passes instead of hanging.
    srv.push_faults([Fault::StreamChunks {
        content_type: "audio/flac".into(),
        total_len: 100,
        chunks: vec![(Duration::ZERO, b"part1".to_vec())],
        stall_forever_after: true,
    }]);
    let mut stalled = storage.download_stream("track.bin", None).await.unwrap();
    assert_eq!(
        stalled.next_chunk().await.unwrap().unwrap().as_ref(),
        b"part1"
    );
    let err = clock
        .at_limit(&srv, limit, stalled.next_chunk())
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Unreached(ref m) if m.contains("timed out")));
}

// The server can answer 416 even when we didn't ask for a range.
async fn rejecting_downloads() -> (FaultServer, Storage) {
    let srv = FaultServer::start().await;
    let storage = fast_client(&srv);
    srv.push_faults(std::iter::repeat_n(
        Fault::RangeNotSatisfiable { total: 7 },
        storage.retry_policy().max_attempts,
    ));
    (srv, storage)
}

fn check_whole_rejection(srv: &FaultServer, err: Error) {
    assert!(err.is_range_not_satisfiable(), "{err:?}");
    let requests = srv.requests();
    assert_eq!(requests.len(), 1);
    assert!(!requests[0].headers.contains_key("range"));
}

#[tokio::test]
async fn rejected_download_with_content_type_returns_416() {
    let (srv, storage) = rejecting_downloads().await;
    let err = storage
        .download_with_content_type("file")
        .await
        .unwrap_err();
    check_whole_rejection(&srv, err);
}

#[tokio::test]
async fn rejected_download_at_generation_returns_416() {
    let (srv, storage) = rejecting_downloads().await;
    let err = storage
        .download_at_generation("file", "1")
        .await
        .unwrap_err();
    check_whole_rejection(&srv, err);
    assert!(srv.requests()[0]
        .path_and_query
        .split(['?', '&'])
        .any(|param| param == "generation=1"));
}

#[tokio::test]
async fn rejected_download_returns_416() {
    let (srv, storage) = rejecting_downloads().await;
    let err = storage.download("file").await.unwrap_err();
    check_whole_rejection(&srv, err);
}

#[tokio::test]
async fn rejected_download_stream_returns_416() {
    let (srv, storage) = rejecting_downloads().await;
    let err = storage.download_stream("file", None).await.unwrap_err();
    check_whole_rejection(&srv, err);
}

fn check_range_rejection<T>(srv: &FaultServer, read: RangeRead<T>) {
    let requests = srv.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].headers["range"], "bytes=7-8");
    let RangeRead::NotSatisfiable {
        content_range,
        total_size,
    } = read
    else {
        panic!("expected 416 NotSatisfiable");
    };
    assert_eq!(total_size, Some(7));
    assert_eq!(
        content_range,
        Some(ContentRange {
            start: None,
            end: None,
            total_size: Some(7),
        })
    );
}

#[tokio::test]
async fn rejected_download_range_keeps_size() {
    let (srv, storage) = rejecting_downloads().await;
    let read = storage.download_range("file", 7..9).await.unwrap();
    check_range_rejection(&srv, read);
}

#[tokio::test]
async fn rejected_download_range_stream_keeps_size() {
    let (srv, storage) = rejecting_downloads().await;
    let read = storage.download_range_stream("file", 7..9).await.unwrap();
    check_range_rejection(&srv, read);
}

#[tokio::test]
async fn streaming_download_and_byte_range_reads_cover_206_and_416() {
    let srv = FaultServer::start().await;
    let payload: Vec<u8> = (0..100).collect();
    srv.put_object("stems/bass.raw", "audio/x-raw", payload.clone());
    let storage = fast_client(&srv);

    // Streaming download retries transient 503 before headers, then streams body.
    srv.push_faults([Fault::Status {
        status: 503,
        retry_after: None,
        body: "retry stream".into(),
    }]);
    let mut dl = storage
        .download_stream("stems/bass.raw", None)
        .await
        .unwrap();
    assert_eq!(dl.content_type.as_deref(), Some("audio/x-raw"));
    assert_eq!(dl.len, Some(100));
    assert_eq!(dl.total, Some(100));
    assert_eq!(dl.generation.as_deref(), Some("1"));
    let mut collected = Vec::new();
    while let Some(chunk) = std::future::poll_fn(|cx| Pin::new(&mut dl).poll_next(cx)).await {
        collected.extend_from_slice(&chunk.unwrap());
    }
    assert_eq!(collected, payload);

    // Buffered byte-range read via Range<u64> and ByteStream with Option<Range<u64>>.
    let half_open = storage
        .download_range("stems/bass.raw", 5..15)
        .await
        .unwrap()
        .into_partial()
        .unwrap();
    assert_eq!(half_open.bytes.as_ref(), &payload[5..15]);

    let ByteStream {
        len,
        total,
        generation,
        content_type,
        mut stream,
        ..
    } = storage
        .download_stream("stems/bass.raw", Some(20..35))
        .await
        .unwrap();
    assert_eq!(len, Some(15));
    assert_eq!(total, Some(100));
    assert_eq!(generation.as_deref(), Some("1"));
    assert_eq!(content_type.as_deref(), Some("audio/x-raw"));
    let mut range_buf = Vec::new();
    while let Some(chunk) = std::future::poll_fn(|cx| stream.as_mut().poll_next(cx)).await {
        range_buf.extend_from_slice(&chunk.unwrap());
    }
    assert_eq!(range_buf, &payload[20..35]);

    let err_416_stream = storage
        .download_stream("stems/bass.raw", Some(500..600))
        .await
        .unwrap_err();
    assert!(err_416_stream.is_range_not_satisfiable());

    // Buffered byte-range read (206 Partial Content).
    let r = storage
        .download_range("stems/bass.raw", ByteRange::inclusive(10, 24))
        .await
        .unwrap();
    assert!(r.is_partial());
    assert_eq!(r.total_size(), Some(100));
    let part = r.into_partial().unwrap();
    assert_eq!(part.bytes.as_ref(), &payload[10..=24]);
    assert_eq!(
        part.content_range,
        Some(ContentRange {
            start: Some(10),
            end: Some(24),
            total_size: Some(100),
        })
    );
    assert_eq!(part.content_length, Some(15));
    assert_eq!(part.content_type.as_deref(), Some("audio/x-raw"));

    // Suffix range (206).
    let suf = storage
        .download_range("stems/bass.raw", ByteRange::suffix(8))
        .await
        .unwrap()
        .into_partial()
        .unwrap();
    assert_eq!(suf.bytes.as_ref(), &payload[92..]);

    // Streaming byte-range read (206).
    let sr = storage
        .download_range_stream("stems/bass.raw", ByteRange::from(80))
        .await
        .unwrap();
    assert_eq!(sr.total_size(), Some(100));
    let stream_part = sr
        .into_partial()
        .unwrap()
        .collect_with_metadata()
        .await
        .unwrap();
    assert_eq!(stream_part.bytes.as_ref(), &payload[80..]);
    assert_eq!(
        stream_part.content_range,
        Some(ContentRange {
            start: Some(80),
            end: Some(99),
            total_size: Some(100),
        })
    );

    // Out-of-bounds range -> 416 Range Not Satisfiable (not retried!), both buffered and streaming.
    let before_416 = srv.request_count();
    let oob_buf = storage
        .download_range("stems/bass.raw", ByteRange::from(500))
        .await
        .unwrap();
    assert!(oob_buf.is_not_satisfiable());
    assert_eq!(oob_buf.total_size(), Some(100));
    assert_eq!(srv.request_count() - before_416, 1);
    let err_416 = oob_buf.into_partial().unwrap_err();
    assert!(err_416.is_range_not_satisfiable());

    let oob_stream = storage
        .download_range_stream("stems/bass.raw", ByteRange::inclusive(200, 250))
        .await
        .unwrap();
    match oob_stream {
        RangeRead::NotSatisfiable {
            content_range,
            total_size,
        } => {
            assert_eq!(total_size, Some(100));
            assert_eq!(
                content_range,
                Some(ContentRange {
                    start: None,
                    end: None,
                    total_size: Some(100),
                })
            );
        }
        RangeRead::Partial(_) => panic!("expected 416 NotSatisfiable"),
    }
}

#[tokio::test]
async fn default_timeouts_retry_pauses_no_blind_write_retries_and_conditional_ops() {
    let default_storage = Storage::emulator("127.0.0.1:1", "test-bucket");
    assert_eq!(default_storage.attempt_timeout(), DEFAULT_ATTEMPT_TIMEOUT);
    assert_eq!(DEFAULT_ATTEMPT_TIMEOUT, Duration::from_secs(60));
    assert_eq!(
        default_storage.retry_policy(),
        &RetryPolicy::from_pauses(DEFAULT_RETRY_PAUSES.to_vec())
    );
    assert_eq!(
        DEFAULT_RETRY_PAUSES,
        [Duration::from_millis(250), Duration::from_millis(1000)]
    );

    let srv = FaultServer::start().await;
    let storage = Storage::emulator("127.0.0.1:1", "test-bucket")
        .with_base_url(srv.base_url())
        .with_retry_pauses([Duration::ZERO, Duration::ZERO]);

    // Zero retry pauses recover immediately across two transient 503/429 faults.
    srv.put_object("cfg.json", "application/json", b"{\"v\":1}".to_vec());
    srv.push_faults([
        Fault::Status {
            status: 503,
            retry_after: Some(60),
            body: "busy".into(),
        },
        Fault::Status {
            status: 429,
            retry_after: Some(60),
            body: "rate".into(),
        },
    ]);
    assert_eq!(
        storage.download("cfg.json").await.unwrap().as_ref(),
        b"{\"v\":1}"
    );
    assert_eq!(srv.request_count(), 3);

    // Writes (upload_object, upload_object_if, upload_stream, delete) never blindly retry on 503.
    let before = srv.request_count();
    srv.push_faults([Fault::Status {
        status: 503,
        retry_after: None,
        body: "no-retry-obj".into(),
    }]);
    assert!(storage
        .upload_object(
            "w1.txt",
            b"a",
            UploadOptions::with_content_type("text/plain")
        )
        .await
        .is_err());
    assert_eq!(srv.request_count() - before, 1);

    let before = srv.request_count();
    srv.push_faults([Fault::Status {
        status: 503,
        retry_after: None,
        body: "no-retry-if".into(),
    }]);
    assert!(storage
        .upload_object_if(
            "w2.txt",
            b"b",
            UploadOptions::with_content_type("text/plain"),
            Expect::Nothing,
        )
        .await
        .is_err());
    assert_eq!(srv.request_count() - before, 1);

    let before = srv.request_count();
    srv.push_faults([Fault::Status {
        status: 503,
        retry_after: None,
        body: "no-retry-stream".into(),
    }]);
    let one_chunk = TestChunkStream(vec![Ok(bytes::Bytes::from_static(b"streamed"))]);
    assert!(storage
        .upload_stream("w3.txt", Some(8), "text/plain", one_chunk)
        .await
        .is_err());
    assert_eq!(srv.request_count() - before, 1);

    let before = srv.request_count();
    srv.push_faults([Fault::Status {
        status: 503,
        retry_after: None,
        body: "no-retry-del".into(),
    }]);
    assert!(storage.delete("cfg.json").await.is_err());
    assert_eq!(srv.request_count() - before, 1);

    // upload_stream (both known len and chunked None) + upload_object_if + download_at_generation.
    let chunked = TestChunkStream(vec![
        Ok(bytes::Bytes::from_static(b"hello ")),
        Ok(bytes::Bytes::from_static(b"chunked")),
    ]);
    let s_meta = storage
        .upload_stream("streamed/media.txt", None, "text/plain", chunked)
        .await
        .unwrap();
    assert_eq!(s_meta.size, 13);
    assert_eq!(
        storage
            .download("streamed/media.txt")
            .await
            .unwrap()
            .as_ref(),
        b"hello chunked"
    );

    let m1 = storage
        .upload_object_if(
            "posts/p1.html",
            b"v1",
            UploadOptions::with_content_type("text/html"),
            Expect::Nothing,
        )
        .await
        .unwrap()
        .expect("created");
    assert!(storage
        .upload_object_if(
            "posts/p1.html",
            b"conflict",
            UploadOptions::with_content_type("text/html"),
            Expect::Nothing,
        )
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        storage
            .download_at_generation("posts/p1.html", &m1.generation)
            .await
            .unwrap()
            .as_ref(),
        b"v1"
    );
    let m2 = storage
        .upload_object_if(
            "posts/p1.html",
            b"v2",
            UploadOptions::with_content_type("text/html"),
            Expect::At(&m1.generation),
        )
        .await
        .unwrap()
        .expect("updated");
    assert_ne!(m2.generation, m1.generation);
    assert!(storage
        .upload_object_if(
            "posts/p1.html",
            b"stale",
            UploadOptions::with_content_type("text/html"),
            Expect::At(&m1.generation),
        )
        .await
        .unwrap()
        .is_none());
    assert!(storage
        .download_at_generation("posts/p1.html", &m1.generation)
        .await
        .unwrap_err()
        .is_not_found());
    assert_eq!(
        storage
            .download_at_generation("posts/p1.html", &m2.generation)
            .await
            .unwrap()
            .as_ref(),
        b"v2"
    );

    // upload_file_content_addressed hashes and uploads from disk with deduplication.
    let tmp = std::env::temp_dir().join(format!("crux-store-file-ca-{}.bin", std::process::id()));
    let file_bytes: Vec<u8> = (0..120_000).map(|i| (i % 251) as u8).collect();
    std::fs::write(&tmp, &file_bytes).unwrap();
    let storage_small_chunks = storage.clone().with_upload_chunk_size(32 * 1024);
    let b1 = storage_small_chunks
        .upload_file_content_addressed("blobs", &tmp, UploadOptions::with_content_type("audio/wav"))
        .await
        .unwrap();
    assert!(b1.created);
    assert_eq!(b1.sha256, Storage::sha256_hex(&file_bytes));
    let b2 = storage_small_chunks
        .upload_file_content_addressed("blobs", &tmp, UploadOptions::with_content_type("audio/wav"))
        .await
        .unwrap();
    assert!(!b2.created);
    assert_eq!(b2.object, b1.object);
    let _ = std::fs::remove_file(&tmp);
}

#[tokio::test]
async fn removing_download_tokens_retries_and_fails_unless_none_is_left() {
    let srv = FaultServer::start().await;
    let storage = fast_client(&srv);
    let said = |status, body: Value| Fault::Status {
        status,
        retry_after: None,
        body: body.to_string(),
    };
    let object = "blobs/private file";

    srv.push_faults([
        Fault::DropConnection,
        said(503, json!("unavailable")),
        said(
            200,
            json!({ "name": object, "generation": "7", "metadata": { "sha256": "abc" } }),
        ),
    ]);
    let meta = storage.remove_download_tokens(object).await.unwrap();
    assert_eq!(meta.generation, "7");
    assert_eq!(meta.metadata["sha256"], "abc");
    let asked = srv.requests();
    assert_eq!(asked.len(), 3);
    for req in &asked {
        assert_eq!(req.method, "PATCH");
        assert_eq!(
            req.path_and_query,
            "/storage/v1/b/test-bucket/o/blobs%2Fprivate%20file"
        );
        assert!(req.headers.contains_key("authorization"));
        assert_eq!(
            serde_json::from_slice::<Value>(&req.body).unwrap(),
            json!({ "metadata": { "firebaseStorageDownloadTokens": null } })
        );
    }

    // What does not say that every token is gone is no success.
    for body in [
        json!({ "name": object, "metadata": { "firebaseStorageDownloadTokens": "left" } }),
        json!({ "name": object, "metadata": { "firebaseStorageDownloadTokens": "" } }),
        json!({ "name": "blobs/another" }),
        json!({}),
        json!("not an object"),
    ] {
        srv.push_faults([said(200, body.clone())]);
        let err = storage.remove_download_tokens(object).await.unwrap_err();
        assert!(matches!(err, Error::Unreached(_)), "{body}: {err:?}");
    }
    for status in [403, 404] {
        srv.push_faults([said(status, json!("no"))]);
        let err = storage.remove_download_tokens(object).await.unwrap_err();
        assert!(matches!(err, Error::Said(s, _) if s == status), "{err:?}");
    }
}

#[tokio::test]
async fn streaming_requests_do_not_follow_cross_origin_redirect() {
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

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

    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let location = format!("http://{target_addr}/leak");
    let origin_task = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = origin.accept().await else {
                break;
            };
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let resp = format!(
                "HTTP/1.1 307 Temporary Redirect\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.write_all(resp.as_bytes()).await;
        }
    });

    let storage = Storage::emulator(format!("http://{origin_addr}"), "test-bucket")
        .with_retry_policy(RetryPolicy::none());

    let dl_err = match storage.download_stream("blobs/secret", None).await {
        Ok(_) => panic!("expected 307 error for download_stream"),
        Err(err) => err,
    };
    assert!(matches!(dl_err, Error::Said(307, _)), "{dl_err:?}");

    let up_err = storage
        .upload_stream(
            "blobs/secret",
            Some(6),
            "text/plain",
            TestChunkStream(vec![Ok(bytes::Bytes::from_static(b"secret"))]),
        )
        .await
        .unwrap_err();
    assert!(matches!(up_err, Error::Said(307, _)), "{up_err:?}");

    origin_task.abort();
    target_task.abort();
    let seen = leaked.lock().unwrap();
    assert!(
        seen.is_empty(),
        "307 redirect leaked {} request(s) to 127.0.0.2: {seen:?}",
        seen.len()
    );
}
