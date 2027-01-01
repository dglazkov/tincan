// arch: layer uploads as owner
//! Content-addressed Cloud Storage accessors for channel file attachments.
//!
//! This is the only module in Tin Can that owns `channel-blob` operations on `crux/store`'s
//! [`Storage`] client. `storage.rules` stays strictly default-deny; the server reads, writes,
//! and prunes blobs through its IAM owner identity (or the Storage emulator in tests).

use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;
use std::time::SystemTime;

use bytes::Bytes;
use serde_json::Value;
use store::{Error, Storage, TokenSource, UploadOptions};

/// Storage object prefix holding content-addressed channel attachment blobs.
pub const CHANNEL_BLOB_PREFIX: &str = "blobs/channels";

/// Hard upper bound on a single uploaded channel attachment (16 MiB).
pub const MAX_UPLOAD_BYTES: usize = 16 * 1024 * 1024;

/// Grace window protecting in-flight uploads during orphan blob pruning (1 hour).
pub const BLOB_PRUNE_GRACE_SECS: u64 = 3600;

/// Default project ID used when talking to a local emulator without explicit project env vars.
const DEFAULT_PROJECT_ID: &str = "tincan-c26f9d";

/// Application-facing storage error so callers outside `src/uploads/` never import `crux/store`.
#[derive(Clone, Debug)]
pub enum UploadError {
    Said(u16, String),
    Unreached(String),
}

impl From<Error> for UploadError {
    fn from(err: Error) -> Self {
        match err {
            Error::Said(status, msg) => Self::Said(status, msg),
            Error::Unreached(msg) => Self::Unreached(msg),
        }
    }
}

impl fmt::Display for UploadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Said(status, msg) => write!(f, "storage returned {status}: {msg}"),
            Self::Unreached(msg) => write!(f, "storage error: {msg}"),
        }
    }
}

impl std::error::Error for UploadError {}

/// Result metadata returned after a content-addressed upload under [`CHANNEL_BLOB_PREFIX`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredBlob {
    pub object: String,
    pub sha256: String,
    pub size: u64,
    pub content_type: String,
    pub created: bool,
}

/// Summary returned by unreferenced blob pruning.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BlobPruneReport {
    pub scanned: usize,
    pub deleted: Vec<String>,
    pub kept_live: usize,
    pub kept_grace: usize,
}

/// Opaque cloneable handle wrapping [`Storage`] so callers outside `src/uploads/` never import
/// `crux/store`.
#[derive(Clone)]
pub struct Uploads {
    storage: Arc<Storage>,
}

impl Uploads {
    /// Opens the Cloud Storage-backed blob store from environment variables.
    pub fn from_env() -> Result<Self, String> {
        Ok(Self {
            storage: Arc::new(open_storage_from_env()?),
        })
    }

    #[cfg(test)]
    pub(crate) fn from_storage(storage: Arc<Storage>) -> Self {
        Self { storage }
    }

    /// Exposes the underlying [`Storage`] handle solely to `src/store.rs` so `sandbox_router`
    /// can serve sandboxed HTML blobs without `src/main.rs` or `src/files.rs` importing `crux/store`.
    pub(crate) fn storage_arc(&self) -> Arc<Storage> {
        self.storage.clone()
    }

    pub async fn upload_channel_blob(
        &self,
        data: &[u8],
        content_type: &str,
    ) -> Result<StoredBlob, UploadError> {
        upload_channel_blob(&self.storage, data, content_type).await
    }

    pub async fn download_channel_blob(&self, sha256: &str) -> Result<Option<Bytes>, UploadError> {
        download_channel_blob(&self.storage, sha256).await
    }

    #[allow(dead_code)]
    pub async fn prune_unreferenced(
        &self,
        live_hashes: &HashSet<String>,
        grace_secs: u64,
    ) -> Result<BlobPruneReport, UploadError> {
        prune_unreferenced(&self.storage, live_hashes, grace_secs).await
    }

    pub async fn prune_unreferenced_at(
        &self,
        live_hashes: &HashSet<String>,
        grace_secs: u64,
        now: SystemTime,
    ) -> Result<BlobPruneReport, UploadError> {
        prune_unreferenced_at(&self.storage, live_hashes, grace_secs, now).await
    }
}

/// Opens an owner-identity [`Storage`] client from `FIREBASE_STORAGE_EMULATOR_HOST` or
/// `FIREBASE_WEBAPP_CONFIG`.
///
/// - Emulator mode (`FIREBASE_STORAGE_EMULATOR_HOST`): uses `Storage::emulator(host, bucket)`.
/// - Production mode (`FIREBASE_WEBAPP_CONFIG`): uses `Storage::google(&storage_bucket, TokenSource::Adc)`.
pub fn open_storage_from_env() -> Result<Storage, String> {
    let emulator = std::env::var("FIREBASE_STORAGE_EMULATOR_HOST").ok();
    let project_env = std::env::var("GOOGLE_CLOUD_PROJECT")
        .ok()
        .or_else(|| std::env::var("GCLOUD_PROJECT").ok());
    let webapp_config = std::env::var("FIREBASE_WEBAPP_CONFIG").ok();
    open_storage_from(
        emulator.as_deref(),
        project_env.as_deref(),
        webapp_config.as_deref(),
    )
}

fn non_empty(val: Option<&str>) -> Option<&str> {
    val.map(str::trim).filter(|s| !s.is_empty())
}

fn open_storage_from(
    emulator_host: Option<&str>,
    project_env: Option<&str>,
    webapp_config: Option<&str>,
) -> Result<Storage, String> {
    let parsed_config: Option<Value> = match non_empty(webapp_config) {
        Some(raw) => Some(
            serde_json::from_str(raw)
                .map_err(|err| format!("FIREBASE_WEBAPP_CONFIG is invalid JSON: {err}"))?,
        ),
        None => None,
    };
    let config_project = parsed_config
        .as_ref()
        .and_then(|v| v.get("projectId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let config_bucket = parsed_config
        .as_ref()
        .and_then(|v| v.get("storageBucket"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(host) = non_empty(emulator_host) {
        let project = non_empty(project_env)
            .or(config_project)
            .unwrap_or(DEFAULT_PROJECT_ID);
        let default_bucket = format!("{project}.appspot.com");
        let bucket = config_bucket.unwrap_or(&default_bucket);
        return Ok(Storage::emulator(host, bucket));
    }

    let Some(storage_bucket) = config_bucket else {
        return Err(
            "missing Cloud Storage configuration: set FIREBASE_STORAGE_EMULATOR_HOST or FIREBASE_WEBAPP_CONFIG (with storageBucket)"
                .to_string(),
        );
    };
    Ok(Storage::google(storage_bucket, TokenSource::Adc))
}

fn is_valid_sha256(sha256: &str) -> bool {
    sha256.len() == 64
        && sha256
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Uploads `data` content-addressed under `blobs/channels/{sha256}` (capped at 16 MiB).
// arch: writes channel-blob at bucket:blobs/channels/{sha256}
pub async fn upload_channel_blob(
    storage: &Storage,
    data: &[u8],
    content_type: &str,
) -> Result<StoredBlob, UploadError> {
    if data.is_empty() {
        return Err(UploadError::Said(400, "uploaded file is empty".to_string()));
    }
    if data.len() > MAX_UPLOAD_BYTES {
        return Err(UploadError::Said(
            413,
            format!("upload size {} exceeds {MAX_UPLOAD_BYTES} bytes", data.len()),
        ));
    }
    let opts = UploadOptions {
        content_type: content_type.to_string(),
        cache_control: Some("private, no-store".to_string()),
        ..Default::default()
    };
    let uploaded = storage
        .upload_content_addressed(CHANNEL_BLOB_PREFIX, data, opts)
        .await?;
    Ok(StoredBlob {
        object: uploaded.object,
        sha256: uploaded.sha256,
        size: uploaded.size,
        content_type: uploaded.content_type,
        created: uploaded.created,
    })
}

/// Downloads raw bytes for `blobs/channels/{sha256}`, returning `Ok(None)` when absent.
// arch: reads channel-blob at bucket:blobs/channels/{sha256}
pub async fn download_channel_blob(
    storage: &Storage,
    sha256: &str,
) -> Result<Option<Bytes>, UploadError> {
    if !is_valid_sha256(sha256) {
        return Err(UploadError::Said(
            400,
            format!("not a SHA-256 hash: {sha256:?}"),
        ));
    }
    let object = format!("{CHANNEL_BLOB_PREFIX}/{sha256}");
    match storage.download(&object).await {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.is_not_found() => Ok(None),
        Err(err) => Err(err.into()),
    }
}

/// Deletes unreferenced blobs under `blobs/channels` older than `grace_secs`.
// arch: writes channel-blob at bucket:blobs/channels/{sha256}
#[allow(dead_code)]
pub async fn prune_unreferenced(
    storage: &Storage,
    live_hashes: &HashSet<String>,
    grace_secs: u64,
) -> Result<BlobPruneReport, UploadError> {
    let report = storage
        .prune_unreferenced(CHANNEL_BLOB_PREFIX, live_hashes, grace_secs)
        .await?;
    Ok(BlobPruneReport {
        scanned: report.scanned,
        deleted: report.deleted,
        kept_live: report.kept_live,
        kept_grace: report.kept_grace,
    })
}

/// Same as [`prune_unreferenced`], evaluated against an explicit `now` timestamp for testing.
// arch: writes channel-blob at bucket:blobs/channels/{sha256}
pub async fn prune_unreferenced_at(
    storage: &Storage,
    live_hashes: &HashSet<String>,
    grace_secs: u64,
    now: SystemTime,
) -> Result<BlobPruneReport, UploadError> {
    let report = storage
        .prune_unreferenced_at(CHANNEL_BLOB_PREFIX, live_hashes, grace_secs, now)
        .await?;
    Ok(BlobPruneReport {
        scanned: report.scanned,
        deleted: report.deleted,
        kept_live: report.kept_live,
        kept_grace: report.kept_grace,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_storage_from_selects_emulator_or_webapp_config() {
        assert!(open_storage_from(None, None, None).is_err());
        assert!(open_storage_from(None, None, Some(r#"{"projectId":"p"}"#)).is_err());
        assert!(open_storage_from(None, None, Some("not-json")).is_err());

        let emu = open_storage_from(Some("127.0.0.1:9199"), Some("tincan-test"), None).unwrap();
        assert_eq!(emu.bucket(), "tincan-test.appspot.com");

        let emu_cfg = open_storage_from(
            Some("127.0.0.1:9199"),
            None,
            Some(r#"{"projectId":"cfg-proj","storageBucket":"cfg-proj-files"}"#),
        )
        .unwrap();
        assert_eq!(emu_cfg.bucket(), "cfg-proj-files");

        let prod = open_storage_from(
            None,
            None,
            Some(r#"{"projectId":"tincan-c26f9d","storageBucket":"tincan-c26f9d-files"}"#),
        )
        .unwrap();
        assert_eq!(prod.bucket(), "tincan-c26f9d-files");
    }
}
