use super::*;
use serde_json::Map;

fn doc_with(fields: Value) -> Document {
    Document {
        name: "projects/p/databases/(default)/documents/sandbox_passes/pass-1".to_string(),
        path: "sandbox_passes/pass-1".to_string(),
        fields: fields.as_object().cloned().unwrap_or_else(Map::new),
        create_time: None,
        update_time: None,
    }
}

/// The path the authorizer judges is byte for byte the object signed, for every path the route takes
/// (`crux#657`): a whitespace-edged segment is refused, not trimmed into another object's name.
#[tokio::test]
async fn the_path_authorized_is_the_object_signed() {
    let signer = SignedUrlMinter::emulator("127.0.0.1:9", "bucket");
    let inputs = [
        "/ private/x",
        "/\u{3000}private/x",
        "//\tprivate/x",
        " private/x",
        "private/x ",
        "private /x",
        "private/\u{a0}x",
        "private/x\n",
        " /private/x",
        "private/x",
        "/private/x",
        "a b/c d.png",
    ];
    let mut differ = Vec::new();
    let mut taken = Vec::new();
    for raw in inputs {
        let Some(path) = safe_relative_path(raw) else {
            continue;
        };
        let url = signer.sign_get(&path, None).await.unwrap().url;
        let signed = url
            .split('?')
            .next()
            .unwrap()
            .split_once("/bucket/")
            .unwrap()
            .1;
        if signed != crate::pct_encode_path(&path) {
            differ.push((path.clone(), signed.to_string()));
        }
        taken.push(path);
    }
    assert!(
        differ.is_empty(),
        "authorized path != signed object: {differ:?}"
    );
    assert_eq!(
        taken,
        ["private/x", "private/x", "a b/c d.png"],
        "only names with no whitespace at a segment's edge are taken; inner spaces are kept"
    );
}

/// Neither signer nor storage renames an object after it was judged: what they would have trimmed, they refuse
/// (`crux#657`).
#[tokio::test]
async fn the_signer_and_storage_refuse_what_they_would_have_trimmed() {
    let signer = SignedUrlMinter::emulator("127.0.0.1:9", "bucket");
    let storage = Storage::emulator("127.0.0.1:9", "bucket");
    for bad in [
        " private/x",
        "private/x ",
        "/private/x",
        "\u{3000}private/x",
        "a/\tb",
        "a//b",
        "",
    ] {
        assert!(
            signer.sign_get(bad, None).await.is_err(),
            "signer took {bad:?}"
        );
        assert!(storage.xml_path(bad).is_err(), "storage took {bad:?}");
    }
    assert_eq!(
        storage.xml_path("a b/c d.png").unwrap(),
        "/bucket/a%20b/c%20d.png"
    );
    assert!(signer
        .sign_get("a b/c d.png", None)
        .await
        .unwrap()
        .url
        .contains("/bucket/a%20b/c%20d.png?"));
}

#[test]
fn resolve_pass_object_and_entry_require_hex_sha256_under_blob_prefix() {
    let valid_sha = "a".repeat(64);
    let top = doc_with(json!({ "sha256": valid_sha }));
    let resolved = resolve_pass_object(&top, "index.html", "blobs").unwrap();
    assert_eq!(resolved.object, format!("blobs/{valid_sha}"));

    let entry_ok = json!({ "sha256": valid_sha, "contentType": "text/html" });
    let resolved_entry = resolve_entry(&entry_ok, "blobs").unwrap();
    assert_eq!(resolved_entry.object, format!("blobs/{valid_sha}"));
    assert_eq!(resolved_entry.content_type.as_deref(), Some("text/html"));

    for bad_sha in [
        "private/secret.txt",
        &format!("blobs/{valid_sha}"),
        "../secret.txt",
        &"A".repeat(64),
        "abc",
        "",
    ] {
        let doc = doc_with(json!({ "sha256": bad_sha }));
        assert!(
            resolve_pass_object(&doc, "index.html", "blobs").is_none(),
            "top-level sha256 {bad_sha:?} must be rejected"
        );
        let files_doc = doc_with(json!({
            "files": {
                "index.html": { "sha256": bad_sha }
            }
        }));
        assert!(
            resolve_pass_object(&files_doc, "index.html", "blobs").is_none(),
            "files entry sha256 {bad_sha:?} must be rejected"
        );
        assert!(
            resolve_entry(&json!({ "sha256": bad_sha }), "blobs").is_none(),
            "resolve_entry sha256 {bad_sha:?} must be rejected"
        );
    }
}
