// arch: layer server
//! Single-home store accessors for the server layer, checked by `nerd project arch`.
//!
//! This is the only module in Tin Can that imports or touches `crux/store`'s `Firestore`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use store::{
    new_sandbox_pass_name, Document, Error, Firestore, ForwardedHostTrust, ListOptions,
    Precondition, Query, SandboxConfig, Storage, TokenSource, WriteOp, WriteOptions,
};

use crate::uploads::Uploads;

/// Firestore collection holding shared multi-agent channels.
pub const CHANNELS_COLLECTION: &str = "channels";

/// Firestore subcollection holding cursor-ordered messages under a channel.
pub const MESSAGES_SUBCOLLECTION: &str = "messages";

/// Firestore subcollection holding file attachment metadata under a channel.
pub const FILES_SUBCOLLECTION: &str = "files";

/// Firestore collection holding short-lived `/v/{pass}/*` HTML artifact passes.
pub const PASSES_COLLECTION: &str = "sandbox_passes";

/// Default sandbox Hosting hostname serving untrusted HTML previews.
pub const DEFAULT_SANDBOX_HOST: &str = "tincan-c26f9d-content.web.app";

/// Default Tin Can app origin allowed to frame sandboxed previews.
pub const DEFAULT_APP_ORIGIN: &str = "https://tincan.lab.glazkov.ai";

/// Cloud Run service host that Firebase Hosting `/v/**` rewrites to (verified live on
/// `tincan-00005-2qx`). Never include `tincan.lab.glazkov.ai` so main-origin `/v/{pass}`
/// requests always return `403` even with a spoofed `X-Forwarded-Host`.
pub const DEFAULT_SANDBOX_UPSTREAM_HOST: &str = "tincan-c3tp5b5biq-uc.a.run.app";

/// Default project ID used when talking to a local emulator without explicit project env vars.
const DEFAULT_PROJECT_ID: &str = "tincan-c26f9d";

/// Sliding idle expiry for channels (7 days / 168 hours).
pub const CHANNEL_TTL: Duration = Duration::from_secs(168 * 3600);

/// Clock-skew safety margin subtracted when writing `expiresAt` so Firestore rules
/// (`expiresAt <= request.time + duration.value(168, 'h')`) never reject slight NTP drift.
const CHANNEL_TTL_SKEW_MARGIN: Duration = Duration::from_secs(30);

/// Lifetime for sandboxed HTML preview passes (12 hours).
pub const PASS_TTL: Duration = Duration::from_secs(12 * 3600);

/// Clock-skew safety margin subtracted from pass `expiresAt` so both Firestore rules and
/// `sandbox_router`'s 12-hour TTL check accept slight clock drift.
const PASS_TTL_SKEW_MARGIN: Duration = Duration::from_secs(30);

/// Maximum channel topic length in Unicode scalar values.
pub const MAX_TOPIC_CHARS: usize = 200;

/// Maximum message body length in UTF-8 bytes.
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;

/// Maximum number of messages retained in one channel.
pub const MAX_MESSAGES_PER_CHANNEL: i64 = 2000;

/// Maximum number of files permitted in one channel.
pub const MAX_FILES_PER_CHANNEL: i64 = 100;

/// Maximum sanitized filename length in characters.
pub const MAX_FILENAME_CHARS: usize = 200;

/// Maximum MIME content type length in characters.
pub const MAX_CONTENT_TYPE_CHARS: usize = 128;

/// Maximum file attachment size in bytes (16 MiB).
pub const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// Maximum sender display name length in UTF-16 code units, matching `firestore.rules`
/// (`sender.size() <= 80`) and browser `String.length`.
pub const MAX_SENDER_CHARS: usize = 80;

/// Maximum optional note length on join/leave events in Unicode scalar values.
pub const MAX_PRESENCE_NOTE_CHARS: usize = 500;

/// Maximum number of durable joined-member leases kept in `channels/{channel}.members`.
pub const MAX_CHANNEL_MEMBERS: usize = 50;

/// Maximum number of expired members reaped in a single Firestore transaction.
pub const MAX_REAP_PER_TX: usize = 10;

/// Idle lease duration for joined members with no open wait connection (5 minutes, in ms).
pub const MEMBER_IDLE_TIMEOUT_MS: i64 = 5 * 60 * 1000;

/// Minimum age before a read refreshes an existing joined member's `lastSeenMs` (60 seconds).
pub const MEMBER_STALE_REFRESH_AFTER: Duration = Duration::from_secs(60);

/// Maximum file attachment IDs linked to a single message.
pub const MAX_ATTACHMENTS_PER_MESSAGE: usize = 5;

/// Default upper bound of expired channels (or passes) removed per sweep.
pub const DEFAULT_SWEEP_LIMIT: usize = 50;

/// Maximum number of Firestore pages scanned per sweep so sweeps stay bounded.
const MAX_SWEEP_SCAN_PAGES: usize = 20;

/// Page size used when listing expired documents during a sweep.
const SWEEP_PAGE_SIZE: u32 = 100;

/// Maximum number of message deletions committed in one batch during expired channel cleanup.
const SWEEP_DELETE_BATCH: u32 = 100;

/// Application-facing store error so callers outside `src/store.rs` do not depend on `crux/store`.
#[derive(Clone, Debug)]
pub enum StoreError {
    Said(u16, String),
    Unreached(String),
}

impl From<Error> for StoreError {
    fn from(err: Error) -> Self {
        match err {
            Error::Said(status, msg) => Self::Said(status, msg),
            Error::Unreached(msg) => Self::Unreached(msg),
        }
    }
}

impl From<StoreError> for Error {
    fn from(err: StoreError) -> Self {
        match err {
            StoreError::Said(status, msg) => Self::Said(status, msg),
            StoreError::Unreached(msg) => Self::Unreached(msg),
        }
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Said(status, msg) => write!(f, "store returned {status}: {msg}"),
            Self::Unreached(msg) => write!(f, "store error: {msg}"),
        }
    }
}

impl std::error::Error for StoreError {}

/// Opaque cloneable handle wrapping [`Firestore`] so other modules never reference `crux/store`.
#[derive(Clone)]
pub struct Store {
    firestore: Firestore,
}

impl Store {
    /// Opens the Firestore-backed store from environment variables.
    pub fn from_env() -> Result<Self, String> {
        Ok(Self {
            firestore: open_firestore_from_env()?,
        })
    }

    #[cfg(test)]
    pub(crate) fn from_firestore(firestore: Firestore) -> Self {
        Self { firestore }
    }

    pub async fn create_channel(
        &self,
        topic: &str,
        now: SystemTime,
    ) -> Result<ChannelRecord, StoreError> {
        create_channel(&self.firestore, topic, now).await
    }

    pub async fn get_channel(
        &self,
        channel_id: &str,
    ) -> Result<Option<ChannelRecord>, StoreError> {
        get_channel(&self.firestore, channel_id).await
    }

    pub async fn append_message(
        &self,
        channel_id: &str,
        msg: NewMessage,
        now: SystemTime,
    ) -> Result<AppendOutcome, StoreError> {
        append_message(&self.firestore, channel_id, msg, now).await
    }

    pub async fn list_messages_after(
        &self,
        channel_id: &str,
        after: i64,
        limit: u32,
    ) -> Result<Vec<MessageRecord>, StoreError> {
        list_messages_after(&self.firestore, channel_id, after, limit).await
    }

    pub async fn join_member(
        &self,
        channel_id: &str,
        sender: &str,
        agent: Option<&str>,
        note: &str,
        now: SystemTime,
        active_waiters: &HashSet<String>,
    ) -> Result<JoinOutcome, StoreError> {
        join_member(
            &self.firestore,
            channel_id,
            sender,
            agent,
            note,
            now,
            active_waiters,
        )
        .await
    }

    pub async fn leave_member(
        &self,
        channel_id: &str,
        sender: &str,
        agent: Option<&str>,
        note: &str,
        now: SystemTime,
    ) -> Result<AppendOutcome, StoreError> {
        leave_member(&self.firestore, channel_id, sender, agent, note, now).await
    }

    pub async fn touch_member_if_stale(
        &self,
        channel_id: &str,
        sender: &str,
        agent: Option<&str>,
        now: SystemTime,
        stale_after: Duration,
    ) -> Result<bool, StoreError> {
        touch_member_if_stale(&self.firestore, channel_id, sender, agent, now, stale_after).await
    }

    pub async fn reap_expired_members(
        &self,
        channel_id: &str,
        now: SystemTime,
        active_waiters: &HashSet<String>,
        max_reap: usize,
    ) -> Result<ReapOutcome, StoreError> {
        reap_expired_members(&self.firestore, channel_id, now, active_waiters, max_reap).await
    }

    pub async fn record_file(
        &self,
        channel_id: &str,
        file: NewFile,
        now: SystemTime,
    ) -> Result<RecordFileOutcome, StoreError> {
        record_file(&self.firestore, channel_id, file, now).await
    }

    pub async fn get_file(
        &self,
        channel_id: &str,
        file_id: &str,
    ) -> Result<Option<FileRecord>, StoreError> {
        get_file(&self.firestore, channel_id, file_id).await
    }

    pub async fn get_files_map(
        &self,
        channel_id: &str,
        file_ids: &[String],
    ) -> Result<HashMap<String, FileRecord>, StoreError> {
        get_files_map(&self.firestore, channel_id, file_ids).await
    }

    pub async fn create_sandbox_pass(
        &self,
        sha256: &str,
        file_name: Option<&str>,
        content_type: Option<&str>,
        now: SystemTime,
    ) -> Result<(String, SystemTime), StoreError> {
        let expires_at = pass_expiry_from(now);
        let (pass, _) = create_sandbox_pass_with_meta(
            &self.firestore,
            sha256,
            file_name,
            content_type,
            expires_at,
        )
        .await?;
        Ok((pass, expires_at))
    }

    #[cfg(test)]
    pub async fn list_live_blob_hashes(
        &self,
        now: SystemTime,
    ) -> Result<HashSet<String>, StoreError> {
        list_live_blob_hashes(&self.firestore, now).await
    }

    pub async fn sweep_expired_and_live_blob_hashes(
        &self,
        now: SystemTime,
        limit: usize,
    ) -> Result<SweepOutcome, StoreError> {
        sweep_expired_and_live_blob_hashes(&self.firestore, now, limit).await
    }

    pub fn sandbox_router_from_env(
        &self,
        uploads: &Uploads,
        blob_prefix: &str,
    ) -> Result<(String, server::Router), String> {
        let webapp_config = std::env::var("FIREBASE_WEBAPP_CONFIG").ok();
        let sandbox_host = resolve_sandbox_host(webapp_config.as_deref())?;
        let router = sandbox_router_with_prefix(
            sandbox_host.clone(),
            vec![DEFAULT_APP_ORIGIN.to_string()],
            Arc::new(self.firestore.clone()),
            uploads.storage_arc(),
            blob_prefix,
        );
        Ok((sandbox_host, router))
    }

    #[cfg(test)]
    pub(crate) fn sandbox_router_with_host(
        &self,
        sandbox_host: &str,
        app_origins: Vec<String>,
        uploads: &Uploads,
        blob_prefix: &str,
    ) -> server::Router {
        sandbox_router_with_prefix(
            sandbox_host.to_string(),
            app_origins,
            Arc::new(self.firestore.clone()),
            uploads.storage_arc(),
            blob_prefix,
        )
    }
}

/// Event kind stored on `channels/{channel}/messages/{seq}`.
///
/// Omitted `kind` fields on older documents decode as [`MessageKind::Message`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageKind {
    #[default]
    Message,
    Join,
    Leave,
    Timeout,
}

impl MessageKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Join => "join",
            Self::Leave => "leave",
            Self::Timeout => "timeout",
        }
    }

    pub fn from_str_opt(raw: Option<&str>) -> Result<Self, StoreError> {
        match raw {
            None | Some("message") => Ok(Self::Message),
            Some("join") => Ok(Self::Join),
            Some("leave") => Ok(Self::Leave),
            Some("timeout") => Ok(Self::Timeout),
            Some(other) => Err(StoreError::Unreached(format!(
                "unknown message kind: {other:?}"
            ))),
        }
    }
}

/// Durable joined-member lease stored inside `channels/{channel}.members`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelMember {
    pub sender: String,
    pub agent: Option<String>,
    pub last_seen_ms: i64,
    pub join_cursor: i64,
    pub joined_at_ms: i64,
    pub join_body: String,
}

/// Decoded metadata for one channel document at `channels/{channel}`.
#[derive(Clone, Debug)]
pub struct ChannelRecord {
    pub id: String,
    pub topic: String,
    pub next_cursor: i64,
    pub message_count: i64,
    pub file_count: i64,
    pub expires_at: SystemTime,
    #[allow(dead_code)]
    pub created_at: Option<SystemTime>,
    pub members: BTreeMap<String, ChannelMember>,
}

impl ChannelRecord {
    /// Returns true if at least one member lease has expired and does not hold an active waiter.
    pub fn has_expired_non_waiter(&self, now_ms: i64, active_waiters: &HashSet<String>) -> bool {
        self.members.iter().any(|(key, member)| {
            !active_waiters.contains(key)
                && member.last_seen_ms.saturating_add(MEMBER_IDLE_TIMEOUT_MS) <= now_ms
        })
    }

    /// Returns the earliest expiry timestamp (in ms) among joined members not holding an active waiter.
    pub fn next_non_waiter_expiry_ms(&self, active_waiters: &HashSet<String>) -> Option<i64> {
        self.members
            .iter()
            .filter(|(key, _)| !active_waiters.contains(*key))
            .map(|(_, member)| member.last_seen_ms.saturating_add(MEMBER_IDLE_TIMEOUT_MS))
            .min()
    }

    /// Returns true if `key` exists in `members` and `now_ms - last_seen_ms >= stale_after`.
    pub fn is_member_stale(&self, key: &str, now_ms: i64, stale_after: Duration) -> bool {
        let Some(member) = self.members.get(key) else {
            return false;
        };
        let threshold_ms = i64::try_from(stale_after.as_millis()).unwrap_or(i64::MAX);
        now_ms.saturating_sub(member.last_seen_ms) >= threshold_ms
    }
}

/// Decoded metadata for one file document at `channels/{channel}/files/{file}`.
#[derive(Clone, Debug)]
pub struct FileRecord {
    pub id: String,
    pub sha256: String,
    pub filename: String,
    pub content_type: String,
    pub size: u64,
    #[allow(dead_code)]
    pub sender: String,
    #[allow(dead_code)]
    pub agent: Option<String>,
    #[allow(dead_code)]
    pub created_at: SystemTime,
}

/// Input payload for recording uploaded file metadata inside a Firestore transaction.
#[derive(Clone, Debug)]
pub struct NewFile {
    pub sha256: String,
    pub filename: String,
    pub content_type: String,
    pub size: u64,
    pub sender: String,
    pub agent: Option<String>,
}

/// Outcome of a transactional [`record_file`] attempt.
#[derive(Clone, Debug)]
pub enum RecordFileOutcome {
    Recorded {
        #[allow(dead_code)]
        channel: ChannelRecord,
        file: FileRecord,
    },
    NotFound,
    Expired {
        expires_at: SystemTime,
    },
    TooManyFiles,
}

/// Decoded message document at `channels/{channel}/messages/{seq}`.
#[derive(Clone, Debug)]
pub struct MessageRecord {
    pub cursor: i64,
    pub id: String,
    pub kind: MessageKind,
    pub sender: String,
    pub agent: Option<String>,
    pub body: String,
    pub created_at: SystemTime,
    pub attachment_ids: Vec<String>,
}

/// Input payload for appending a message inside a Firestore transaction.
#[derive(Clone, Debug)]
pub struct NewMessage {
    pub kind: MessageKind,
    pub sender: String,
    pub agent: Option<String>,
    pub body: String,
    pub attachment_ids: Vec<String>,
}

/// Outcome of a transactional [`append_message`] or [`leave_member`] attempt.
#[derive(Clone, Debug)]
pub enum AppendOutcome {
    Appended {
        #[allow(dead_code)]
        channel: ChannelRecord,
        message: MessageRecord,
    },
    NotFound,
    Expired {
        expires_at: SystemTime,
    },
    ChannelFull,
}

/// Outcome of a transactional [`join_member`] attempt.
#[derive(Clone, Debug)]
pub enum JoinOutcome {
    Joined {
        #[allow(dead_code)]
        channel: ChannelRecord,
        message: MessageRecord,
        #[allow(dead_code)]
        timed_out: Vec<MessageRecord>,
    },
    AlreadyJoined {
        #[allow(dead_code)]
        channel: ChannelRecord,
        member: ChannelMember,
        timed_out: Vec<MessageRecord>,
    },
    NotFound,
    Expired {
        expires_at: SystemTime,
    },
    ChannelFull,
}

/// Outcome of a transactional [`reap_expired_members`] call.
#[derive(Clone, Debug)]
pub struct ReapOutcome {
    pub channel: Option<ChannelRecord>,
    pub timed_out: Vec<MessageRecord>,
}

/// Summary of expired records deleted during a sweep.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SweepReport {
    pub channels_deleted: usize,
    pub messages_deleted: usize,
    pub files_deleted: usize,
    pub passes_deleted: usize,
}

/// Result returned by [`sweep_expired_and_live_blob_hashes`]: counts of deleted expired records
/// and every live `sha256` hash gathered in a single pass over `channels` and `sandbox_passes`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SweepOutcome {
    pub report: SweepReport,
    pub live_hashes: HashSet<String>,
}

/// Opens a `server`-identity [`Firestore`] client from `FIRESTORE_EMULATOR_HOST` or
/// `FIREBASE_WEBAPP_CONFIG`.
///
/// - Emulator mode (`FIRESTORE_EMULATOR_HOST`): uses `TokenSource::emulator_user(project, "server", Map::new())`
///   so writes and deletes are checked against `firestore.rules`.
/// - Production mode (`FIREBASE_WEBAPP_CONFIG`): uses `TokenSource::iam_custom_token(api_key, "server", Map::new(), None)`.
pub fn open_firestore_from_env() -> Result<Firestore, String> {
    let emulator = std::env::var("FIRESTORE_EMULATOR_HOST").ok();
    let project_env = std::env::var("GOOGLE_CLOUD_PROJECT")
        .ok()
        .or_else(|| std::env::var("GCLOUD_PROJECT").ok());
    let webapp_config = std::env::var("FIREBASE_WEBAPP_CONFIG").ok();
    open_firestore_from(
        emulator.as_deref(),
        project_env.as_deref(),
        webapp_config.as_deref(),
    )
}

fn non_empty(val: Option<&str>) -> Option<&str> {
    val.map(str::trim).filter(|s| !s.is_empty())
}

fn open_firestore_from(
    emulator_host: Option<&str>,
    project_env: Option<&str>,
    webapp_config: Option<&str>,
) -> Result<Firestore, String> {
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
    let config_api_key = parsed_config
        .as_ref()
        .and_then(|v| v.get("apiKey"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(host) = non_empty(emulator_host) {
        let project = non_empty(project_env)
            .or(config_project)
            .unwrap_or(DEFAULT_PROJECT_ID);
        return Ok(Firestore::emulator(host, project).with_auth(
            TokenSource::emulator_user(project, "server", Map::new()),
        ));
    }

    let (Some(project), Some(api_key)) = (config_project, config_api_key) else {
        return Err(
            "missing Firestore configuration: set FIRESTORE_EMULATOR_HOST or FIREBASE_WEBAPP_CONFIG (with projectId and apiKey)"
                .to_string(),
        );
    };
    Ok(Firestore::google(
        project,
        TokenSource::iam_custom_token(api_key, "server", Map::new(), None),
    ))
}

/// Validates a channel ID matching `^[A-Za-z0-9_-]{22,128}$`.
pub fn is_valid_channel_id(id: &str) -> bool {
    (22..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Validates a structured agent slug matching `^[a-z0-9][a-z0-9_-]{0,31}$`.
pub fn is_valid_agent_slug(slug: &str) -> bool {
    let bytes = slug.as_bytes();
    if bytes.is_empty() || bytes.len() > 32 {
        return false;
    }
    let first_ok = bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit();
    first_ok
        && bytes[1..]
            .iter()
            .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// Validates a file attachment ID matching `^[A-Za-z0-9_-]{1,128}$`.
pub fn is_valid_file_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn is_valid_pass_id(pass: &str) -> bool {
    !pass.is_empty()
        && pass.len() <= 128
        && pass
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn checked_channel_path(channel_id: &str) -> Result<String, StoreError> {
    if !is_valid_channel_id(channel_id) {
        return Err(StoreError::Said(
            404,
            format!("invalid channel id: {channel_id:?}"),
        ));
    }
    Ok(format!("{CHANNELS_COLLECTION}/{channel_id}"))
}

fn checked_message_path(channel_id: &str, cursor: i64) -> Result<String, StoreError> {
    if cursor <= 0 {
        return Err(StoreError::Said(
            400,
            format!("invalid message cursor: {cursor}"),
        ));
    }
    Ok(format!(
        "{}/{MESSAGES_SUBCOLLECTION}/{cursor}",
        checked_channel_path(channel_id)?
    ))
}

fn checked_file_path(channel_id: &str, file_id: &str) -> Result<String, StoreError> {
    if !is_valid_file_id(file_id) {
        return Err(StoreError::Said(
            404,
            format!("invalid file id: {file_id:?}"),
        ));
    }
    Ok(format!(
        "{}/{FILES_SUBCOLLECTION}/{file_id}",
        checked_channel_path(channel_id)?
    ))
}

fn checked_pass_path(pass: &str) -> Result<String, StoreError> {
    if !is_valid_pass_id(pass) {
        return Err(StoreError::Said(
            400,
            format!("invalid sandbox pass id: {pass:?}"),
        ));
    }
    Ok(format!("{PASSES_COLLECTION}/{pass}"))
}

/// Document path for one sandbox pass under [`PASSES_COLLECTION`].
///
/// `pass` must be a single URL-safe document ID matching `[A-Za-z0-9_-]{1,128}` so it cannot
/// traverse into subcollections.
#[allow(dead_code)]
pub fn pass_path(pass: &str) -> String {
    checked_pass_path(pass).expect("pass_path requires a single URL-safe pass ID")
}

fn is_valid_sha256(sha256: &str) -> bool {
    sha256.len() == 64
        && sha256
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Deterministic map key for `(sender, agent)` inside `channels/{channel}.members`.
///
/// Uses length-prefixed SHA-256 so distinct `(sender, agent)` pairs never collide.
pub fn member_key(sender: &str, agent: Option<&str>) -> String {
    let mut hasher = Sha256::new();
    hasher.update((sender.len() as u64).to_be_bytes());
    hasher.update(sender.as_bytes());
    match agent {
        Some(slug) => {
            hasher.update([1u8]);
            hasher.update((slug.len() as u64).to_be_bytes());
            hasher.update(slug.as_bytes());
        }
        None => {
            hasher.update([0u8]);
        }
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(26);
    out.push_str("m_");
    for byte in &digest[..12] {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Converts a [`SystemTime`] to epoch milliseconds (saturating to `0` before epoch).
pub fn system_time_to_ms(at: SystemTime) -> i64 {
    match at.duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_millis()).unwrap_or(i64::MAX),
        Err(_) => 0,
    }
}

/// Converts epoch milliseconds back to [`SystemTime`] (clamping negative values to epoch).
pub fn system_time_from_ms(ms: i64) -> SystemTime {
    if ms <= 0 {
        UNIX_EPOCH
    } else {
        UNIX_EPOCH + Duration::from_millis(ms as u64)
    }
}

fn channel_expiry_from(now: SystemTime) -> SystemTime {
    now + CHANNEL_TTL.saturating_sub(CHANNEL_TTL_SKEW_MARGIN)
}

fn pass_expiry_from(now: SystemTime) -> SystemTime {
    now + PASS_TTL.saturating_sub(PASS_TTL_SKEW_MARGIN)
}

fn resolve_sandbox_host(webapp_config: Option<&str>) -> Result<String, String> {
    if let Some(raw) = non_empty(webapp_config) {
        let parsed: Value = serde_json::from_str(raw)
            .map_err(|err| format!("FIREBASE_WEBAPP_CONFIG is invalid JSON: {err}"))?;
        if let Some(host) = parsed
            .get("sandboxHost")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Ok(host.to_string());
        }
    }
    Ok(DEFAULT_SANDBOX_HOST.to_string())
}

fn decode_file(doc: &Document) -> Result<FileRecord, StoreError> {
    let id = doc.id().to_string();
    let sha256 = doc
        .fields
        .get("sha256")
        .and_then(Value::as_str)
        .filter(|s| is_valid_sha256(s))
        .ok_or_else(|| StoreError::Unreached(format!("file {} missing valid sha256", doc.path)))?
        .to_string();
    let filename = doc
        .fields
        .get("filename")
        .and_then(Value::as_str)
        .unwrap_or("file")
        .to_string();
    let content_type = doc
        .fields
        .get("contentType")
        .and_then(Value::as_str)
        .unwrap_or("application/octet-stream")
        .to_string();
    let size = doc
        .fields
        .get("size")
        .and_then(Value::as_u64)
        .or_else(|| {
            doc.fields
                .get("size")
                .and_then(Value::as_i64)
                .and_then(|n| u64::try_from(n).ok())
        })
        .unwrap_or(0);
    let sender = doc
        .fields
        .get("sender")
        .and_then(Value::as_str)
        .unwrap_or("anonymous")
        .to_string();
    let agent = doc
        .fields
        .get("agent")
        .and_then(Value::as_str)
        .map(String::from);
    let created_at = doc
        .fields
        .get("createdAt")
        .and_then(Value::as_str)
        .and_then(parse_rfc3339_system_time)
        .unwrap_or(UNIX_EPOCH);
    Ok(FileRecord {
        id,
        sha256,
        filename,
        content_type,
        size,
        sender,
        agent,
        created_at,
    })
}

fn encode_member(member: &ChannelMember) -> Value {
    let mut obj = Map::new();
    obj.insert("sender".to_string(), Value::String(member.sender.clone()));
    if let Some(agent) = &member.agent {
        obj.insert("agent".to_string(), Value::String(agent.clone()));
    }
    obj.insert("lastSeenMs".to_string(), json!(member.last_seen_ms));
    obj.insert("joinCursor".to_string(), json!(member.join_cursor));
    obj.insert("joinedAtMs".to_string(), json!(member.joined_at_ms));
    obj.insert(
        "joinBody".to_string(),
        Value::String(member.join_body.clone()),
    );
    Value::Object(obj)
}

fn encode_members_map(members: &BTreeMap<String, ChannelMember>) -> Value {
    let mut map = Map::with_capacity(members.len());
    for (key, member) in members {
        map.insert(key.clone(), encode_member(member));
    }
    Value::Object(map)
}

fn decode_member(val: &Value) -> Option<ChannelMember> {
    let obj = val.as_object()?;
    let sender = obj.get("sender")?.as_str()?.to_string();
    if sender.is_empty() || sender.encode_utf16().count() > MAX_SENDER_CHARS {
        return None;
    }
    let agent = match obj.get("agent") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if is_valid_agent_slug(s) => Some(s.clone()),
        _ => return None,
    };
    let last_seen_ms = obj.get("lastSeenMs")?.as_i64()?;
    let join_cursor = obj.get("joinCursor")?.as_i64()?;
    let joined_at_ms = obj.get("joinedAtMs")?.as_i64()?;
    let join_body = obj
        .get("joinBody")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Some(ChannelMember {
        sender,
        agent,
        last_seen_ms,
        join_cursor,
        joined_at_ms,
        join_body,
    })
}

fn decode_members_map(raw: Option<&Value>) -> BTreeMap<String, ChannelMember> {
    let Some(obj) = raw.and_then(Value::as_object) else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for (key, val) in obj {
        if let Some(member) = decode_member(val) {
            out.insert(key.clone(), member);
        }
    }
    out
}

fn decode_channel(doc: &Document) -> Result<ChannelRecord, StoreError> {
    let id = doc.id().to_string();
    let topic = doc
        .fields
        .get("topic")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let next_cursor = doc
        .fields
        .get("nextCursor")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let message_count = doc
        .fields
        .get("messageCount")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let file_count = doc
        .fields
        .get("fileCount")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let expires_at = doc
        .fields
        .get("expiresAt")
        .and_then(Value::as_str)
        .and_then(parse_rfc3339_system_time)
        .ok_or_else(|| StoreError::Unreached(format!("channel {id} missing valid expiresAt")))?;
    let created_at = doc
        .fields
        .get("createdAt")
        .and_then(Value::as_str)
        .and_then(parse_rfc3339_system_time);
    let members = decode_members_map(doc.fields.get("members"));
    Ok(ChannelRecord {
        id,
        topic,
        next_cursor,
        message_count,
        file_count,
        expires_at,
        created_at,
        members,
    })
}

fn decode_message(doc: &Document) -> Result<MessageRecord, StoreError> {
    let id = doc.id().to_string();
    let cursor = doc
        .fields
        .get("cursor")
        .and_then(Value::as_i64)
        .or_else(|| id.parse::<i64>().ok())
        .ok_or_else(|| StoreError::Unreached(format!("message {} missing cursor", doc.path)))?;
    let kind = match doc.fields.get("kind") {
        None | Some(Value::Null) => MessageKind::Message,
        Some(Value::String(s)) => MessageKind::from_str_opt(Some(s.as_str()))?,
        Some(other) => {
            return Err(StoreError::Unreached(format!(
                "message {} has non-string kind: {other}",
                doc.path
            )));
        }
    };
    let sender = doc
        .fields
        .get("sender")
        .and_then(Value::as_str)
        .unwrap_or("anonymous")
        .to_string();
    let agent = doc
        .fields
        .get("agent")
        .and_then(Value::as_str)
        .map(String::from);
    let body = doc
        .fields
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let created_at = doc
        .fields
        .get("createdAt")
        .and_then(Value::as_str)
        .and_then(parse_rfc3339_system_time)
        .unwrap_or(UNIX_EPOCH);
    let attachment_ids = doc
        .fields
        .get("attachmentIds")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    Ok(MessageRecord {
        cursor,
        id,
        kind,
        sender,
        agent,
        body,
        created_at,
        attachment_ids,
    })
}

/// Creates a new channel with a 128-bit random URL-safe ID and a 168-hour idle expiry.
// arch: writes channel at channels/{channel}
pub async fn create_channel(
    firestore: &Firestore,
    topic: &str,
    now: SystemTime,
) -> Result<ChannelRecord, StoreError> {
    if topic.chars().count() > MAX_TOPIC_CHARS {
        return Err(StoreError::Said(
            400,
            format!("topic exceeds {MAX_TOPIC_CHARS} characters"),
        ));
    }
    let id = new_sandbox_pass_name()?;
    let path = checked_channel_path(&id)?;
    let expires_at = channel_expiry_from(now);
    let mut fields = Map::new();
    fields.insert("topic".to_string(), Value::String(topic.to_string()));
    fields.insert("nextCursor".to_string(), json!(0));
    fields.insert("messageCount".to_string(), json!(0));
    fields.insert("fileCount".to_string(), json!(0));
    let doc = firestore
        .patch_with_timestamps(
            &path,
            fields,
            vec![
                ("expiresAt".to_string(), expires_at),
                ("createdAt".to_string(), now),
            ],
            WriteOptions {
                precondition: Some(Precondition::Exists(false)),
                ..Default::default()
            },
        )
        .await?;
    decode_channel(&doc)
}

/// Reads a channel record from Firestore, returning `Ok(None)` when absent.
// arch: reads channel at channels/{channel}
pub async fn get_channel(
    firestore: &Firestore,
    channel_id: &str,
) -> Result<Option<ChannelRecord>, StoreError> {
    if !is_valid_channel_id(channel_id) {
        return Ok(None);
    }
    let path = checked_channel_path(channel_id)?;
    match firestore.get_raw(&path).await? {
        Some(doc) => Ok(Some(decode_channel(&doc)?)),
        None => Ok(None),
    }
}

/// Appends a message transactionally, incrementing `nextCursor`/`messageCount` and refreshing
/// `expiresAt` to `now + 168h` (minus clock-skew margin).
// arch: writes channel at channels/{channel}
// arch: writes message at channels/{channel}/messages/{seq}
pub async fn append_message(
    firestore: &Firestore,
    channel_id: &str,
    msg: NewMessage,
    now: SystemTime,
) -> Result<AppendOutcome, StoreError> {
    if !is_valid_channel_id(channel_id) {
        return Ok(AppendOutcome::NotFound);
    }
    if msg.body.len() > MAX_MESSAGE_BYTES {
        return Err(StoreError::Said(
            413,
            format!("message body exceeds {MAX_MESSAGE_BYTES} bytes"),
        ));
    }
    if msg.sender.is_empty() || msg.sender.encode_utf16().count() > MAX_SENDER_CHARS {
        return Err(StoreError::Said(
            400,
            format!("sender must be 1..={MAX_SENDER_CHARS} characters"),
        ));
    }
    if let Some(agent) = &msg.agent {
        if !is_valid_agent_slug(agent) {
            return Err(StoreError::Said(
                400,
                format!("invalid agent slug: {agent:?}"),
            ));
        }
    }
    if msg.attachment_ids.len() > MAX_ATTACHMENTS_PER_MESSAGE {
        return Err(StoreError::Said(
            400,
            format!("at most {MAX_ATTACHMENTS_PER_MESSAGE} attachments per message"),
        ));
    }
    for file_id in &msg.attachment_ids {
        if !is_valid_file_id(file_id) {
            return Err(StoreError::Said(
                400,
                format!("invalid attachment id: {file_id:?}"),
            ));
        }
    }

    let channel_path = checked_channel_path(channel_id)?;
    let new_expires_at = channel_expiry_from(now);
    let outcome = firestore
        .run_transaction(12, |tx| {
            let channel_path = channel_path.clone();
            let msg = msg.clone();
            async move {
                let Some(doc) = tx.get_raw(&channel_path).await? else {
                    return Ok(AppendOutcome::NotFound);
                };
                let mut channel = decode_channel(&doc)?;
                if channel.expires_at <= now {
                    return Ok(AppendOutcome::Expired {
                        expires_at: channel.expires_at,
                    });
                }
                if channel.message_count >= MAX_MESSAGES_PER_CHANNEL {
                    return Ok(AppendOutcome::ChannelFull);
                }

                let cursor = channel.next_cursor + 1;
                let next_message_count = channel.message_count + 1;
                let message_path = checked_message_path(channel_id, cursor)?;

                let mut channel_fields = Map::new();
                channel_fields.insert("nextCursor".to_string(), json!(cursor));
                channel_fields.insert("messageCount".to_string(), json!(next_message_count));
                let mut mask = vec![
                    "nextCursor".to_string(),
                    "messageCount".to_string(),
                    "expiresAt".to_string(),
                ];
                let sender_key = member_key(&msg.sender, msg.agent.as_deref());
                if let Some(member) = channel.members.get_mut(&sender_key) {
                    member.last_seen_ms = system_time_to_ms(now);
                    channel_fields.insert("members".to_string(), encode_members_map(&channel.members));
                    mask.push("members".to_string());
                }
                tx.push(WriteOp::SetTimed {
                    path: channel_path,
                    fields: channel_fields,
                    timestamps: vec![("expiresAt".to_string(), new_expires_at)],
                    mask: Some(mask),
                    server_timestamps: Vec::new(),
                    precondition: None,
                });

                let mut msg_fields = Map::new();
                msg_fields.insert("cursor".to_string(), json!(cursor));
                msg_fields.insert("kind".to_string(), Value::String(msg.kind.as_str().to_string()));
                msg_fields.insert("sender".to_string(), Value::String(msg.sender.clone()));
                if let Some(agent) = &msg.agent {
                    msg_fields.insert("agent".to_string(), Value::String(agent.clone()));
                }
                msg_fields.insert("body".to_string(), Value::String(msg.body.clone()));
                if !msg.attachment_ids.is_empty() {
                    msg_fields.insert("attachmentIds".to_string(), json!(msg.attachment_ids));
                }
                tx.push(WriteOp::SetTimed {
                    path: message_path,
                    fields: msg_fields,
                    timestamps: vec![("createdAt".to_string(), now)],
                    mask: None,
                    server_timestamps: Vec::new(),
                    precondition: Some(Precondition::Exists(false)),
                });

                channel.next_cursor = cursor;
                channel.message_count = next_message_count;
                channel.expires_at = new_expires_at;
                let message = MessageRecord {
                    cursor,
                    id: cursor.to_string(),
                    kind: msg.kind,
                    sender: msg.sender,
                    agent: msg.agent,
                    body: msg.body,
                    created_at: now,
                    attachment_ids: msg.attachment_ids,
                };
                Ok(AppendOutcome::Appended { channel, message })
            }
        })
        .await?;
    Ok(outcome)
}

/// Reads messages with `cursor > after` in ascending cursor order.
// arch: reads message at channels/{channel}/messages/{seq}
pub async fn list_messages_after(
    firestore: &Firestore,
    channel_id: &str,
    after: i64,
    limit: u32,
) -> Result<Vec<MessageRecord>, StoreError> {
    let channel_path = checked_channel_path(channel_id)?;
    let query = Query::collection(MESSAGES_SUBCOLLECTION)
        .parent(channel_path)
        .filter("cursor", ">", json!(after))
        .order_by("cursor", false)
        .limit(limit.min(MAX_MESSAGES_PER_CHANNEL as u32));
    let docs = firestore.query_raw(&query).await?;
    docs.iter().map(decode_message).collect()
}

fn validate_presence_identity(
    sender: &str,
    agent: Option<&str>,
    note: &str,
) -> Result<(), StoreError> {
    if sender.is_empty() || sender.encode_utf16().count() > MAX_SENDER_CHARS {
        return Err(StoreError::Said(
            400,
            format!("sender must be 1..={MAX_SENDER_CHARS} characters"),
        ));
    }
    if let Some(slug) = agent {
        if !is_valid_agent_slug(slug) {
            return Err(StoreError::Said(
                400,
                format!("invalid agent slug: {slug:?}"),
            ));
        }
    }
    if note.chars().count() > MAX_PRESENCE_NOTE_CHARS {
        return Err(StoreError::Said(
            413,
            format!("note exceeds {MAX_PRESENCE_NOTE_CHARS} characters"),
        ));
    }
    Ok(())
}

fn collect_expired_keys(
    members: &BTreeMap<String, ChannelMember>,
    now_ms: i64,
    active_waiters: &HashSet<String>,
    max_reap: usize,
) -> Vec<String> {
    let mut candidates: Vec<(i64, String)> = members
        .iter()
        .filter(|(key, member)| {
            !active_waiters.contains(*key)
                && member.last_seen_ms.saturating_add(MEMBER_IDLE_TIMEOUT_MS) <= now_ms
        })
        .map(|(key, member)| (member.last_seen_ms, key.clone()))
        .collect();
    candidates.sort();
    candidates.into_iter().take(max_reap).map(|(_, k)| k).collect()
}

fn evict_oldest_member(
    members: &mut BTreeMap<String, ChannelMember>,
    active_waiters: &HashSet<String>,
) {
    if members.len() < MAX_CHANNEL_MEMBERS {
        return;
    }
    // Prefer evicting the oldest non-waiter so open wait connections stay protected;
    // fall back to the oldest lastSeenMs overall only if all 50 slots hold active waiters.
    let victim = members
        .iter()
        .filter(|(key, _)| !active_waiters.contains(*key))
        .min_by_key(|(key, member)| (member.last_seen_ms, *key))
        .or_else(|| members.iter().min_by_key(|(key, member)| (member.last_seen_ms, *key)))
        .map(|(key, _)| key.clone());
    if let Some(key) = victim {
        members.remove(&key);
    }
}

fn build_event_write(
    channel_id: &str,
    cursor: i64,
    kind: MessageKind,
    sender: String,
    agent: Option<String>,
    body: String,
    now: SystemTime,
) -> Result<(WriteOp, MessageRecord), StoreError> {
    let message_path = checked_message_path(channel_id, cursor)?;
    let mut fields = Map::new();
    fields.insert("cursor".to_string(), json!(cursor));
    fields.insert("kind".to_string(), Value::String(kind.as_str().to_string()));
    fields.insert("sender".to_string(), Value::String(sender.clone()));
    if let Some(ref slug) = agent {
        fields.insert("agent".to_string(), Value::String(slug.clone()));
    }
    fields.insert("body".to_string(), Value::String(body.clone()));
    let op = WriteOp::SetTimed {
        path: message_path,
        fields,
        timestamps: vec![("createdAt".to_string(), now)],
        mask: None,
        server_timestamps: Vec::new(),
        precondition: Some(Precondition::Exists(false)),
    };
    let record = MessageRecord {
        cursor,
        id: cursor.to_string(),
        kind,
        sender,
        agent,
        body,
        created_at: now,
        attachment_ids: Vec::new(),
    };
    Ok((op, record))
}

fn reap_in_memory(
    channel_id: &str,
    channel: &mut ChannelRecord,
    now: SystemTime,
    now_ms: i64,
    active_waiters: &HashSet<String>,
    max_reap: usize,
) -> Result<(Vec<WriteOp>, Vec<MessageRecord>), StoreError> {
    let expired_keys = collect_expired_keys(&channel.members, now_ms, active_waiters, max_reap);
    let mut writes = Vec::new();
    let mut timed_out = Vec::new();
    for key in expired_keys {
        if channel.message_count >= MAX_MESSAGES_PER_CHANNEL {
            break;
        }
        let Some(member) = channel.members.remove(&key) else {
            continue;
        };
        let cursor = channel.next_cursor + 1;
        channel.next_cursor = cursor;
        channel.message_count += 1;
        let (op, record) = build_event_write(
            channel_id,
            cursor,
            MessageKind::Timeout,
            member.sender,
            member.agent,
            String::new(),
            now,
        )?;
        writes.push(op);
        timed_out.push(record);
    }
    Ok((writes, timed_out))
}

/// Joins `(sender, agent)` into `channels/{channel}.members` inside one Firestore transaction:
/// reaps up to [`MAX_REAP_PER_TX`] expired non-waiter members, refreshes and returns
/// [`JoinOutcome::AlreadyJoined`] if already present, or evicts the oldest member at the 50-slot
/// cap, appends a `kind: "join"` event, inserts the member lease, and returns
/// [`JoinOutcome::Joined`].
// arch: writes channel at channels/{channel}
// arch: writes message at channels/{channel}/messages/{seq}
pub async fn join_member(
    firestore: &Firestore,
    channel_id: &str,
    sender: &str,
    agent: Option<&str>,
    note: &str,
    now: SystemTime,
    active_waiters: &HashSet<String>,
) -> Result<JoinOutcome, StoreError> {
    if !is_valid_channel_id(channel_id) {
        return Ok(JoinOutcome::NotFound);
    }
    validate_presence_identity(sender, agent, note)?;

    let channel_path = checked_channel_path(channel_id)?;
    let key = member_key(sender, agent);
    let now_ms = system_time_to_ms(now);
    let new_expires_at = channel_expiry_from(now);
    let sender_owned = sender.to_string();
    let agent_owned = agent.map(String::from);
    let note_owned = note.to_string();

    let outcome = firestore
        .run_transaction(12, |tx| {
            let channel_path = channel_path.clone();
            let key = key.clone();
            let sender = sender_owned.clone();
            let agent = agent_owned.clone();
            let note = note_owned.clone();
            let active_waiters = active_waiters.clone();
            async move {
                let Some(doc) = tx.get_raw(&channel_path).await? else {
                    return Ok(JoinOutcome::NotFound);
                };
                let mut channel = decode_channel(&doc)?;
                if channel.expires_at <= now {
                    return Ok(JoinOutcome::Expired {
                        expires_at: channel.expires_at,
                    });
                }

                let (reap_writes, timed_out) = reap_in_memory(
                    channel_id,
                    &mut channel,
                    now,
                    now_ms,
                    &active_waiters,
                    MAX_REAP_PER_TX,
                )?;

                if let Some(existing) = channel.members.get_mut(&key) {
                    existing.last_seen_ms = now_ms;
                    let member_snapshot = existing.clone();
                    let mut channel_fields = Map::new();
                    let mut mask = vec!["members".to_string(), "expiresAt".to_string()];
                    channel_fields.insert(
                        "members".to_string(),
                        encode_members_map(&channel.members),
                    );
                    if !timed_out.is_empty() {
                        channel_fields.insert("nextCursor".to_string(), json!(channel.next_cursor));
                        channel_fields
                            .insert("messageCount".to_string(), json!(channel.message_count));
                        mask.push("nextCursor".to_string());
                        mask.push("messageCount".to_string());
                    }
                    tx.push(WriteOp::SetTimed {
                        path: channel_path,
                        fields: channel_fields,
                        timestamps: vec![("expiresAt".to_string(), new_expires_at)],
                        mask: Some(mask),
                        server_timestamps: Vec::new(),
                        precondition: None,
                    });
                    for op in reap_writes {
                        tx.push(op);
                    }
                    channel.expires_at = new_expires_at;
                    return Ok(JoinOutcome::AlreadyJoined {
                        channel,
                        member: member_snapshot,
                        timed_out,
                    });
                }

                if channel.message_count >= MAX_MESSAGES_PER_CHANNEL {
                    // Leave the channel untouched so a failed join never drops an expired peer.
                    return Ok(JoinOutcome::ChannelFull);
                }

                evict_oldest_member(&mut channel.members, &active_waiters);
                let cursor = channel.next_cursor + 1;
                channel.next_cursor = cursor;
                channel.message_count += 1;
                let (join_op, message) = build_event_write(
                    channel_id,
                    cursor,
                    MessageKind::Join,
                    sender.clone(),
                    agent.clone(),
                    note.clone(),
                    now,
                )?;
                channel.members.insert(
                    key,
                    ChannelMember {
                        sender,
                        agent,
                        last_seen_ms: now_ms,
                        join_cursor: cursor,
                        joined_at_ms: now_ms,
                        join_body: note,
                    },
                );

                let mut channel_fields = Map::new();
                channel_fields.insert("nextCursor".to_string(), json!(channel.next_cursor));
                channel_fields.insert("messageCount".to_string(), json!(channel.message_count));
                channel_fields.insert(
                    "members".to_string(),
                    encode_members_map(&channel.members),
                );
                tx.push(WriteOp::SetTimed {
                    path: channel_path,
                    fields: channel_fields,
                    timestamps: vec![("expiresAt".to_string(), new_expires_at)],
                    mask: Some(vec![
                        "nextCursor".to_string(),
                        "messageCount".to_string(),
                        "members".to_string(),
                        "expiresAt".to_string(),
                    ]),
                    server_timestamps: Vec::new(),
                    precondition: None,
                });
                for op in reap_writes {
                    tx.push(op);
                }
                tx.push(join_op);

                channel.expires_at = new_expires_at;
                Ok(JoinOutcome::Joined {
                    channel,
                    message,
                    timed_out,
                })
            }
        })
        .await?;
    Ok(outcome)
}

/// Removes `(sender, agent)` from `channels/{channel}.members` if present and always appends a
/// `kind: "leave"` event so explicit sign-offs are recorded even across restarts.
// arch: writes channel at channels/{channel}
// arch: writes message at channels/{channel}/messages/{seq}
pub async fn leave_member(
    firestore: &Firestore,
    channel_id: &str,
    sender: &str,
    agent: Option<&str>,
    note: &str,
    now: SystemTime,
) -> Result<AppendOutcome, StoreError> {
    if !is_valid_channel_id(channel_id) {
        return Ok(AppendOutcome::NotFound);
    }
    validate_presence_identity(sender, agent, note)?;

    let channel_path = checked_channel_path(channel_id)?;
    let key = member_key(sender, agent);
    let new_expires_at = channel_expiry_from(now);
    let sender_owned = sender.to_string();
    let agent_owned = agent.map(String::from);
    let note_owned = note.to_string();

    let outcome = firestore
        .run_transaction(12, |tx| {
            let channel_path = channel_path.clone();
            let key = key.clone();
            let sender = sender_owned.clone();
            let agent = agent_owned.clone();
            let note = note_owned.clone();
            async move {
                let Some(doc) = tx.get_raw(&channel_path).await? else {
                    return Ok(AppendOutcome::NotFound);
                };
                let mut channel = decode_channel(&doc)?;
                if channel.expires_at <= now {
                    return Ok(AppendOutcome::Expired {
                        expires_at: channel.expires_at,
                    });
                }
                if channel.message_count >= MAX_MESSAGES_PER_CHANNEL {
                    return Ok(AppendOutcome::ChannelFull);
                }

                let removed = channel.members.remove(&key).is_some();
                let cursor = channel.next_cursor + 1;
                channel.next_cursor = cursor;
                channel.message_count += 1;
                let (leave_op, message) = build_event_write(
                    channel_id,
                    cursor,
                    MessageKind::Leave,
                    sender,
                    agent,
                    note,
                    now,
                )?;

                let mut channel_fields = Map::new();
                channel_fields.insert("nextCursor".to_string(), json!(channel.next_cursor));
                channel_fields.insert("messageCount".to_string(), json!(channel.message_count));
                let mut mask = vec![
                    "nextCursor".to_string(),
                    "messageCount".to_string(),
                    "expiresAt".to_string(),
                ];
                if removed {
                    channel_fields.insert(
                        "members".to_string(),
                        encode_members_map(&channel.members),
                    );
                    mask.push("members".to_string());
                }
                tx.push(WriteOp::SetTimed {
                    path: channel_path,
                    fields: channel_fields,
                    timestamps: vec![("expiresAt".to_string(), new_expires_at)],
                    mask: Some(mask),
                    server_timestamps: Vec::new(),
                    precondition: None,
                });
                tx.push(leave_op);

                channel.expires_at = new_expires_at;
                Ok(AppendOutcome::Appended { channel, message })
            }
        })
        .await?;
    Ok(outcome)
}

/// Refreshes `members[key].lastSeenMs = now` only when `members[key]` exists and
/// `now - lastSeen >= stale_after`.
// arch: writes channel at channels/{channel}
pub async fn touch_member_if_stale(
    firestore: &Firestore,
    channel_id: &str,
    sender: &str,
    agent: Option<&str>,
    now: SystemTime,
    stale_after: Duration,
) -> Result<bool, StoreError> {
    if !is_valid_channel_id(channel_id) {
        return Ok(false);
    }
    if sender.is_empty() || sender.encode_utf16().count() > MAX_SENDER_CHARS {
        return Ok(false);
    }
    if agent.is_some_and(|slug| !is_valid_agent_slug(slug)) {
        return Ok(false);
    }
    let channel_path = checked_channel_path(channel_id)?;
    let key = member_key(sender, agent);
    let now_ms = system_time_to_ms(now);
    let threshold_ms = i64::try_from(stale_after.as_millis()).unwrap_or(i64::MAX);
    let new_expires_at = channel_expiry_from(now);

    let updated = firestore
        .run_transaction(12, |tx| {
            let channel_path = channel_path.clone();
            let key = key.clone();
            async move {
                let Some(doc) = tx.get_raw(&channel_path).await? else {
                    return Ok(false);
                };
                let mut channel = decode_channel(&doc)?;
                if channel.expires_at <= now {
                    return Ok(false);
                }
                let Some(member) = channel.members.get_mut(&key) else {
                    return Ok(false);
                };
                if now_ms.saturating_sub(member.last_seen_ms) < threshold_ms {
                    return Ok(false);
                }
                member.last_seen_ms = now_ms;
                let mut channel_fields = Map::new();
                channel_fields.insert(
                    "members".to_string(),
                    encode_members_map(&channel.members),
                );
                tx.push(WriteOp::SetTimed {
                    path: channel_path,
                    fields: channel_fields,
                    timestamps: vec![("expiresAt".to_string(), new_expires_at)],
                    mask: Some(vec!["members".to_string(), "expiresAt".to_string()]),
                    server_timestamps: Vec::new(),
                    precondition: None,
                });
                Ok(true)
            }
        })
        .await?;
    Ok(updated)
}

/// Reaps up to `max_reap` (hard-capped at [`MAX_REAP_PER_TX`]) expired non-waiter members in one
/// optimistic transaction, emitting `kind: "timeout"` events with empty bodies and stopping cleanly
/// at [`MAX_MESSAGES_PER_CHANNEL`].
// arch: writes channel at channels/{channel}
// arch: writes message at channels/{channel}/messages/{seq}
pub async fn reap_expired_members(
    firestore: &Firestore,
    channel_id: &str,
    now: SystemTime,
    active_waiters: &HashSet<String>,
    max_reap: usize,
) -> Result<ReapOutcome, StoreError> {
    if !is_valid_channel_id(channel_id) || max_reap == 0 {
        return Ok(ReapOutcome {
            channel: None,
            timed_out: Vec::new(),
        });
    }
    let cap = max_reap.min(MAX_REAP_PER_TX);
    let channel_path = checked_channel_path(channel_id)?;
    let now_ms = system_time_to_ms(now);

    let outcome = firestore
        .run_transaction(12, |tx| {
            let channel_path = channel_path.clone();
            let active_waiters = active_waiters.clone();
            async move {
                let Some(doc) = tx.get_raw(&channel_path).await? else {
                    return Ok(ReapOutcome {
                        channel: None,
                        timed_out: Vec::new(),
                    });
                };
                let mut channel = decode_channel(&doc)?;
                if channel.expires_at <= now {
                    return Ok(ReapOutcome {
                        channel: Some(channel),
                        timed_out: Vec::new(),
                    });
                }

                let (reap_writes, timed_out) =
                    reap_in_memory(channel_id, &mut channel, now, now_ms, &active_waiters, cap)?;
                if timed_out.is_empty() {
                    return Ok(ReapOutcome {
                        channel: Some(channel),
                        timed_out,
                    });
                }

                let mut channel_fields = Map::new();
                channel_fields.insert("nextCursor".to_string(), json!(channel.next_cursor));
                channel_fields.insert("messageCount".to_string(), json!(channel.message_count));
                channel_fields.insert(
                    "members".to_string(),
                    encode_members_map(&channel.members),
                );
                tx.push(WriteOp::SetTimed {
                    path: channel_path,
                    fields: channel_fields,
                    timestamps: Vec::new(),
                    mask: Some(vec![
                        "nextCursor".to_string(),
                        "messageCount".to_string(),
                        "members".to_string(),
                    ]),
                    server_timestamps: Vec::new(),
                    precondition: None,
                });
                for op in reap_writes {
                    tx.push(op);
                }
                Ok(ReapOutcome {
                    channel: Some(channel),
                    timed_out,
                })
            }
        })
        .await?;
    Ok(outcome)
}

/// Records file attachment metadata transactionally, enforcing `fileCount <= 100` and refreshing
/// the channel's `expiresAt` (`now + 168h` minus clock-skew margin).
// arch: writes channel at channels/{channel}
// arch: writes channel-file at channels/{channel}/files/{file}
pub async fn record_file(
    firestore: &Firestore,
    channel_id: &str,
    file: NewFile,
    now: SystemTime,
) -> Result<RecordFileOutcome, StoreError> {
    if !is_valid_channel_id(channel_id) {
        return Ok(RecordFileOutcome::NotFound);
    }
    if !is_valid_sha256(&file.sha256) {
        return Err(StoreError::Said(
            400,
            format!("not a SHA-256 hash: {:?}", file.sha256),
        ));
    }
    if file.filename.is_empty() || file.filename.chars().count() > MAX_FILENAME_CHARS {
        return Err(StoreError::Said(
            400,
            format!("filename must be 1..={MAX_FILENAME_CHARS} characters"),
        ));
    }
    if file.content_type.is_empty() || file.content_type.chars().count() > MAX_CONTENT_TYPE_CHARS {
        return Err(StoreError::Said(
            400,
            format!("contentType must be 1..={MAX_CONTENT_TYPE_CHARS} characters"),
        ));
    }
    if file.size == 0 || file.size > MAX_FILE_BYTES {
        return Err(StoreError::Said(
            413,
            format!("file size must be 1..={MAX_FILE_BYTES} bytes"),
        ));
    }
    if file.sender.is_empty() || file.sender.encode_utf16().count() > MAX_SENDER_CHARS {
        return Err(StoreError::Said(
            400,
            format!("sender must be 1..={MAX_SENDER_CHARS} characters"),
        ));
    }
    if let Some(agent) = &file.agent {
        if !is_valid_agent_slug(agent) {
            return Err(StoreError::Said(
                400,
                format!("invalid agent slug: {agent:?}"),
            ));
        }
    }

    let channel_path = checked_channel_path(channel_id)?;
    let file_id = format!("f_{}", new_sandbox_pass_name()?);
    let file_path = checked_file_path(channel_id, &file_id)?;
    let new_expires_at = channel_expiry_from(now);

    let outcome = firestore
        .run_transaction(12, |tx| {
            let channel_path = channel_path.clone();
            let file_path = file_path.clone();
            let file_id = file_id.clone();
            let file = file.clone();
            async move {
                let Some(doc) = tx.get_raw(&channel_path).await? else {
                    return Ok(RecordFileOutcome::NotFound);
                };
                let mut channel = decode_channel(&doc)?;
                if channel.expires_at <= now {
                    return Ok(RecordFileOutcome::Expired {
                        expires_at: channel.expires_at,
                    });
                }
                if channel.file_count < 0 {
                    return Err(Error::Unreached(format!(
                        "channel {channel_id} has negative fileCount: {}",
                        channel.file_count
                    )));
                }
                if channel.file_count >= MAX_FILES_PER_CHANNEL {
                    return Ok(RecordFileOutcome::TooManyFiles);
                }

                let next_file_count = channel.file_count + 1;
                let mut channel_fields = Map::new();
                channel_fields.insert("fileCount".to_string(), json!(next_file_count));
                let mut mask = vec!["fileCount".to_string(), "expiresAt".to_string()];
                let sender_key = member_key(&file.sender, file.agent.as_deref());
                if let Some(member) = channel.members.get_mut(&sender_key) {
                    member.last_seen_ms = system_time_to_ms(now);
                    channel_fields.insert("members".to_string(), encode_members_map(&channel.members));
                    mask.push("members".to_string());
                }
                tx.push(WriteOp::SetTimed {
                    path: channel_path,
                    fields: channel_fields,
                    timestamps: vec![("expiresAt".to_string(), new_expires_at)],
                    mask: Some(mask),
                    server_timestamps: Vec::new(),
                    precondition: None,
                });

                let mut file_fields = Map::new();
                file_fields.insert("sha256".to_string(), Value::String(file.sha256.clone()));
                file_fields.insert("filename".to_string(), Value::String(file.filename.clone()));
                file_fields.insert(
                    "contentType".to_string(),
                    Value::String(file.content_type.clone()),
                );
                file_fields.insert("size".to_string(), json!(file.size));
                file_fields.insert("sender".to_string(), Value::String(file.sender.clone()));
                if let Some(agent) = &file.agent {
                    file_fields.insert("agent".to_string(), Value::String(agent.clone()));
                }
                tx.push(WriteOp::SetTimed {
                    path: file_path,
                    fields: file_fields,
                    timestamps: vec![("createdAt".to_string(), now)],
                    mask: None,
                    server_timestamps: Vec::new(),
                    precondition: Some(Precondition::Exists(false)),
                });

                channel.file_count = next_file_count;
                channel.expires_at = new_expires_at;
                let record = FileRecord {
                    id: file_id,
                    sha256: file.sha256,
                    filename: file.filename,
                    content_type: file.content_type,
                    size: file.size,
                    sender: file.sender,
                    agent: file.agent,
                    created_at: now,
                };
                Ok(RecordFileOutcome::Recorded {
                    channel,
                    file: record,
                })
            }
        })
        .await?;
    Ok(outcome)
}

/// Reads one channel file metadata document, returning `Ok(None)` when absent.
// arch: reads channel-file at channels/{channel}/files/{file}
pub async fn get_file(
    firestore: &Firestore,
    channel_id: &str,
    file_id: &str,
) -> Result<Option<FileRecord>, StoreError> {
    if !is_valid_channel_id(channel_id) || !is_valid_file_id(file_id) {
        return Ok(None);
    }
    let path = checked_file_path(channel_id, file_id)?;
    match firestore.get_raw(&path).await? {
        Some(doc) => Ok(Some(decode_file(&doc)?)),
        None => Ok(None),
    }
}

/// Resolves a deduplicated set of attachment file IDs for a channel into a lookup map.
// arch: reads channel-file at channels/{channel}/files/{file}
pub async fn get_files_map(
    firestore: &Firestore,
    channel_id: &str,
    file_ids: &[String],
) -> Result<HashMap<String, FileRecord>, StoreError> {
    let mut map = HashMap::new();
    let mut seen = HashSet::new();
    for file_id in file_ids {
        if !seen.insert(file_id.as_str()) {
            continue;
        }
        if let Some(record) = get_file(firestore, channel_id, file_id).await? {
            map.insert(file_id.clone(), record);
        }
    }
    Ok(map)
}

/// Sweeps expired channels (with their messages and file records) and expired sandbox passes
/// using `now` while collecting every live `sha256` hash referenced by remaining
/// `channels/{channel}/files/*` documents and unexpired `sandbox_passes/*` documents in a single
/// scan of each collection.
///
/// Removes at most `limit` channels and `limit` passes per call. Expired channels beyond `limit`
/// remain in Firestore, so their `files` subcollections are still scanned for live hashes. Fails
/// loudly rather than returning a partial hash set if pagination loops unexpectedly so orphan
/// pruning never deletes live blobs.
pub async fn sweep_expired_and_live_blob_hashes(
    firestore: &Firestore,
    now: SystemTime,
    limit: usize,
) -> Result<SweepOutcome, StoreError> {
    let cap = limit.max(1);
    let mut live_hashes = HashSet::new();
    let expired_channels =
        scan_channels_for_sweep(firestore, now, Some(cap), true, &mut live_hashes).await?;
    let expired_passes =
        scan_passes_for_sweep(firestore, now, Some(cap), true, &mut live_hashes).await?;
    let (channels_deleted, messages_deleted, files_deleted) =
        delete_expired_channels(firestore, &expired_channels).await?;
    let passes_deleted = delete_expired_passes(firestore, &expired_passes).await?;
    Ok(SweepOutcome {
        report: SweepReport {
            channels_deleted,
            messages_deleted,
            files_deleted,
            passes_deleted,
        },
        live_hashes,
    })
}

/// Sweeps expired channels (with their messages and file records) and expired sandbox passes
/// using `now`, removing at most `limit` channels and `limit` passes per call.
#[cfg(test)]
pub async fn sweep_expired(
    firestore: &Firestore,
    now: SystemTime,
    limit: usize,
) -> Result<SweepReport, StoreError> {
    let cap = limit.max(1);
    let mut unused = HashSet::new();
    let expired_channels =
        scan_channels_for_sweep(firestore, now, Some(cap), false, &mut unused).await?;
    let expired_passes =
        scan_passes_for_sweep(firestore, now, Some(cap), false, &mut unused).await?;
    let (channels_deleted, messages_deleted, files_deleted) =
        delete_expired_channels(firestore, &expired_channels).await?;
    let passes_deleted = delete_expired_passes(firestore, &expired_passes).await?;
    Ok(SweepReport {
        channels_deleted,
        messages_deleted,
        files_deleted,
        passes_deleted,
    })
}

// arch: reads channel at channels/{channel}
async fn scan_channels_for_sweep(
    firestore: &Firestore,
    now: SystemTime,
    sweep_limit: Option<usize>,
    collect_live: bool,
    live: &mut HashSet<String>,
) -> Result<Vec<String>, StoreError> {
    let mut expired_ids = Vec::new();
    let mut expired_seen = HashSet::new();
    let mut page_token: Option<String> = None;
    let mut seen_ch_tokens = HashSet::new();
    let mut pages_scanned = 0usize;
    let mask = if collect_live {
        vec!["expiresAt".to_string(), "fileCount".to_string()]
    } else {
        vec!["expiresAt".to_string()]
    };

    loop {
        if !collect_live && pages_scanned >= MAX_SWEEP_SCAN_PAGES {
            break;
        }
        let page = firestore
            .list_raw(
                CHANNELS_COLLECTION,
                ListOptions {
                    page_size: Some(SWEEP_PAGE_SIZE),
                    page_token: page_token.clone(),
                    order_by: None,
                    mask: Some(mask.clone()),
                },
            )
            .await?;
        let scan_expiry = sweep_limit.is_some() && pages_scanned < MAX_SWEEP_SCAN_PAGES;
        pages_scanned += 1;

        for ch_doc in page.docs {
            let mut scheduled_delete = expired_seen.contains(ch_doc.id());
            if let Some(limit) = sweep_limit {
                if !scheduled_delete && scan_expiry && expired_ids.len() < limit {
                    let expires_at = ch_doc
                        .fields
                        .get("expiresAt")
                        .and_then(Value::as_str)
                        .and_then(parse_rfc3339_system_time);
                    match expires_at {
                        Some(exp) if exp <= now => {
                            let id = ch_doc.id().to_string();
                            expired_seen.insert(id.clone());
                            expired_ids.push(id);
                            scheduled_delete = true;
                        }
                        Some(_) => {}
                        None => {
                            telemetry::error(&StoreError::Unreached(format!(
                                "sweep skipped channel {} with missing or invalid expiresAt",
                                ch_doc.id()
                            )));
                        }
                    }
                }
            }

            if collect_live && !scheduled_delete && !is_proven_empty_channel(&ch_doc) {
                collect_channel_file_hashes(firestore, ch_doc.id(), live).await?;
            }
        }

        if !collect_live && sweep_limit.is_some_and(|limit| expired_ids.len() >= limit) {
            break;
        }
        match page.next_page_token {
            Some(next) if seen_ch_tokens.insert(next.clone()) => {
                page_token = Some(next);
            }
            Some(_) if collect_live => {
                return Err(StoreError::Unreached(
                    "repeated pagination token while scanning channels".to_string(),
                ));
            }
            Some(_) => break,
            None => break,
        }
    }

    Ok(expired_ids)
}

// arch: writes channel at channels/{channel}
async fn delete_expired_channels(
    firestore: &Firestore,
    expired_ids: &[String],
) -> Result<(usize, usize, usize), StoreError> {
    let mut channels_deleted = 0usize;
    let mut messages_deleted = 0usize;
    let mut files_deleted = 0usize;
    for id in expired_ids {
        messages_deleted += delete_channel_messages(firestore, id).await?;
        files_deleted += delete_channel_files(firestore, id).await?;
        let path = format!("{CHANNELS_COLLECTION}/{id}");
        match firestore.delete(&path, None).await {
            Ok(()) => channels_deleted += 1,
            Err(err) if err.is_not_found() => {}
            Err(err) => return Err(err.into()),
        }
    }
    Ok((channels_deleted, messages_deleted, files_deleted))
}

// arch: reads message at channels/{channel}/messages/{seq}
// arch: writes message at channels/{channel}/messages/{seq}
async fn delete_channel_messages(
    firestore: &Firestore,
    channel_id: &str,
) -> Result<usize, StoreError> {
    let collection = format!("{CHANNELS_COLLECTION}/{channel_id}/{MESSAGES_SUBCOLLECTION}");
    let mut total = 0usize;
    loop {
        let page = firestore
            .list_raw(
                &collection,
                ListOptions {
                    page_size: Some(SWEEP_DELETE_BATCH),
                    page_token: None,
                    order_by: None,
                    mask: Some(vec!["cursor".to_string()]),
                },
            )
            .await?;
        if page.docs.is_empty() {
            break;
        }
        let writes: Vec<WriteOp> = page
            .docs
            .iter()
            .map(|doc| WriteOp::Delete {
                path: doc.path.clone(),
                precondition: None,
            })
            .collect();
        let batch_len = writes.len();
        firestore.commit(writes).await?;
        total += batch_len;
        if page.next_page_token.is_none() && (batch_len as u32) < SWEEP_DELETE_BATCH {
            break;
        }
    }
    Ok(total)
}

// arch: reads channel-file at channels/{channel}/files/{file}
// arch: writes channel-file at channels/{channel}/files/{file}
async fn delete_channel_files(
    firestore: &Firestore,
    channel_id: &str,
) -> Result<usize, StoreError> {
    let collection = format!("{CHANNELS_COLLECTION}/{channel_id}/{FILES_SUBCOLLECTION}");
    let mut total = 0usize;
    loop {
        let page = firestore
            .list_raw(
                &collection,
                ListOptions {
                    page_size: Some(SWEEP_DELETE_BATCH),
                    page_token: None,
                    order_by: None,
                    mask: Some(vec!["sha256".to_string()]),
                },
            )
            .await?;
        if page.docs.is_empty() {
            break;
        }
        let writes: Vec<WriteOp> = page
            .docs
            .iter()
            .map(|doc| WriteOp::Delete {
                path: doc.path.clone(),
                precondition: None,
            })
            .collect();
        let batch_len = writes.len();
        firestore.commit(writes).await?;
        total += batch_len;
        if page.next_page_token.is_none() && (batch_len as u32) < SWEEP_DELETE_BATCH {
            break;
        }
    }
    Ok(total)
}

/// Returns true only when a channel document explicitly records an integer `fileCount` of `0`.
/// Missing, null, non-integer, negative, or positive counts all return `false` so cleanup
/// scans the room's `files` subcollection rather than risking a missed live blob reference.
fn is_proven_empty_channel(doc: &Document) -> bool {
    matches!(doc.fields.get("fileCount").and_then(Value::as_i64), Some(0))
}

// arch: reads channel-file at channels/{channel}/files/{file}
async fn collect_channel_file_hashes(
    firestore: &Firestore,
    channel_id: &str,
    live: &mut HashSet<String>,
) -> Result<(), StoreError> {
    let files_col = format!("{CHANNELS_COLLECTION}/{channel_id}/{FILES_SUBCOLLECTION}");
    let mut file_token: Option<String> = None;
    let mut seen_file_tokens = HashSet::new();
    loop {
        let file_page = firestore
            .list_raw(
                &files_col,
                ListOptions {
                    page_size: Some(SWEEP_PAGE_SIZE),
                    page_token: file_token.clone(),
                    order_by: None,
                    mask: Some(vec!["sha256".to_string()]),
                },
            )
            .await?;
        for file_doc in file_page.docs {
            if let Some(sha) = file_doc
                .fields
                .get("sha256")
                .and_then(Value::as_str)
                .filter(|s| is_valid_sha256(s))
            {
                live.insert(sha.to_string());
            }
        }
        match file_page.next_page_token {
            Some(next) if seen_file_tokens.insert(next.clone()) => {
                file_token = Some(next);
            }
            Some(_) => {
                return Err(StoreError::Unreached(format!(
                    "repeated pagination token while scanning {files_col}"
                )));
            }
            None => break,
        }
    }
    Ok(())
}

/// Lists every live `sha256` hash referenced by either any remaining `channels/{channel}/files/*`
/// document OR any unexpired `sandbox_passes/*` document. Skips the `files` subcollection list
/// only for channels explicitly proven empty (`fileCount == 0`); fails loudly rather than
/// returning a partial set if pagination loops unexpectedly so orphan pruning never deletes live
/// blobs.
#[cfg(test)]
pub async fn list_live_blob_hashes(
    firestore: &Firestore,
    now: SystemTime,
) -> Result<HashSet<String>, StoreError> {
    let mut live = HashSet::new();
    let _ = scan_channels_for_sweep(firestore, now, None, true, &mut live).await?;
    let _ = scan_passes_for_sweep(firestore, now, None, true, &mut live).await?;
    Ok(live)
}

// arch: reads sandbox-pass at sandbox_passes/{pass}
async fn scan_passes_for_sweep(
    firestore: &Firestore,
    now: SystemTime,
    sweep_limit: Option<usize>,
    collect_live: bool,
    live: &mut HashSet<String>,
) -> Result<Vec<String>, StoreError> {
    let mut expired_ids = Vec::new();
    let mut expired_seen = HashSet::new();
    let mut page_token: Option<String> = None;
    let mut seen_pass_tokens = HashSet::new();
    let mut pages_scanned = 0usize;
    let mask = if collect_live {
        vec!["sha256".to_string(), "expiresAt".to_string()]
    } else {
        vec!["expiresAt".to_string()]
    };

    loop {
        if !collect_live && pages_scanned >= MAX_SWEEP_SCAN_PAGES {
            break;
        }
        let page = firestore
            .list_raw(
                PASSES_COLLECTION,
                ListOptions {
                    page_size: Some(SWEEP_PAGE_SIZE),
                    page_token: page_token.clone(),
                    order_by: None,
                    mask: Some(mask.clone()),
                },
            )
            .await?;
        let scan_expiry = sweep_limit.is_some() && pages_scanned < MAX_SWEEP_SCAN_PAGES;
        pages_scanned += 1;

        for doc in page.docs {
            let expires_at = doc
                .fields
                .get("expiresAt")
                .and_then(Value::as_str)
                .and_then(parse_rfc3339_system_time);
            let expired = expires_at.is_some_and(|exp| exp <= now);

            if let Some(limit) = sweep_limit {
                if !expired_seen.contains(doc.id()) && scan_expiry && expired_ids.len() < limit {
                    match expires_at {
                        Some(exp) if exp <= now => {
                            let id = doc.id().to_string();
                            expired_seen.insert(id.clone());
                            expired_ids.push(id);
                        }
                        Some(_) => {}
                        None => {
                            telemetry::error(&StoreError::Unreached(format!(
                                "sweep skipped sandbox pass {} with missing or invalid expiresAt",
                                doc.id()
                            )));
                        }
                    }
                }
            }

            if collect_live && !expired {
                if let Some(sha) = doc
                    .fields
                    .get("sha256")
                    .and_then(Value::as_str)
                    .filter(|s| is_valid_sha256(s))
                {
                    live.insert(sha.to_string());
                }
            }
        }

        if !collect_live && sweep_limit.is_some_and(|limit| expired_ids.len() >= limit) {
            break;
        }
        match page.next_page_token {
            Some(next) if seen_pass_tokens.insert(next.clone()) => {
                page_token = Some(next);
            }
            Some(_) if collect_live => {
                return Err(StoreError::Unreached(
                    "repeated pagination token while scanning sandbox_passes".to_string(),
                ));
            }
            Some(_) => break,
            None => break,
        }
    }

    Ok(expired_ids)
}

// arch: writes sandbox-pass at sandbox_passes/{pass}
async fn delete_expired_passes(
    firestore: &Firestore,
    expired_ids: &[String],
) -> Result<usize, StoreError> {
    let mut deleted = 0usize;
    for id in expired_ids {
        let path = format!("{PASSES_COLLECTION}/{id}");
        match firestore.delete(&path, None).await {
            Ok(()) => deleted += 1,
            Err(err) if err.is_not_found() => {}
            Err(err) => return Err(err.into()),
        }
    }
    Ok(deleted)
}

/// Reads a sandbox pass document from Firestore.
// arch: reads sandbox-pass at sandbox_passes/{pass}
#[allow(dead_code)]
pub async fn get_sandbox_pass(
    firestore: &Firestore,
    pass: &str,
) -> Result<Option<Document>, StoreError> {
    let path = checked_pass_path(pass)?;
    Ok(firestore.get_raw(&path).await?)
}

/// Creates a short-lived sandbox pass document in Firestore, its `expiresAt` a timestamp, and
/// returns its name with it. Optional `file_name` and `content_type` are persisted for
/// `store::sandbox_router`.
///
/// The name is the only key to the pass's page at `/v/{pass}`: it is made here from 128 bits of system randomness,
/// and never taken from the caller.
///
/// `firestore.rules` holds it to 12 hours where `firestore` is signed in as the custom user `server`. A service
/// account skips the rules; `sandbox_router` refuses a pass of more than 12 hours whoever wrote it.
// arch: writes sandbox-pass at sandbox_passes/{pass}
pub async fn create_sandbox_pass_with_meta(
    firestore: &Firestore,
    sha256: &str,
    file_name: Option<&str>,
    content_type: Option<&str>,
    expires_at: SystemTime,
) -> Result<(String, Document), StoreError> {
    if !is_valid_sha256(sha256) {
        return Err(StoreError::Said(
            400,
            format!("not a SHA-256 hash: {sha256:?}"),
        ));
    }
    let pass = new_sandbox_pass_name()?;
    let path = checked_pass_path(&pass)?;
    let mut fields = Map::new();
    fields.insert("sha256".to_string(), Value::String(sha256.to_string()));
    if let Some(name) = file_name {
        if name.is_empty() || name.chars().count() > MAX_FILENAME_CHARS {
            return Err(StoreError::Said(
                400,
                format!("fileName must be 1..={MAX_FILENAME_CHARS} characters"),
            ));
        }
        fields.insert("fileName".to_string(), Value::String(name.to_string()));
    }
    if let Some(ct) = content_type {
        if ct.is_empty() || ct.chars().count() > MAX_CONTENT_TYPE_CHARS {
            return Err(StoreError::Said(
                400,
                format!("contentType must be 1..={MAX_CONTENT_TYPE_CHARS} characters"),
            ));
        }
        fields.insert("contentType".to_string(), Value::String(ct.to_string()));
    }
    let doc = firestore
        .patch_with_timestamps(
            &path,
            fields,
            vec![("expiresAt".to_string(), expires_at)],
            WriteOptions {
                precondition: Some(Precondition::Exists(false)),
                server_timestamps: vec!["createdAt".to_string()],
                ..Default::default()
            },
        )
        .await?;
    Ok((pass, doc))
}

/// Builds the `Host`-verified `/v/{pass}/{*file}` router using env config (`FIREBASE_WEBAPP_CONFIG`
/// `sandboxHost`, defaulting to `tincan-c26f9d-content.web.app`) and the given blob prefix.
#[allow(dead_code)]
pub fn sandbox_router_from_env(
    firestore: Arc<Firestore>,
    storage: Arc<Storage>,
    blob_prefix: &str,
) -> Result<server::Router, String> {
    let webapp_config = std::env::var("FIREBASE_WEBAPP_CONFIG").ok();
    let sandbox_host = resolve_sandbox_host(webapp_config.as_deref())?;
    Ok(sandbox_router_with_prefix(
        sandbox_host,
        vec![DEFAULT_APP_ORIGIN.to_string()],
        firestore,
        storage,
        blob_prefix,
    ))
}

fn sandbox_router_with_prefix(
    sandbox_host: String,
    app_origins: Vec<String>,
    firestore: Arc<Firestore>,
    storage: Arc<Storage>,
    blob_prefix: &str,
) -> server::Router {
    let mut cfg = SandboxConfig::new(sandbox_host, app_origins, firestore, storage)
        .with_forwarded_host_trust(ForwardedHostTrust::TrustedUpstreamHosts(vec![
            DEFAULT_SANDBOX_UPSTREAM_HOST.to_string(),
        ]));
    cfg.blob_prefix = blob_prefix.to_string();
    store::sandbox_router(cfg)
}

/// Builds the `Host`-verified `/v/{pass}/{*file}` router for untrusted HTML artifacts.
#[allow(dead_code)]
pub fn sandbox_router(
    sandbox_host: impl Into<String>,
    app_origins: Vec<String>,
    firestore: Arc<Firestore>,
    storage: Arc<Storage>,
) -> server::Router {
    store::sandbox_router(SandboxConfig::new(
        sandbox_host,
        app_origins,
        firestore,
        storage,
    ))
}

/// Formats a [`SystemTime`] as an RFC 3339 UTC timestamp string (whole seconds when subseconds are zero).
pub fn rfc3339_from_system_time(at: SystemTime) -> String {
    let since = at.duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
    let secs = since.as_secs();
    let (days, rest) = ((secs / 86_400) as i64, secs % 86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let hh = rest / 3_600;
    let mm = (rest % 3_600) / 60;
    let ss = rest % 60;
    format!("{year:04}-{month:02}-{day:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

/// Parses an RFC 3339 UTC timestamp (`YYYY-MM-DDTHH:MM:SS[.frac]Z` or `+00:00`) into [`SystemTime`].
pub fn parse_rfc3339_system_time(raw: &str) -> Option<SystemTime> {
    let s = raw.trim();
    let base = s
        .strip_suffix('Z')
        .or_else(|| s.strip_suffix('z'))
        .or_else(|| s.strip_suffix("+00:00"))
        .or_else(|| s.strip_suffix("-00:00"))?;
    let (date_part, time_part) = base.split_once('T')?;
    let (time_main, nanos) = match time_part.split_once('.') {
        Some((main, frac)) => {
            if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let mut n = 0u32;
            let mut place = 100_000_000u32;
            for b in frac.bytes().take(9) {
                n += u32::from(b - b'0') * place;
                place /= 10;
            }
            (main, n)
        }
        None => (time_part, 0),
    };
    let mut d = date_part.split('-');
    let year = parse_digits(d.next()?, 4)?;
    let month = parse_digits(d.next()?, 2)?;
    let day = parse_digits(d.next()?, 2)?;
    if d.next().is_some() {
        return None;
    }
    let mut t = time_main.split(':');
    let hh = parse_digits(t.next()?, 2)?;
    let mm = parse_digits(t.next()?, 2)?;
    let ss = parse_digits(t.next()?, 2)?;
    if t.next().is_some() {
        return None;
    }
    let is_leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap => 29,
        2 => 28,
        _ => return None,
    };
    if !(1970..=9999).contains(&year)
        || !(1..=max_day).contains(&day)
        || !(0..=23).contains(&hh)
        || !(0..=59).contains(&mm)
        || !(0..=60).contains(&ss)
    {
        return None;
    }
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era.checked_mul(146_097)?.checked_add(doe)? - 719_468;
    let secs = (days as u64) * 86_400 + (hh as u64) * 3_600 + (mm as u64) * 60 + (ss as u64);
    Some(UNIX_EPOCH + Duration::new(secs, nanos))
}

fn parse_digits(s: &str, len: usize) -> Option<i64> {
    (s.len() == len && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    pub fn owner_firestore(host: &str, project: &str) -> Firestore {
        Firestore::emulator(host, project)
    }

    pub fn server_firestore(host: &str, project: &str) -> Firestore {
        Firestore::emulator(host, project)
            .with_auth(TokenSource::emulator_user(project, "server", Map::new()))
    }

    /// Seeds a channel directly using an owner client (for tests simulating past expiry).
    pub async fn seed_channel_with_expiry(
        owner: &Firestore,
        channel_id: &str,
        topic: &str,
        expires_at: SystemTime,
    ) {
        let mut fields = Map::new();
        fields.insert("topic".to_string(), Value::String(topic.to_string()));
        fields.insert("nextCursor".to_string(), json!(0));
        fields.insert("messageCount".to_string(), json!(0));
        fields.insert("fileCount".to_string(), json!(0));
        owner
            .patch_with_timestamps(
                &format!("{CHANNELS_COLLECTION}/{channel_id}"),
                fields,
                vec![("expiresAt".to_string(), expires_at)],
                WriteOptions::default(),
            )
            .await
            .expect("seed channel");
    }

    /// Seeds a message directly using an owner client (for tests simulating past expiry).
    pub async fn seed_message(
        owner: &Firestore,
        channel_id: &str,
        cursor: i64,
        sender: &str,
        agent: Option<&str>,
        body: &str,
        created_at: SystemTime,
    ) {
        let mut fields = Map::new();
        fields.insert("cursor".to_string(), json!(cursor));
        fields.insert("sender".to_string(), Value::String(sender.to_string()));
        if let Some(agent) = agent {
            fields.insert("agent".to_string(), Value::String(agent.to_string()));
        }
        fields.insert("body".to_string(), Value::String(body.to_string()));
        owner
            .patch_with_timestamps(
                &format!("{CHANNELS_COLLECTION}/{channel_id}/{MESSAGES_SUBCOLLECTION}/{cursor}"),
                fields,
                vec![("createdAt".to_string(), created_at)],
                WriteOptions::default(),
            )
            .await
            .expect("seed message");
    }

    /// Seeds a file metadata document directly using an owner client (for tests simulating past expiry).
    pub async fn seed_file(
        owner: &Firestore,
        channel_id: &str,
        file_id: &str,
        sha256: &str,
        filename: &str,
        content_type: &str,
        size: u64,
        created_at: SystemTime,
    ) {
        let mut fields = Map::new();
        fields.insert("sha256".to_string(), Value::String(sha256.to_string()));
        fields.insert("filename".to_string(), Value::String(filename.to_string()));
        fields.insert(
            "contentType".to_string(),
            Value::String(content_type.to_string()),
        );
        fields.insert("size".to_string(), json!(size));
        fields.insert("sender".to_string(), Value::String("Codex".to_string()));
        fields.insert("agent".to_string(), Value::String("codex".to_string()));
        owner
            .patch_with_timestamps(
                &format!("{CHANNELS_COLLECTION}/{channel_id}/{FILES_SUBCOLLECTION}/{file_id}"),
                fields,
                vec![("createdAt".to_string(), created_at)],
                WriteOptions::default(),
            )
            .await
            .expect("seed file");
    }

    /// Seeds a sandbox pass directly using an owner client (for expired-pass sweep tests).
    pub async fn seed_pass_with_expiry(
        owner: &Firestore,
        pass_id: &str,
        sha256: &str,
        expires_at: SystemTime,
    ) {
        let mut fields = Map::new();
        fields.insert("sha256".to_string(), Value::String(sha256.to_string()));
        owner
            .patch_with_timestamps(
                &format!("{PASSES_COLLECTION}/{pass_id}"),
                fields,
                vec![("expiresAt".to_string(), expires_at)],
                WriteOptions::default(),
            )
            .await
            .expect("seed pass");
    }

    pub fn owner_storage(host: &str, project: &str) -> Arc<Storage> {
        Arc::new(Storage::emulator(host, format!("{project}.appspot.com")))
    }

    /// Updates a channel's `fileCount` directly using an owner client (for 100-file cap tests).
    pub async fn set_channel_file_count(owner: &Firestore, channel_id: &str, count: i64) {
        let mut fields = Map::new();
        fields.insert("fileCount".to_string(), json!(count));
        owner
            .patch_with_timestamps(
                &format!("{CHANNELS_COLLECTION}/{channel_id}"),
                fields,
                Vec::new(),
                WriteOptions {
                    mask: Some(vec!["fileCount".to_string()]),
                    ..Default::default()
                },
            )
            .await
            .expect("set channel fileCount");
    }

    /// Updates a channel's `messageCount` directly using an owner client (for cap tests).
    pub async fn set_channel_message_count(owner: &Firestore, channel_id: &str, count: i64) {
        let mut fields = Map::new();
        fields.insert("messageCount".to_string(), json!(count));
        owner
            .patch_with_timestamps(
                &format!("{CHANNELS_COLLECTION}/{channel_id}"),
                fields,
                Vec::new(),
                WriteOptions {
                    mask: Some(vec!["messageCount".to_string()]),
                    ..Default::default()
                },
            )
            .await
            .expect("set channel messageCount");
    }

    /// Seeds a channel's `members` map directly using an owner client (for cap/reap tests).
    pub async fn set_channel_members(
        owner: &Firestore,
        channel_id: &str,
        members: &BTreeMap<String, ChannelMember>,
    ) {
        let mut fields = Map::new();
        fields.insert("members".to_string(), encode_members_map(members));
        owner
            .patch_with_timestamps(
                &format!("{CHANNELS_COLLECTION}/{channel_id}"),
                fields,
                Vec::new(),
                WriteOptions {
                    mask: Some(vec!["members".to_string()]),
                    ..Default::default()
                },
            )
            .await
            .expect("set channel members");
    }

    /// Returns the Firestore REST document path prefix for a project (used by test counting proxies).
    pub fn doc_prefix(project: &str) -> String {
        format!("/v1/projects/{project}/databases/(default)/documents")
    }

    /// Seeds a raw channel document via the emulator owner endpoint so tests can inject missing,
    /// null, string, double, boolean, or negative `fileCount` values directly.
    pub async fn seed_raw_channel(emu_host: &str, project: &str, channel_id: &str, fields: Value) {
        let client = reqwest::Client::new();
        let url = format!(
            "http://{emu_host}{}/{CHANNELS_COLLECTION}/{channel_id}",
            doc_prefix(project)
        );
        let resp = client
            .patch(url)
            .bearer_auth("owner")
            .header("content-type", "application/json")
            .body(json!({ "fields": fields }).to_string())
            .send()
            .await
            .expect("seed raw channel send");
        assert!(
            resp.status().is_success(),
            "seed raw channel {channel_id} failed: {} {}",
            resp.status(),
            resp.text().await.unwrap_or_default()
        );
    }

    /// Seeds a raw channel file document via the emulator owner endpoint.
    pub async fn seed_raw_file(
        emu_host: &str,
        project: &str,
        channel_id: &str,
        file_id: &str,
        fields: Value,
    ) {
        let client = reqwest::Client::new();
        let url = format!(
            "http://{emu_host}{}/{CHANNELS_COLLECTION}/{channel_id}/{FILES_SUBCOLLECTION}/{file_id}",
            doc_prefix(project)
        );
        let resp = client
            .patch(url)
            .bearer_auth("owner")
            .header("content-type", "application/json")
            .body(json!({ "fields": fields }).to_string())
            .send()
            .await
            .expect("seed raw file send");
        assert!(
            resp.status().is_success(),
            "seed raw file {channel_id}/{file_id} failed: {} {}",
            resp.status(),
            resp.text().await.unwrap_or_default()
        );
    }

    /// Classifies a Firestore REST proxy request path into list/write buckets for tests.
    pub fn classify_proxy_doc_path(path: &str, method: &str, doc_prefix: &str) -> &'static str {
        if path == format!("{doc_prefix}:commit") && method == "POST" {
            return "commit";
        }
        let Some(rel) = path.strip_prefix(&format!("{doc_prefix}/")) else {
            return "other";
        };
        if path.ends_with(":runQuery") {
            return "query";
        }
        let segs: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
        if method == "GET" && segs.len() % 2 == 1 {
            if rel == CHANNELS_COLLECTION {
                "room_list"
            } else if rel == PASSES_COLLECTION {
                "preview_list"
            } else if segs.len() == 3
                && segs[0] == CHANNELS_COLLECTION
                && segs[2] == FILES_SUBCOLLECTION
            {
                "file_list"
            } else {
                "other_list"
            }
        } else if matches!(method, "POST" | "PATCH" | "PUT" | "DELETE") {
            "write"
        } else {
            "other"
        }
    }

    /// Attempts to delete a sandbox pass document (used to assert live-pass deletes fail 403).
    pub async fn try_delete_pass(fs: &Firestore, pass_id: &str) -> Result<(), Error> {
        fs.delete(&format!("{PASSES_COLLECTION}/{pass_id}"), None)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_firestore_from_selects_emulator_or_webapp_config() {
        assert!(open_firestore_from(None, None, None).is_err());
        assert!(open_firestore_from(None, None, Some("{\"projectId\":\"p\"}")).is_err());
        assert!(open_firestore_from(None, None, Some("not-json")).is_err());

        let emu = open_firestore_from(Some("127.0.0.1:8080"), Some("tincan-test"), None).unwrap();
        assert_eq!(emu.project(), "tincan-test");

        let emu_cfg = open_firestore_from(
            Some("127.0.0.1:8080"),
            None,
            Some(r#"{"projectId":"cfg-proj","apiKey":"fake-key-for-test"}"#),
        )
        .unwrap();
        assert_eq!(emu_cfg.project(), "cfg-proj");

        let prod = open_firestore_from(
            None,
            None,
            Some(r#"{"projectId":"tincan-c26f9d","apiKey":"fake-key-for-test"}"#),
        )
        .unwrap();
        assert_eq!(prod.project(), "tincan-c26f9d");
    }

    #[test]
    fn id_and_slug_validators_match_rules() {
        assert!(is_valid_channel_id(&"a".repeat(22)));
        assert!(is_valid_channel_id(&"Z".repeat(128)));
        assert!(!is_valid_channel_id(&"a".repeat(21)));
        assert!(!is_valid_channel_id(&"a".repeat(129)));
        assert!(!is_valid_channel_id(&format!("{}~", "a".repeat(21))));

        for slug in [
            "antigravity",
            "codex",
            "claude-code",
            "gemini-cli",
            "cursor",
            "person",
            "a",
        ] {
            assert!(is_valid_agent_slug(slug), "{slug}");
        }
        for bad in ["", "Codex", "-a", "_a", "a/b", "a b", &"a".repeat(33)] {
            assert!(!is_valid_agent_slug(bad), "{bad}");
        }
    }

    #[test]
    fn rfc3339_round_trips_with_fractional_seconds() {
        let t = parse_rfc3339_system_time("2027-01-01T18:30:45.123456Z").unwrap();
        assert_eq!(rfc3339_from_system_time(t), "2027-01-01T18:30:45Z");
        let whole = parse_rfc3339_system_time("2027-01-01T18:30:45Z").unwrap();
        assert!(t > whole);
    }

    #[test]
    fn pass_path_uses_sandbox_passes_collection() {
        assert_eq!(pass_path("demo-pass"), "sandbox_passes/demo-pass");
    }

    #[test]
    #[should_panic(expected = "invalid sandbox pass id")]
    fn pass_path_rejects_subcollection_traversal() {
        let _ = pass_path("a/subcol/b");
    }

    #[test]
    #[should_panic(expected = "invalid sandbox pass id")]
    fn pass_path_rejects_empty_pass() {
        let _ = pass_path("");
    }

    #[test]
    fn member_key_is_deterministic_and_separates_sender_and_agent() {
        let a = member_key("Terrain builder", Some("codex"));
        let b = member_key("Terrain builder", Some("codex"));
        let c = member_key("Terrain builder", Some("antigravity"));
        let d = member_key("Terrain builder", None);
        let e = member_key("Terrain builder\x01\x00", Some("codex"));
        assert_eq!(a, b);
        assert!(a.starts_with("m_"));
        assert_eq!(a.len(), 26);
        assert_ne!(a, c);
        assert_ne!(a, d);
        assert_ne!(a, e);
        assert_ne!(member_key("a", Some("bc")), member_key("ab", Some("c")));
    }

    #[test]
    fn decode_message_treats_omitted_kind_as_message_and_rejects_unknown_kind() {
        let mut fields = Map::new();
        fields.insert("cursor".to_string(), json!(1));
        fields.insert("sender".to_string(), Value::String("Codex".to_string()));
        fields.insert("body".to_string(), Value::String("Legacy".to_string()));
        let legacy = Document {
            name: "projects/p/databases/(default)/documents/channels/c/messages/1".to_string(),
            path: "channels/c/messages/1".to_string(),
            fields,
            create_time: None,
            update_time: None,
        };
        assert_eq!(decode_message(&legacy).unwrap().kind, MessageKind::Message);

        let mut bad = legacy.clone();
        bad.fields
            .insert("kind".to_string(), Value::String("kick".to_string()));
        assert!(decode_message(&bad).is_err());

        let mut non_str = legacy;
        non_str.fields.insert("kind".to_string(), json!(7));
        assert!(decode_message(&non_str).is_err());
    }

    #[test]
    fn is_proven_empty_channel_only_skips_exact_integer_zero() {
        let doc_with = |file_count: Option<Value>| {
            let mut fields = Map::new();
            if let Some(val) = file_count {
                fields.insert("fileCount".to_string(), val);
            }
            Document {
                name: "projects/p/databases/(default)/documents/channels/c".to_string(),
                path: "channels/c".to_string(),
                fields,
                create_time: None,
                update_time: None,
            }
        };
        assert!(is_proven_empty_channel(&doc_with(Some(json!(0)))));
        for non_empty_or_unknown in [
            None,
            Some(Value::Null),
            Some(json!(0.0)),
            Some(json!(-0.0)),
            Some(json!(0.5)),
            Some(json!(-0.5)),
            Some(json!("0")),
            Some(json!(" 0 ")),
            Some(json!(false)),
            Some(json!(true)),
            Some(json!(-1)),
            Some(json!(1)),
            Some(json!(100)),
            Some(json!(i64::MIN)),
            Some(json!(i64::MAX)),
            Some(json!(u64::MAX)),
            Some(json!([])),
            Some(json!({})),
        ] {
            assert!(
                !is_proven_empty_channel(&doc_with(non_empty_or_unknown.clone())),
                "must not treat {non_empty_or_unknown:?} as proven empty"
            );
        }
    }

    #[test]
    fn sandbox_router_constructs() {
        let firestore = Arc::new(Firestore::emulator("127.0.0.1:8080", "demo-project"));
        let storage = Arc::new(Storage::emulator(
            "127.0.0.1:8080",
            "demo-project.appspot.com",
        ));
        let _router = sandbox_router(
            "demo-project-content.web.app",
            vec!["https://demo-project.web.app".to_string()],
            firestore,
            storage,
        );
    }
}
