//! Firestore client retry, timeout, error-chain, and query encoding tests.

use std::time::Duration;

use serde_json::json;
use tokio::net::TcpListener;

use crate::{
    Error, Firestore, ListOptions, Precondition, Query, RetryPolicy, TokenSource, WriteOp,
    WriteOptions, DEFAULT_ATTEMPT_TIMEOUT, DEFAULT_CONNECT_TIMEOUT, DEFAULT_RETRY_PAUSES,
};

use super::fault_server::{
    fast_firestore, read_http_request, write_response, Fault, FaultServer, HeldClock,
};

#[tokio::test]
async fn firestore_default_timeouts_retry_pauses_and_builders() {
    let emu = Firestore::emulator("127.0.0.1:1", "test-proj");
    assert_eq!(emu.connect_timeout(), DEFAULT_CONNECT_TIMEOUT);
    assert_eq!(emu.connect_timeout(), Duration::from_secs(10));
    assert_eq!(emu.attempt_timeout(), DEFAULT_ATTEMPT_TIMEOUT);
    assert_eq!(emu.attempt_timeout(), Duration::from_secs(60));
    assert_eq!(emu.retry_policy(), &RetryPolicy::default());
    assert_eq!(
        emu.retry_policy(),
        &RetryPolicy::from_pauses(DEFAULT_RETRY_PAUSES.to_vec())
    );
    assert_eq!(emu.retry_policy().max_attempts, 3);
    assert_eq!(
        DEFAULT_RETRY_PAUSES,
        [Duration::from_millis(250), Duration::from_millis(1000)]
    );

    let prod = Firestore::google("test-proj", TokenSource::Owner);
    assert_eq!(prod.connect_timeout(), DEFAULT_CONNECT_TIMEOUT);
    assert_eq!(prod.attempt_timeout(), DEFAULT_ATTEMPT_TIMEOUT);
    assert_eq!(prod.retry_policy(), &RetryPolicy::default());
    assert_eq!(
        prod.retry_policy(),
        &RetryPolicy::from_pauses(DEFAULT_RETRY_PAUSES.to_vec())
    );

    let without_retries = emu.clone().with_retry_policy(RetryPolicy::none());
    assert_eq!(without_retries.retry_policy(), &RetryPolicy::none());

    let custom = emu
        .with_connect_timeout(Duration::from_secs(3))
        .with_timeout(Duration::from_secs(12))
        .with_retry_pauses([Duration::from_millis(5), Duration::from_millis(25)]);
    assert_eq!(custom.connect_timeout(), Duration::from_secs(3));
    assert_eq!(custom.attempt_timeout(), Duration::from_secs(12));
    assert_eq!(
        custom.retry_policy(),
        &RetryPolicy::from_pauses([Duration::from_millis(5), Duration::from_millis(25)])
    );
}

#[tokio::test]
async fn firestore_retries_idempotent_reads_and_never_retries_writes() {
    let srv = FaultServer::start().await;
    srv.put_doc("posts/p1", json!({ "title": "first" }));
    srv.put_doc("posts/p2", json!({ "title": "second" }));
    let fs = fast_firestore(&srv);

    // 1. get_raw retries across dropped connection, 429, 503, 500, and 408.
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
            status: 408,
            retry_after: None,
            body: "timeout".into(),
        },
    ]);
    let doc = fs.get_raw("posts/p1").await.unwrap().expect("doc exists");
    assert_eq!(doc.fields["title"], json!("first"));
    assert_eq!(srv.request_count(), 5);

    // 2. get_raw stops immediately on 404 (Ok(None)) and 403 without retrying.
    let before_404 = srv.request_count();
    assert!(fs.get_raw("posts/missing").await.unwrap().is_none());
    assert_eq!(srv.request_count() - before_404, 1);

    let before_403 = srv.request_count();
    srv.push_faults([Fault::Status {
        status: 403,
        retry_after: None,
        body: "forbidden".into(),
    }]);
    assert!(fs.get_raw("posts/p1").await.unwrap_err().is_forbidden());
    assert_eq!(srv.request_count() - before_403, 1);

    // 3. list_raw retries across DropConnection, 502, and DropAfterPartialBody.
    let before_list = srv.request_count();
    srv.push_faults([
        Fault::DropConnection,
        Fault::Status {
            status: 502,
            retry_after: None,
            body: "bad gateway".into(),
        },
        Fault::DropAfterPartialBody {
            total_len: 128,
            partial: b"{\"documents\":[".to_vec(),
        },
    ]);
    let page = fs
        .list_raw(
            "posts",
            ListOptions {
                page_size: Some(300),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(page.docs.len(), 2);
    assert_eq!(srv.request_count() - before_list, 4);

    // 4. batch_get retries across 429 and 503, preserving order and missing slots.
    let before_batch = srv.request_count();
    srv.push_faults([
        Fault::Status {
            status: 429,
            retry_after: Some(0),
            body: "quota".into(),
        },
        Fault::Status {
            status: 503,
            retry_after: None,
            body: "unavailable".into(),
        },
    ]);
    let batch = fs
        .batch_get(&["posts/p2", "posts/missing", "posts/p1"])
        .await
        .unwrap();
    assert_eq!(batch.len(), 3);
    assert_eq!(batch[0].as_ref().unwrap().id(), "p2");
    assert!(batch[1].is_none());
    assert_eq!(batch[2].as_ref().unwrap().id(), "p1");
    assert_eq!(srv.request_count() - before_batch, 3);

    // 5. query_raw retries across stalled attempt_timeout and 500.
    let before_query = srv.request_count();
    let limit = Duration::from_millis(60);
    let short_timeout_fs = fs
        .clone()
        .with_attempt_timeout(limit)
        .with_retry_policy(RetryPolicy::from_pauses([Duration::ZERO, Duration::ZERO]));
    srv.push_faults([
        Fault::Stall,
        Fault::Status {
            status: 500,
            retry_after: None,
            body: "internal".into(),
        },
    ]);
    let clock = HeldClock::hold();
    let query = Query::collection("posts");
    let queried = clock
        .at_limits(&srv, limit, 1, short_timeout_fs.query_raw(&query))
        .await;
    drop(clock);
    assert_eq!(queried.unwrap().len(), 2);
    assert_eq!(srv.request_count() - before_query, 3);

    // 6. Exhausting bounded retries returns the last transient error after max_attempts tries.
    let limited = fast_firestore(&srv).with_retry_policy(RetryPolicy::new(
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
    let err = limited.get_raw("posts/p1").await.unwrap_err();
    assert!(matches!(err, Error::Said(503, ref s) if s == "fail-3"));
    assert_eq!(srv.request_count() - before_exhaust, 3);

    // 7. Writes (set/patch, delete, commit, tx.commit) never blindly retry on 503 or DropConnection.
    let before_set = srv.request_count();
    srv.push_faults([Fault::Status {
        status: 503,
        retry_after: None,
        body: "no-retry-set".into(),
    }]);
    assert!(fs
        .set("posts/p3", &json!({ "title": "third" }))
        .await
        .is_err());
    assert_eq!(srv.request_count() - before_set, 1);

    let before_del = srv.request_count();
    srv.push_faults([Fault::Status {
        status: 503,
        retry_after: None,
        body: "no-retry-del".into(),
    }]);
    assert!(fs.delete("posts/p1", None).await.is_err());
    assert_eq!(srv.request_count() - before_del, 1);

    let before_commit = srv.request_count();
    srv.push_faults([Fault::Status {
        status: 503,
        retry_after: None,
        body: "no-retry-commit".into(),
    }]);
    assert!(fs
        .commit(vec![WriteOp::Delete {
            path: "posts/p1".into(),
            precondition: None,
        }])
        .await
        .is_err());
    assert_eq!(srv.request_count() - before_commit, 1);

    let before_tx = srv.request_count();
    srv.push_faults([Fault::DropConnection]); // retried on tx.get_raw
    let tx_state = srv.state.clone();
    let tx_err = fs
        .transaction(move |tx| {
            let tx_state = tx_state.clone();
            async move {
                let _ = tx.get_raw("posts/p1").await?;
                tx_state.lock().unwrap().faults.push_back(Fault::Status {
                    status: 503,
                    retry_after: None,
                    body: "no-retry-tx-commit".into(),
                });
                tx.delete("posts/p1");
                Ok(())
            }
        })
        .await
        .unwrap_err();
    assert!(matches!(tx_err, Error::Said(503, ref s) if s == "no-retry-tx-commit"));
    assert_eq!(srv.request_count() - before_tx, 3);
}

#[tokio::test]
async fn firestore_error_source_chain_preserves_transport_and_timeout_causes() {
    let srv = FaultServer::start().await;
    let no_retry_fs = fast_firestore(&srv).with_retry_policy(RetryPolicy::none());

    // 1. Dropped connection includes the hyper/reqwest cause chain beyond bare "error sending request for url (...)".
    srv.push_faults([Fault::DropConnection]);
    let drop_err = no_retry_fs.get_raw("posts/p1").await.unwrap_err();
    let drop_msg = match drop_err {
        Error::Unreached(msg) => msg,
        other => panic!("expected Error::Unreached, got {other:?}"),
    };
    let after_url = drop_msg
        .split_once("): ")
        .map(|(_, tail)| tail)
        .unwrap_or("");
    assert!(
        !after_url.is_empty(),
        "dropped connection lost source chain: {drop_msg}"
    );

    // 2. Commit transport failure (not retried) also preserves the source chain.
    srv.push_faults([Fault::DropConnection]);
    let commit_err = no_retry_fs
        .commit(vec![WriteOp::Delete {
            path: "posts/p1".into(),
            precondition: None,
        }])
        .await
        .unwrap_err();
    let commit_msg = match commit_err {
        Error::Unreached(msg) => msg,
        other => panic!("expected Error::Unreached, got {other:?}"),
    };
    assert!(
        commit_msg.contains("): "),
        "commit error lost source chain: {commit_msg}"
    );

    // 3. Connection refused on a closed local port includes connect/OS cause chain.
    let closed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_addr = closed_listener.local_addr().unwrap();
    drop(closed_listener);
    let refused_fs = Firestore::emulator(closed_addr.to_string(), "test-proj")
        .with_retry_policy(RetryPolicy::none());
    let refused_err = refused_fs.get_raw("posts/p1").await.unwrap_err();
    let refused_msg = match refused_err {
        Error::Unreached(msg) => msg,
        other => panic!("expected Error::Unreached, got {other:?}"),
    };
    let lower = refused_msg.to_ascii_lowercase();
    assert!(
        refused_msg.contains("): ") && (lower.contains("connect") || lower.contains("refused")),
        "connection refused error lost source chain: {refused_msg}"
    );

    // 4. Stalled request reports timeout.
    let limit = Duration::from_millis(80);
    let limited_fs = no_retry_fs.with_attempt_timeout(limit);
    let clock = HeldClock::hold();
    srv.push_faults([Fault::Stall]);
    let timeout_err = clock
        .at_limit(&srv, limit, limited_fs.get_raw("posts/p1"))
        .await
        .unwrap_err();
    let timeout_msg = match timeout_err {
        Error::Unreached(msg) => msg,
        other => panic!("expected Error::Unreached, got {other:?}"),
    };
    assert!(
        timeout_msg.contains("timed out"),
        "expected timeout detail in {timeout_msg}"
    );
}

#[tokio::test]
async fn query_raw_percent_encodes_parent_document_path() {
    use std::sync::{Arc, Mutex};

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let captured_path = Arc::new(Mutex::new(String::new()));
    let captured_ref = captured_path.clone();

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let req = read_http_request(&mut stream).await.unwrap();
        *captured_ref.lock().unwrap() = req.path_and_query;
        write_response(
            &mut stream,
            200,
            "OK",
            &[("Content-Type", "application/json".into())],
            b"[]",
        )
        .await;
    });

    let fs = Firestore::emulator("127.0.0.1:1", "test-proj")
        .with_base_url(format!("http://{addr}"))
        .with_auth(TokenSource::Owner)
        .with_retry_policy(RetryPolicy::new(
            1,
            Duration::from_millis(1),
            Duration::from_millis(5),
        ));

    let docs = fs
        .query_raw(&Query::collection("items").parent("rooms/a?x=1#frag"))
        .await
        .unwrap();
    assert!(docs.is_empty());
    server.await.unwrap();

    let target = captured_path.lock().unwrap().clone();
    assert_eq!(
        target,
        "/projects/test-proj/databases/(default)/documents/rooms/a%3Fx%3D1%23frag:runQuery"
    );
}

/// A whole-document `patch_with` held to an `updateTime` answers from its `:commit` alone, with no
/// read back; a masked one, or a stand-in whose commit names no `updateTime`, still reads it back
/// (crux#580).
#[tokio::test]
async fn patch_with_update_time_answers_from_the_commit_without_reading_back() {
    let srv = FaultServer::start().await;
    srv.put_doc("posts/p1", json!({ "title": "first" }));
    let fs = fast_firestore(&srv);
    let fields = json!({ "title": "second", "n": 7, "tags": ["a", { "b": null }], "r": 1.5 });
    let fields = fields.as_object().unwrap().clone();

    let before = srv.request_count();
    let doc = fs
        .patch_with(
            "posts/p1",
            fields.clone(),
            WriteOptions {
                precondition: Some(Precondition::UpdateTime("2026-11-27T00:00:00Z".into())),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let sent = &srv.requests()[before..];
    assert_eq!(sent.len(), 1, "one :commit and nothing else");
    assert_eq!(sent[0].method, "POST");
    assert!(sent[0].path_and_query.ends_with("/documents:commit"));
    let stored = fs.get_raw("posts/p1").await.unwrap().unwrap();
    assert_eq!(doc.update_time, stored.update_time);
    assert!(doc.update_time.is_some());
    assert_ne!(doc.update_time.as_deref(), Some("2026-11-27T00:00:00Z"));
    assert_eq!(doc.fields, stored.fields);
    assert_eq!(doc.fields, fields);
    assert_eq!(doc.name, stored.name);
    assert_eq!(doc.path, "posts/p1");
    assert_eq!(doc.id(), "p1");

    // A masked patch merges with what is there, so it reads the document back.
    let before = srv.request_count();
    let masked = fs
        .patch_with(
            "posts/p1",
            json!({ "title": "third" }).as_object().unwrap().clone(),
            WriteOptions {
                mask: Some(vec!["title".into()]),
                precondition: Some(Precondition::UpdateTime(doc.update_time.clone().unwrap())),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let sent = &srv.requests()[before..];
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].method, "GET");
    assert_eq!(
        masked.update_time,
        fs.get_raw("posts/p1").await.unwrap().unwrap().update_time
    );

    // A commit answered with no updateTime falls back to reading the document.
    srv.push_faults([Fault::Status {
        status: 200,
        retry_after: None,
        body: "{}".into(),
    }]);
    let before = srv.request_count();
    let fallback = fs
        .patch_with(
            "posts/p1",
            fields.clone(),
            WriteOptions {
                precondition: Some(Precondition::UpdateTime(
                    masked.update_time.clone().unwrap(),
                )),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let sent = &srv.requests()[before..];
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].method, "GET");
    assert_eq!(fallback.update_time, masked.update_time);
}

/// `commit_results` and a transaction's results give each write's `updateTime`, in order, and the
/// commit's time, as the `:commit` answered them (crux#580).
#[tokio::test]
async fn commit_results_and_transactions_return_write_results() {
    let srv = FaultServer::start().await;
    srv.put_doc("posts/gone", json!({ "title": "old" }));
    let fs = fast_firestore(&srv);

    let empty = fs.commit_results(Vec::new()).await.unwrap();
    assert!(empty.write_results.is_empty());
    assert_eq!(empty.commit_time, None);
    assert_eq!(srv.request_count(), 0);

    let result = fs
        .commit_results(vec![
            WriteOp::Set {
                path: "posts/a".into(),
                fields: json!({ "title": "a" }).as_object().unwrap().clone(),
                mask: None,
                server_timestamps: Vec::new(),
                precondition: None,
            },
            WriteOp::Delete {
                path: "posts/gone".into(),
                precondition: None,
            },
        ])
        .await
        .unwrap();
    assert_eq!(srv.request_count(), 1);
    assert_eq!(result.write_results.len(), 2);
    let a = fs.get_raw("posts/a").await.unwrap().unwrap();
    assert_eq!(result.write_results[0].update_time, a.update_time);
    assert!(a.update_time.is_some());
    assert_eq!(result.write_results[1].update_time, None);
    assert_eq!(result.commit_time, a.update_time);

    let before = srv.request_count();
    let (title, tx_result) = fs
        .transaction_with_results(|tx| async move {
            let doc = tx.get_raw("posts/a").await?.unwrap();
            let title = doc.fields["title"].as_str().unwrap().to_string() + "!";
            tx.patch(
                "posts/a",
                json!({ "title": title }).as_object().unwrap().clone(),
            );
            Ok(title)
        })
        .await
        .unwrap();
    assert_eq!(title, "a!");
    assert_eq!(srv.request_count() - before, 2, "one read and one :commit");
    assert_eq!(tx_result.write_results.len(), 1);
    let after = fs.get_raw("posts/a").await.unwrap().unwrap();
    assert_eq!(after.fields["title"], "a!");
    assert_eq!(tx_result.write_results[0].update_time, after.update_time);
    assert_ne!(after.update_time, a.update_time);

    let (_, nothing) = fs
        .run_transaction_with_results(2, |_tx| async move { Ok(()) })
        .await
        .unwrap();
    assert_eq!(nothing, crate::CommitResult::default());
}
