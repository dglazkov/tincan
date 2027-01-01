//! Secret redaction tests for Debug formatting, IAM custom tokens, and resumable upload URIs.

use std::time::Duration;

use serde_json::{Map, Value};
use tokio::net::TcpListener;

use crate::{
    ForwardedHostTrust, MediaAccessRequest, RetryPolicy, Storage, TokenProvider, TokenSource,
    UploadOptions,
};

use super::fault_server::{read_http_request, write_response};

#[test]
fn debug_never_says_a_token_or_a_secret() {
    let claims: Map<String, Value> = Map::new();
    let given = TokenSource::Given("SECRET".into());
    let said = [
        format!("{given:?}"),
        format!("{:?}", TokenProvider::new(given)),
        format!(
            "{:?}",
            TokenSource::iam_custom_token("SECRET", "server", claims.clone(), None)
        ),
        format!(
            "{:?}",
            TokenSource::iam_custom_token("SECRET", "server", claims.clone(), Some("sa@p".into()))
        ),
        format!(
            "{:?}",
            MediaAccessRequest {
                token: ::auth::Token {
                    uid: "alice".into(),
                    email: String::new(),
                    email_verified: false,
                    provider: "custom".into(),
                    claims,
                },
                id_token: "SECRET".into(),
                path: "a.png".into(),
            }
        ),
        format!(
            "{:?}",
            ForwardedHostTrust::ProxySecret {
                header: "x-proxy".into(),
                secret: "SECRET".into(),
                upstream_hosts: vec!["a.run.app".into()],
            }
        ),
    ];
    for said in said {
        assert!(!said.contains("SECRET"), "{said}");
        assert!(said.contains("<redacted>"), "{said}");
    }
}

#[tokio::test]
async fn iam_custom_token_and_resumable_upload_errors_never_say_url_secrets() {
    use crate::google_auth::TokenProvider as StoreTokenProvider;

    let srv = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = srv.local_addr().unwrap();
    let server = tokio::spawn(async move {
        for i in 0..4 {
            let (mut stream, _) = srv.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            if req.path_and_query.contains("/metadata/") {
                if req.path_and_query.ends_with("/email") {
                    write_response(
                        &mut stream,
                        200,
                        "OK",
                        &[],
                        b"svc@proj.iam.gserviceaccount.com",
                    )
                    .await;
                } else {
                    write_response(
                        &mut stream,
                        200,
                        "OK",
                        &[],
                        br#"{"access_token":"meta-tok","expires_in":3600}"#,
                    )
                    .await;
                }
            } else if req.path_and_query.contains(":signJwt") {
                write_response(
                    &mut stream,
                    200,
                    "OK",
                    &[],
                    br#"{"signedJwt":"fake.jwt.sig"}"#,
                )
                .await;
            } else if req.path_and_query.contains("signInWithCustomToken") {
                if i == 3 {
                    drop(stream);
                } else {
                    write_response(&mut stream, 200, "OK", &[], b"not-json").await;
                }
            }
        }
    });

    let base = format!("http://{addr}");
    let provider = StoreTokenProvider::new(TokenSource::iam_custom_token(
        "SECRET_FIREBASE_KEY",
        "server",
        Map::new(),
        None,
    ))
    .with_metadata_base(format!("{base}/metadata/"))
    .with_iam_base(format!("{base}/iam"))
    .with_identity_toolkit_base(format!("{base}/idtk"));

    let err = provider.bearer_token().await.unwrap_err();
    let said = format!("{err:?} | {err}");
    assert!(!said.contains("SECRET_FIREBASE_KEY"), "{said}");
    assert!(said.contains("key=<redacted>"), "{said}");
    server.await.unwrap();

    // HTTP 400 from signInWithCustomToken echoing api_key or signed_jwt must also redact both.
    let srv_400 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr_400 = srv_400.local_addr().unwrap();
    let server_400 = tokio::spawn(async move {
        for _ in 0..4 {
            let (mut stream, _) = srv_400.accept().await.unwrap();
            let req = read_http_request(&mut stream).await.unwrap();
            if req.path_and_query.contains("/metadata/") {
                if req.path_and_query.ends_with("/email") {
                    write_response(
                        &mut stream,
                        200,
                        "OK",
                        &[],
                        b"svc@proj.iam.gserviceaccount.com",
                    )
                    .await;
                } else {
                    write_response(
                        &mut stream,
                        200,
                        "OK",
                        &[],
                        br#"{"access_token":"meta-tok","expires_in":3600}"#,
                    )
                    .await;
                }
            } else if req.path_and_query.contains(":signJwt") {
                write_response(
                    &mut stream,
                    200,
                    "OK",
                    &[],
                    br#"{"signedJwt":"SECRET_SIGNED_CUSTOM_JWT"}"#,
                )
                .await;
            } else if req.path_and_query.contains("signInWithCustomToken") {
                write_response(
                    &mut stream,
                    400,
                    "Bad Request",
                    &[],
                    br#"{"error":{"message":"API key SECRET_FIREBASE_KEY rejected token SECRET_SIGNED_CUSTOM_JWT"}}"#,
                )
                .await;
            }
        }
    });
    let base_400 = format!("http://{addr_400}");
    let provider_400 = StoreTokenProvider::new(TokenSource::iam_custom_token(
        "SECRET_FIREBASE_KEY",
        "server",
        Map::new(),
        None,
    ))
    .with_metadata_base(format!("{base_400}/metadata/"))
    .with_iam_base(format!("{base_400}/iam"))
    .with_identity_toolkit_base(format!("{base_400}/idtk"));

    let err_400 = provider_400.bearer_token().await.unwrap_err();
    let said_400 = format!("{err_400:?} | {err_400}");
    assert!(!said_400.contains("SECRET_FIREBASE_KEY"), "{said_400}");
    assert!(!said_400.contains("SECRET_SIGNED_CUSTOM_JWT"), "{said_400}");
    assert!(said_400.contains("<redacted>"), "{said_400}");
    server_400.await.unwrap();

    // Resumable upload chunk failure must not leak upload_id from session_uri.
    let upload_srv = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upload_addr = upload_srv.local_addr().unwrap();
    let upload_task = tokio::spawn(async move {
        let (mut stream, _) = upload_srv.accept().await.unwrap();
        let _ = read_http_request(&mut stream).await.unwrap();
        let loc = format!(
            "http://{upload_addr}/upload/storage/v1/b/test-bucket/o?uploadType=resumable&upload_id=SECRET_UPLOAD_SESSION"
        );
        write_response(&mut stream, 200, "OK", &[("Location", loc)], b"").await;

        let (mut chunk_stream, _) = upload_srv.accept().await.unwrap();
        let _ = read_http_request(&mut chunk_stream).await;
        drop(chunk_stream);
    });

    let storage = Storage::emulator("127.0.0.1:1", "test-bucket")
        .with_base_url(format!("http://{upload_addr}"))
        .with_auth(TokenSource::Owner)
        .with_retry_policy(RetryPolicy::new(
            1,
            Duration::from_millis(1),
            Duration::from_millis(5),
        ));
    let err = storage
        .upload_resumable_stream(
            "secret.bin",
            std::io::Cursor::new(b"payload".to_vec()),
            UploadOptions::with_content_type("application/octet-stream"),
        )
        .await
        .unwrap_err();
    let said = format!("{err:?} | {err}");
    assert!(!said.contains("SECRET_UPLOAD_SESSION"), "{said}");
    assert!(said.contains("uploadType=resumable"), "{said}");
    assert!(said.contains("upload_id=<redacted>"), "{said}");
    upload_task.await.unwrap();
}

/// Object metadata as Cloud Storage gives it, with a Firebase download token, the permanent link
/// `remove_download_tokens` closes.
fn meta_with_download_token(key: &str) -> crate::ObjectMeta {
    crate::ObjectMeta {
        name: "blobs/private/abc.png".into(),
        bucket: "b.appspot.com".into(),
        size: 3,
        content_type: "image/png".into(),
        generation: "1".into(),
        etag: "e".into(),
        md5_hash: None,
        time_created: None,
        updated: None,
        cache_control: None,
        metadata: [
            ("sha256".to_string(), "abc".to_string()),
            (key.to_string(), "TOKEN-1,TOKEN-2".to_string()),
        ]
        .into_iter()
        .collect(),
    }
}

#[test]
fn object_meta_debug_never_says_a_download_token() {
    for key in [
        "firebaseStorageDownloadTokens",
        "FirebaseStorageDownloadTokens",
    ] {
        let meta = meta_with_download_token(key);
        let said = format!("{meta:?}");
        assert!(!said.contains("TOKEN"), "{said}");
        assert!(said.contains("blobs/private/abc.png"), "{said}");
        assert!(said.contains(key), "{said}");
        assert!(said.contains("<redacted>"), "{said}");
        assert!(said.contains(r#""sha256": "abc""#), "{said}");
        // `{:#?}` writes the same fields across lines.
        assert!(!format!("{meta:#?}").contains("TOKEN"));
    }
}

#[test]
fn uploaded_blob_debug_never_says_a_download_token() {
    let blob = crate::UploadedBlob {
        object: "blobs/private/abc.png".into(),
        sha256: "abc".into(),
        content_type: "image/png".into(),
        size: 3,
        created: true,
        meta: meta_with_download_token("firebaseStorageDownloadTokens"),
    };
    let said = format!("{blob:?}");
    assert!(!said.contains("TOKEN"), "{said}");
    assert!(said.contains("blobs/private/abc.png"), "{said}");
}

/// Signed URLs as the minter writes them, and with the signature first, last, alone, in another case,
/// and before a fragment.
const SIGNED_URLS: &[&str] = &[
    "https://storage.googleapis.com/b/blobs/abc.png?X-Goog-Algorithm=GOOG4-RSA-SHA256&X-Goog-Credential=sa%40p%2F20261217%2Fauto%2Fstorage%2Fgoog4_request&X-Goog-Date=20261217T000000Z&X-Goog-Expires=900&X-Goog-SignedHeaders=host&X-Goog-Signature=SIGNATURE0123",
    "http://127.0.0.1:9199/b/blobs/abc.png?X-Goog-Signature=SIGNATURE0123&X-Goog-Expires=900",
    "https://storage.googleapis.com/b/blobs/abc.png?X-Goog-Signature=SIGNATURE0123",
    "https://storage.googleapis.com/b/blobs/abc.png?x-goog-signature=SIGNATURE0123&X-Goog-Expires=900",
    "https://storage.googleapis.com/b/blobs/abc.png?X-Goog-Expires=900&X-Goog-Signature=SIGNATURE0123#top",
];

#[test]
fn signed_url_debug_never_says_the_signature() {
    for url in SIGNED_URLS {
        let signed = crate::SignedUrl {
            url: url.to_string(),
            expires_at: "2026-12-17T00:15:00Z".into(),
            expires_at_unix: 1_797_466_500,
        };
        let said = format!("{signed:?}");
        assert!(!said.contains("SIGNATURE0123"), "{said}");
        assert!(said.contains("/b/blobs/abc.png?"), "{said}");
        assert!(said.contains("=<redacted>"), "{said}");
        assert!(said.contains("2026-12-17T00:15:00Z"), "{said}");
    }
}

#[test]
fn signed_media_response_debug_never_says_the_signature_but_its_json_does() {
    for url in SIGNED_URLS {
        let response = crate::SignedMediaResponse {
            url: url.to_string(),
            expires_at: "2026-12-17T00:15:00Z".into(),
        };
        let said = format!("{response:?}");
        assert!(!said.contains("SIGNATURE0123"), "{said}");
        assert!(said.contains("/b/blobs/abc.png?"), "{said}");
        assert!(said.contains("=<redacted>"), "{said}");
        // The caller still gets the whole URL.
        let json: Value = serde_json::to_value(&response).unwrap();
        assert_eq!(json["url"], *url);
    }
}
