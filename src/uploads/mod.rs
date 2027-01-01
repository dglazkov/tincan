// arch: layer uploads as owner
//! Private browser uploads, closed and hash-verified before they are recorded, with the server's own account, which
//! Storage rules do not judge. In a directory of its own, as a layer of `nerd project arch`'s is.

use std::future::Future;

use store::{Error, ObjectMeta, Storage};

/// Maximum browser upload size enforced by starter `storage.rules` (`16 MiB`).
const MAX_UPLOAD_BYTES: u64 = 16 * 1024 * 1024;

/// Longest uid Firebase Auth gives a user, in bytes.
const MAX_UID_BYTES: usize = 128;

/// Closes `uid`'s private upload `blobs/{uid}/{sha256}`, verifies its content SHA-256, and records it by `record`.
///
/// `uid` is the signed-in user the server let in, never a word of the page's: `storage.rules` lets each user write
/// only under their own uid, so a user who names another's hash finds nothing of theirs to record, and junk another
/// user uploads at a hash blocks no one else's upload of it (crux#665). The same file from two users is kept twice.
///
/// Firebase answers a browser's upload with a download token, whose link skips `storage.rules` and never expires.
/// `storage.rules` enforces an upload grant and a 16 MiB cap, but rules cannot hash file bytes, so a signed-in user
/// with an upload grant can upload mismatched bytes under a target hash path. This removes every download token,
/// checks the 16 MiB cap, and streams the pinned object generation to verify its SHA-256 before calling `record`:
/// where any check fails, `record` is not called. Private files are then read by short-lived signed URLs alone.
/// Leave public assets out of it.
///
/// ```ignore
/// // In the handler the page calls once its upload is done, the signed-in user let in and `uid` theirs:
/// uploads::record_upload(&storage, &uid, &sha256, |meta| async move {
///     let photo = Photo { uid, blob: meta.name, size: meta.size };
///     firestore.create(&format!("photos/{id}"), &photo).await
/// })
/// .await?;
/// ```
// arch: writes blob at bucket:blobs/{uid}/{sha256}
#[allow(dead_code)]
pub async fn record_upload<T, Fut>(
    storage: &Storage,
    uid: &str,
    sha256: &str,
    record: impl FnOnce(ObjectMeta) -> Fut,
) -> Result<T, Error>
where
    Fut: Future<Output = Result<T, Error>>,
{
    // The uid names one segment of the bucket, and nothing above or beside it.
    if uid.is_empty()
        || uid.len() > MAX_UID_BYTES
        || uid == "."
        || uid == ".."
        || uid.chars().any(|c| c == '/' || c.is_control())
    {
        return Err(Error::Said(400, format!("not a user id: {uid:?}")));
    }
    // The page says the hash: it names an upload, and nothing else in the bucket.
    if sha256.len() != 64
        || !sha256
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(Error::Said(400, format!("not a SHA-256 hash: {sha256:?}")));
    }
    let object = format!("blobs/{uid}/{sha256}");
    let meta = storage.remove_download_tokens(&object).await?;
    if meta.size > MAX_UPLOAD_BYTES {
        return Err(Error::Said(
            413,
            format!(
                "upload {object} size {} exceeds {MAX_UPLOAD_BYTES} bytes",
                meta.size
            ),
        ));
    }
    storage.verify_sha256(&object, &meta, sha256).await?;
    record(meta).await
}
