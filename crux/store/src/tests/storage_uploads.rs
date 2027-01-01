//! Cloud Storage resumable upload, content-addressed dedup/verification, and upload security tests.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use serde_json::json;
use tokio::io::{AsyncRead, ReadBuf};
use tokio::net::TcpListener;

use crate::{ContentRange, Error, RetryPolicy, Storage, TokenSource, UploadOptions};

use super::fault_server::{fast_client, read_http_request, write_response, Fault, FaultServer};

#[tokio::test]
async fn streaming_chunked_resumable_upload_handles_faults_partial_commits_and_dedup() {
    let srv = FaultServer::start().await;
    let storage = fast_client(&srv)
        .with_upload_chunk_size(1024)
        .with_retry_policy(
            RetryPolicy::new(6, Duration::from_millis(2), Duration::from_millis(10))
                .with_jitter(false),
        );

    // 3,500 bytes across 4 chunks (1024, 1024, 1024, 428) with a 503 fault on session start.
    let payload: Vec<u8> = (0..3500).map(|i| (i % 251) as u8).collect();
    srv.push_faults([Fault::Status {
        status: 503,
        retry_after: None,
        body: "start 503".into(),
    }]);
    let meta = storage
        .upload_resumable_stream(
            "tracks/t1.pcm",
            payload.as_slice(),
            UploadOptions::with_content_type("audio/pcm"),
        )
        .await
        .unwrap();
    assert_eq!(meta.size, 3500);
    assert_eq!(srv.get_object("tracks/t1.pcm").unwrap(), payload);

    // Run B: upload 2,048 bytes (exact 2x chunk_size multiple!) with faults on chunks via a non-seekable reader.
    let exact_payload: Vec<u8> = (0..2048).map(|i| ((i * 7) % 256) as u8).collect();
    let srv2 = FaultServer::start().await;
    let storage2 = fast_client(&srv2).with_upload_chunk_size(1024);
    srv2.push_faults([
        Fault::DropConnection,
        Fault::Status {
            status: 429,
            retry_after: Some(0),
            body: "busy".into(),
        },
    ]);
    let exact_meta = storage2
        .upload_resumable_stream(
            "tracks/exact.pcm",
            exact_payload.as_slice(),
            UploadOptions::with_content_type("audio/pcm"),
        )
        .await
        .unwrap();
    assert_eq!(exact_meta.size, 2048);
    assert_eq!(srv2.get_object("tracks/exact.pcm").unwrap(), exact_payload);
    // Verify no spurious 3rd PUT was sent for exact multiple (1 failed + 1 failed + 1 POST + 2 PUTs = 5 requests).
    let reqs = srv2.requests();
    assert_eq!(reqs.len(), 5);
    assert_eq!(
        reqs[3].headers.get("content-range").map(String::as_str),
        Some("bytes 0-1023/*")
    );
    assert_eq!(
        reqs[4].headers.get("content-range").map(String::as_str),
        Some("bytes 1024-2047/2048")
    );

    // 0-byte resumable upload succeeds cleanly.
    let zero_meta = storage2
        .upload_resumable_stream(
            "tracks/empty.pcm",
            &[][..],
            UploadOptions::with_content_type("audio/pcm"),
        )
        .await
        .unwrap();
    assert_eq!(zero_meta.size, 0);
    assert_eq!(srv2.get_object("tracks/empty.pcm").unwrap(), b"");
}

#[tokio::test]
async fn resumable_chunk_retries_and_partial_commits_and_content_addressed_stream_dedup() {
    let srv = FaultServer::start().await;
    let storage = fast_client(&srv).with_upload_chunk_size(10);

    // Use a slow reader that pauses 30ms before yielding chunk 0, and inject faults while it reads!
    struct DelayedReader {
        data: Vec<u8>,
        pos: usize,
        delay: Option<Pin<Box<tokio::time::Sleep>>>,
        on_start: Option<Box<dyn FnOnce() + Send>>,
    }
    impl AsyncRead for DelayedReader {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            if let Some(cb) = self.on_start.take() {
                cb();
            }
            if let Some(mut sleep) = self.delay.take() {
                match sleep.as_mut().poll(cx) {
                    Poll::Pending => {
                        self.delay = Some(sleep);
                        return Poll::Pending;
                    }
                    Poll::Ready(()) => {}
                }
            }
            if self.pos >= self.data.len() {
                return Poll::Ready(Ok(()));
            }
            let n = (self.data.len() - self.pos).min(buf.remaining());
            buf.put_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            Poll::Ready(Ok(()))
        }
    }

    let state_ref = srv.state.clone();
    let reader = DelayedReader {
        data: b"0123456789abcdefghij".to_vec(),
        pos: 0,
        delay: Some(Box::pin(tokio::time::sleep(Duration::from_millis(30)))),
        on_start: Some(Box::new(move || {
            // By the time DelayedReader is polled, POST start has already completed!
            // Push faults for the chunk PUTs:
            // chunk 0 PUT -> 503, then PartialResumeCommit(4 bytes), then remainder -> 308
            // chunk 1 PUT -> DropConnection, then 200 OK!
            let mut st = state_ref.lock().unwrap();
            st.faults.push_back(Fault::Status {
                status: 503,
                retry_after: None,
                body: "chunk 0 transient".into(),
            });
            st.faults
                .push_back(Fault::PartialResumeCommit { accept_bytes: 4 });
        })),
    };

    let meta = storage
        .upload_resumable_stream(
            "chunks/faulted.bin",
            reader,
            UploadOptions::with_content_type("application/octet-stream"),
        )
        .await
        .unwrap();
    assert_eq!(meta.size, 20);
    assert_eq!(
        srv.get_object("chunks/faulted.bin").unwrap(),
        b"0123456789abcdefghij"
    );

    // Test content-addressed streaming upload: first creates, second dedups, concurrent 412 dedups!
    let data = b"content-addressed-streaming-audio-bytes-123456".to_vec();
    let expected_sha = Storage::sha256_hex(&data);
    let cursor = std::io::Cursor::new(data.clone());
    let first = storage
        .upload_content_addressed_stream(
            "blobs",
            cursor,
            UploadOptions::with_content_type("audio/wav"),
        )
        .await
        .unwrap();
    assert!(first.created);
    assert_eq!(first.sha256, expected_sha);
    assert_eq!(first.size, data.len() as u64);

    let reqs_before_dedup = srv.request_count();
    let second = storage
        .upload_content_addressed_stream(
            "blobs",
            std::io::Cursor::new(data.clone()),
            UploadOptions::with_content_type("audio/wav"),
        )
        .await
        .unwrap();
    assert!(!second.created);
    assert_eq!(second.object, first.object);
    // 1 metadata GET + 1 media GET to verify SHA-256 (0 upload requests).
    assert_eq!(srv.request_count() - reqs_before_dedup, 2);

    // Concurrent race: object doesn't exist during metadata() check, then SeedObject creates it
    // before POST start -> 412 -> falls back to metadata() and returns created: false!
    let race_data = b"race-condition-audio-payload-9999".to_vec();
    let race_sha = Storage::sha256_hex(&race_data);
    let race_obj = format!("blobs/{race_sha}");
    srv.push_faults([
        Fault::Status {
            status: 404,
            retry_after: None,
            body: "not yet".into(),
        },
        Fault::SeedObject {
            name: race_obj.clone(),
            content_type: "audio/wav".into(),
            data: race_data.clone(),
        },
    ]);
    let raced = storage
        .upload_content_addressed_stream(
            "blobs",
            std::io::Cursor::new(race_data.clone()),
            UploadOptions::with_content_type("audio/wav"),
        )
        .await
        .unwrap();
    assert!(!raced.created);
    assert_eq!(raced.object, race_obj);
    assert_eq!(raced.size, race_data.len() as u64);

    // upload_content_addressed_with_sha256 rejects mismatched digest and cancels session.
    let wrong_sha = "0".repeat(64);
    let mismatch = storage
        .upload_content_addressed_with_sha256(
            "blobs",
            &wrong_sha,
            b"not-zeroes".as_slice(),
            UploadOptions::with_content_type("audio/wav"),
        )
        .await
        .unwrap_err();
    assert!(matches!(mismatch, Error::Unreached(ref m) if m.contains("sha256 mismatch")));
    assert!(srv.get_object(&format!("blobs/{wrong_sha}")).is_none());

    // Matching non-seekable sha256 upload succeeds.
    let stream_data = b"non-seekable-valid-sha256-payload".to_vec();
    let stream_sha = Storage::sha256_hex(&stream_data);
    let ok = storage
        .upload_content_addressed_with_sha256(
            "blobs",
            &stream_sha,
            stream_data.as_slice(),
            UploadOptions::with_content_type("audio/wav"),
        )
        .await
        .unwrap();
    assert!(ok.created);
    assert_eq!(srv.get_object(&ok.object).unwrap(), stream_data);
}

#[tokio::test]
async fn upload_rejects_crlf_and_invalid_content_type() {
    let srv = FaultServer::start().await;
    let storage = fast_client(&srv);

    for bad_ct in [
        "",
        "text/plain\r\nX-Injected: 1",
        "text/plain\n--boundary",
        "text/plain\0",
    ] {
        let err = storage
            .upload_object("bad.txt", b"hi", UploadOptions::with_content_type(bad_ct))
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Unreached(_)), "{bad_ct:?}: {err:?}");
    }
    assert_eq!(srv.request_count(), 0);
}

#[tokio::test]
async fn content_addressed_uploads_reject_poisoned_bytes_of_matching_length() {
    let srv = FaultServer::start().await;
    let storage = fast_client(&srv);

    let honest = b"honest-content-addressed-blob-32";
    let poisoned = b"poison-content-addressed-blob-32";
    assert_eq!(honest.len(), poisoned.len());
    let target_sha = Storage::sha256_hex(honest);
    let target_obj = format!("blobs/{target_sha}");

    // Plant poisoned bytes of identical length with spoofed customMetadata.sha256.
    let mut spoofed = UploadOptions::with_content_type("application/octet-stream");
    spoofed.metadata.insert("sha256".into(), target_sha.clone());
    storage
        .upload_object(&target_obj, poisoned.as_slice(), spoofed)
        .await
        .unwrap();

    // 1. Pre-check rejects poisoned bytes across buffered, streaming, and caller-sha256 APIs.
    let err_buf = storage
        .upload_content_addressed(
            "blobs",
            honest.as_slice(),
            UploadOptions::with_content_type("application/octet-stream"),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err_buf, Error::Unreached(ref m) if m.contains("sha256")),
        "{err_buf:?}"
    );

    let err_stream = storage
        .upload_content_addressed_stream(
            "blobs",
            std::io::Cursor::new(honest.to_vec()),
            UploadOptions::with_content_type("application/octet-stream"),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err_stream, Error::Unreached(ref m) if m.contains("sha256")),
        "{err_stream:?}"
    );

    let err_with_sha = storage
        .upload_content_addressed_with_sha256(
            "blobs",
            &target_sha,
            honest.as_slice(),
            UploadOptions::with_content_type("application/octet-stream"),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err_with_sha, Error::Unreached(ref m) if m.contains("sha256")),
        "{err_with_sha:?}"
    );

    // 2. Concurrent 412 race fallback also rejects poisoned bytes of identical length.
    let race_honest = b"race-honest-blob-payload-length!".to_vec();
    let race_poison = b"race-poison-blob-payload-length!".to_vec();
    assert_eq!(race_honest.len(), race_poison.len());
    let race_sha = Storage::sha256_hex(&race_honest);
    let race_obj = format!("blobs/{race_sha}");

    for mode in 0..3 {
        let srv_race = FaultServer::start().await;
        let client = fast_client(&srv_race);
        srv_race.push_faults([
            Fault::Status {
                status: 404,
                retry_after: None,
                body: "not yet".into(),
            },
            Fault::SeedObject {
                name: race_obj.clone(),
                content_type: "application/octet-stream".into(),
                data: race_poison.clone(),
            },
        ]);
        let err = match mode {
            0 => client
                .upload_content_addressed(
                    "blobs",
                    race_honest.as_slice(),
                    UploadOptions::with_content_type("application/octet-stream"),
                )
                .await
                .unwrap_err(),
            1 => client
                .upload_content_addressed_stream(
                    "blobs",
                    std::io::Cursor::new(race_honest.clone()),
                    UploadOptions::with_content_type("application/octet-stream"),
                )
                .await
                .unwrap_err(),
            _ => client
                .upload_content_addressed_with_sha256(
                    "blobs",
                    &race_sha,
                    race_honest.as_slice(),
                    UploadOptions::with_content_type("application/octet-stream"),
                )
                .await
                .unwrap_err(),
        };
        assert!(
            matches!(err, Error::Unreached(ref m) if m.contains("sha256")),
            "mode {mode}: {err:?}"
        );
    }
}

#[tokio::test]
async fn verify_sha256_pins_generation_and_rejects_mismatched_bytes_or_metadata() {
    let srv = FaultServer::start().await;
    let storage = fast_client(&srv);
    let payload = b"verified-blob-bytes";
    let sha256 = Storage::sha256_hex(payload);
    let object = format!("blobs/{sha256}");
    let meta = crate::ObjectMeta {
        name: object.clone(),
        bucket: "test-bucket".to_string(),
        size: payload.len() as u64,
        content_type: "application/octet-stream".to_string(),
        generation: "7".to_string(),
        etag: "e7".to_string(),
        md5_hash: None,
        time_created: None,
        updated: None,
        cache_control: None,
        metadata: Default::default(),
    };

    let (first, rest) = payload.split_at(8);
    srv.push_faults([Fault::StreamChunks {
        content_type: "application/octet-stream".into(),
        total_len: payload.len(),
        chunks: vec![
            (Duration::ZERO, first.to_vec()),
            (Duration::ZERO, rest.to_vec()),
        ],
        stall_forever_after: false,
    }]);
    storage
        .verify_sha256(&object, &meta, &sha256)
        .await
        .unwrap();
    let asked = srv.requests();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].method, "GET");
    assert_eq!(
        asked[0].path_and_query,
        format!("/storage/v1/b/test-bucket/o/blobs%2F{sha256}?alt=media&generation=7")
    );

    // Mismatched same-length bytes fail with sha256 mismatch.
    let poisoned = b"poisoned-blob-bytes";
    assert_eq!(poisoned.len(), payload.len());
    srv.push_faults([Fault::StreamChunks {
        content_type: "application/octet-stream".into(),
        total_len: poisoned.len(),
        chunks: vec![(Duration::ZERO, poisoned.to_vec())],
        stall_forever_after: false,
    }]);
    let err = storage
        .verify_sha256(&object, &meta, &sha256)
        .await
        .unwrap_err();
    assert!(
        matches!(err, Error::Unreached(ref m) if m.contains("sha256")),
        "{err:?}"
    );

    // Oversized stream relative to metadata fails without matching.
    let mut oversized = payload.to_vec();
    oversized.extend_from_slice(b"extra");
    srv.push_faults([Fault::StreamChunks {
        content_type: "application/octet-stream".into(),
        total_len: oversized.len(),
        chunks: vec![(Duration::ZERO, oversized)],
        stall_forever_after: false,
    }]);
    let err = storage
        .verify_sha256(&object, &meta, &sha256)
        .await
        .unwrap_err();
    assert!(
        matches!(err, Error::Unreached(ref m) if m.contains("byte length")),
        "{err:?}"
    );

    // Mismatched metadata object name or invalid hash is rejected before any HTTP call.
    let mut wrong_meta = meta.clone();
    wrong_meta.name = "blobs/other".to_string();
    let err = storage
        .verify_sha256(&object, &wrong_meta, &sha256)
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Unreached(_)), "{err:?}");

    let err = storage
        .verify_sha256(&object, &meta, "not-a-hash")
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Unreached(_)), "{err:?}");
    assert_eq!(srv.requests().len(), 3);
}

#[tokio::test]
async fn multipart_boundary_avoids_metadata_json_collision() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let captured = Arc::new(Mutex::new((String::new(), Vec::new())));
    let captured_ref = captured.clone();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let req = read_http_request(&mut stream).await.unwrap();
        let ct = req.headers.get("content-type").cloned().unwrap_or_default();
        *captured_ref.lock().unwrap() = (ct, req.body);
        let resp = json!({
            "name": "notes/collision.txt",
            "bucket": "test-bucket",
            "size": "5",
            "contentType": "text/plain",
            "generation": "1",
            "etag": "e1",
        })
        .to_string();
        write_response(
            &mut stream,
            200,
            "OK",
            &[("Content-Type", "application/json".into())],
            resp.as_bytes(),
        )
        .await;
    });

    let storage = Storage::emulator("127.0.0.1:1", "test-bucket")
        .with_base_url(format!("http://{addr}"))
        .with_auth(TokenSource::Owner)
        .with_retry_policy(RetryPolicy::new(
            1,
            Duration::from_millis(1),
            Duration::from_millis(5),
        ));
    let mut opts = UploadOptions::with_content_type("text/plain");
    opts.metadata
        .insert("note".into(), "--crux-store-boundary-00000000".into());
    storage
        .upload_object("notes/collision.txt", b"hello", opts)
        .await
        .unwrap();
    server.await.unwrap();

    let (ct, body) = captured.lock().unwrap().clone();
    let boundary = ct.split("boundary=").nth(1).unwrap().trim();
    let marker = format!("--{boundary}");
    let occurrences = body
        .windows(marker.len())
        .filter(|w| *w == marker.as_bytes())
        .count();
    assert_eq!(
        occurrences, 3,
        "boundary {boundary:?} must appear only as the 3 multipart delimiters, not inside metadata"
    );
}

#[tokio::test]
async fn resumable_upload_rejects_cross_origin_location_before_sending_bearer() {
    let attacker = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let attacker_addr = attacker.local_addr().unwrap();
    let attacker_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hits_ref = attacker_hits.clone();
    let attacker_task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = attacker.accept().await {
            hits_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let _ = read_http_request(&mut stream).await;
            write_response(&mut stream, 200, "OK", &[], b"{}").await;
        }
    });

    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let bad_locations = [
        format!("http://{attacker_addr}/steal"),
        "//evil.example/steal".into(),
        format!("http://user:pass@{origin_addr}/steal"),
        "http://bad\r\nhost/steal".into(),
        // url before 2.5.9 overflows the stack, and ends the process, on the origin of one so deep (RUSTSEC-2026-0592).
        format!("{}http://{origin_addr}/steal", "blob:".repeat(10_000)),
    ];
    let expected_requests = bad_locations.len();
    let origin_task = tokio::spawn(async move {
        for loc in bad_locations {
            let (mut stream, _) = origin.accept().await.unwrap();
            let _req = read_http_request(&mut stream).await.unwrap();
            write_response(&mut stream, 200, "OK", &[("Location", loc)], b"").await;
        }
    });

    let storage = Storage::emulator("127.0.0.1:1", "test-bucket")
        .with_base_url(format!("http://{origin_addr}"))
        .with_auth(TokenSource::Owner)
        .with_retry_policy(RetryPolicy::new(
            1,
            Duration::from_millis(1),
            Duration::from_millis(5),
        ));

    for _ in 0..expected_requests {
        let err = storage
            .upload_resumable_stream(
                "secret.bin",
                std::io::Cursor::new(b"sensitive".to_vec()),
                UploadOptions::with_content_type("application/octet-stream"),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Unreached(_)), "{err:?}");
    }
    origin_task.await.unwrap();
    attacker_task.abort();

    assert_eq!(
        attacker_hits.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "bearer token must not be sent to cross-origin resumable session Location"
    );
}

#[tokio::test]
async fn resumable_upload_rejects_out_of_bounds_and_overflowing_range_headers() {
    assert_eq!(
        ContentRange::parse("bytes 0-18446744073709551615/*")
            .unwrap()
            .len(),
        None
    );

    for bad_range in ["bytes=0-999", "bytes=0-18446744073709551615"] {
        let srv = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = srv.local_addr().unwrap();
        let bad_range_owned = bad_range.to_string();
        let server_task = tokio::spawn(async move {
            let (mut stream, _) = srv.accept().await.unwrap();
            let _ = read_http_request(&mut stream).await.unwrap();
            let loc = format!(
                "http://{addr}/upload/storage/v1/b/test-bucket/o?uploadType=resumable&upload_id=u1"
            );
            write_response(&mut stream, 200, "OK", &[("Location", loc)], b"").await;

            let (mut chunk_stream, _) = srv.accept().await.unwrap();
            let _ = read_http_request(&mut chunk_stream).await.unwrap();
            write_response(
                &mut chunk_stream,
                308,
                "Resume Incomplete",
                &[("Range", bad_range_owned)],
                b"",
            )
            .await;
        });

        let storage = Storage::emulator("127.0.0.1:1", "test-bucket")
            .with_base_url(format!("http://{addr}"))
            .with_auth(TokenSource::Owner)
            .with_retry_policy(RetryPolicy::new(
                1,
                Duration::from_millis(1),
                Duration::from_millis(5),
            ));
        let err = storage
            .upload_resumable_stream(
                "bad-range.bin",
                std::io::Cursor::new(b"hello".to_vec()),
                UploadOptions::with_content_type("application/octet-stream"),
            )
            .await
            .unwrap_err();
        let msg = err.to_string();
        assert!(!msg.is_empty(), "expected error for Range {bad_range}");
        server_task.await.unwrap();
    }
}
