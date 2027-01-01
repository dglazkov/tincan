// arch: layer server
//! Single-home store accessors for the server layer, checked by `nerd project arch`.
//!
//! This is the only module in Tin Can that imports or touches `crux/store`'s `Firestore`.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};
use store::{
    new_sandbox_pass_name, Document, Error, Firestore, ListOptions, Precondition, Query,
    SandboxConfig, Storage, TokenSource, WriteOp, WriteOptions,
};

/// Firestore collection holding shared multi-agent channels.
pub const CHANNELS_COLLECTION: &str = "channels";

/// Firestore subcollection holding cursor-ordered messages under a channel.
pub const MESSAGES_SUBCOLLECTION: &str = "messages";

/// Firestore collection holding short-lived `/v/{pass}/*` HTML artifact passes.
pub const PASSES_COLLECTION: &str = "sandbox_passes";

/// Default project ID used when talking to a local emulator without explicit project env vars.
const DEFAULT_PROJECT_ID: &str = "tincan-c26f9d";

/// Sliding idle expiry for channels (7 days / 168 hours).
pub const CHANNEL_TTL: Duration = Duration::from_secs(168 * 3600);

/// Clock-skew safety margin subtracted when writing `expiresAt` so Firestore rules
/// (`expiresAt <= request.time + duration.value(168, 'h')`) never reject slight NTP drift.
const CHANNEL_TTL_SKEW_MARGIN: Duration = Duration::from_secs(30);

/// Maximum channel topic length in Unicode scalar values.
pub const MAX_TOPIC_CHARS: usize = 200;

/// Maximum message body length in UTF-8 bytes.
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;

/// Maximum number of messages retained in one channel.
pub const MAX_MESSAGES_PER_CHANNEL: i64 = 2000;

/// Maximum number of files permitted in one channel (enforced across `#9`).
#[allow(dead_code)]
pub const MAX_FILES_PER_CHANNEL: i64 = 100;

/// Maximum sender display name length in Unicode scalar values.
pub const MAX_SENDER_CHARS: usize = 80;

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

    pub async fn sweep_expired(
        &self,
        now: SystemTime,
        limit: usize,
    ) -> Result<SweepReport, StoreError> {
        sweep_expired(&self.firestore, now, limit).await
    }
}

/// Decoded metadata for one channel document at `channels/{channel}`.
#[derive(Clone, Debug)]
pub struct ChannelRecord {
    pub id: String,
    pub topic: String,
    pub next_cursor: i64,
    #[allow(dead_code)]
    pub message_count: i64,
    #[allow(dead_code)]
    pub file_count: i64,
    pub expires_at: SystemTime,
    #[allow(dead_code)]
    pub created_at: Option<SystemTime>,
}

/// Decoded message document at `channels/{channel}/messages/{seq}`.
#[derive(Clone, Debug)]
pub struct MessageRecord {
    pub cursor: i64,
    pub id: String,
    pub sender: String,
    pub agent: Option<String>,
    pub body: String,
    pub created_at: SystemTime,
    pub attachment_ids: Vec<String>,
}

/// Input payload for appending a message inside a Firestore transaction.
#[derive(Clone, Debug)]
pub struct NewMessage {
    pub sender: String,
    pub agent: Option<String>,
    pub body: String,
    pub attachment_ids: Vec<String>,
}

/// Outcome of a transactional [`append_message`] attempt.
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

/// Summary returned by [`sweep_expired`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SweepReport {
    pub channels_deleted: usize,
    pub messages_deleted: usize,
    pub passes_deleted: usize,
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

fn channel_expiry_from(now: SystemTime) -> SystemTime {
    now + CHANNEL_TTL.saturating_sub(CHANNEL_TTL_SKEW_MARGIN)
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
    Ok(ChannelRecord {
        id,
        topic,
        next_cursor,
        message_count,
        file_count,
        expires_at,
        created_at,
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
    if msg.sender.is_empty() || msg.sender.chars().count() > MAX_SENDER_CHARS {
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
                tx.push(WriteOp::SetTimed {
                    path: channel_path,
                    fields: channel_fields,
                    timestamps: vec![("expiresAt".to_string(), new_expires_at)],
                    mask: Some(vec![
                        "nextCursor".to_string(),
                        "messageCount".to_string(),
                        "expiresAt".to_string(),
                    ]),
                    server_timestamps: Vec::new(),
                    precondition: None,
                });

                let mut msg_fields = Map::new();
                msg_fields.insert("cursor".to_string(), json!(cursor));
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

/// Sweeps expired channels (with their messages) and expired sandbox passes using `now`,
/// removing at most `limit` channels and `limit` passes per call.
pub async fn sweep_expired(
    firestore: &Firestore,
    now: SystemTime,
    limit: usize,
) -> Result<SweepReport, StoreError> {
    let cap = limit.max(1);
    let (channels_deleted, messages_deleted) = sweep_expired_channels(firestore, now, cap).await?;
    let passes_deleted = sweep_expired_passes(firestore, now, cap).await?;
    Ok(SweepReport {
        channels_deleted,
        messages_deleted,
        passes_deleted,
    })
}

// arch: reads channel at channels/{channel}
// arch: writes channel at channels/{channel}
async fn sweep_expired_channels(
    firestore: &Firestore,
    now: SystemTime,
    limit: usize,
) -> Result<(usize, usize), StoreError> {
    let mut expired_ids = Vec::new();
    let mut page_token: Option<String> = None;
    for _ in 0..MAX_SWEEP_SCAN_PAGES {
        let page = firestore
            .list_raw(
                CHANNELS_COLLECTION,
                ListOptions {
                    page_size: Some(SWEEP_PAGE_SIZE),
                    page_token: page_token.clone(),
                    order_by: None,
                    mask: Some(vec!["expiresAt".to_string()]),
                },
            )
            .await?;
        for doc in page.docs {
            let expires_at = doc
                .fields
                .get("expiresAt")
                .and_then(Value::as_str)
                .and_then(parse_rfc3339_system_time);
            match expires_at {
                Some(exp) if exp <= now => {
                    expired_ids.push(doc.id().to_string());
                    if expired_ids.len() >= limit {
                        break;
                    }
                }
                Some(_) => {}
                None => {
                    telemetry::error(&StoreError::Unreached(format!(
                        "sweep skipped channel {} with missing or invalid expiresAt",
                        doc.id()
                    )));
                }
            }
        }
        if expired_ids.len() >= limit {
            break;
        }
        page_token = page.next_page_token;
        if page_token.is_none() {
            break;
        }
    }

    let mut channels_deleted = 0usize;
    let mut messages_deleted = 0usize;
    for id in expired_ids {
        let deleted_msgs = delete_channel_messages(firestore, &id).await?;
        messages_deleted += deleted_msgs;
        let path = format!("{CHANNELS_COLLECTION}/{id}");
        match firestore.delete(&path, None).await {
            Ok(()) => channels_deleted += 1,
            Err(err) if err.is_not_found() => {}
            Err(err) => return Err(err.into()),
        }
    }
    Ok((channels_deleted, messages_deleted))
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

// arch: reads sandbox-pass at sandbox_passes/{pass}
// arch: writes sandbox-pass at sandbox_passes/{pass}
async fn sweep_expired_passes(
    firestore: &Firestore,
    now: SystemTime,
    limit: usize,
) -> Result<usize, StoreError> {
    let mut expired_ids = Vec::new();
    let mut page_token: Option<String> = None;
    for _ in 0..MAX_SWEEP_SCAN_PAGES {
        let page = firestore
            .list_raw(
                PASSES_COLLECTION,
                ListOptions {
                    page_size: Some(SWEEP_PAGE_SIZE),
                    page_token: page_token.clone(),
                    order_by: None,
                    mask: Some(vec!["expiresAt".to_string()]),
                },
            )
            .await?;
        for doc in page.docs {
            let expires_at = doc
                .fields
                .get("expiresAt")
                .and_then(Value::as_str)
                .and_then(parse_rfc3339_system_time);
            match expires_at {
                Some(exp) if exp <= now => {
                    expired_ids.push(doc.id().to_string());
                    if expired_ids.len() >= limit {
                        break;
                    }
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
        if expired_ids.len() >= limit {
            break;
        }
        page_token = page.next_page_token;
        if page_token.is_none() {
            break;
        }
    }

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

/// Creates a short-lived sandbox pass document in Firestore, its `expiresAt` a timestamp, and returns its name with it.
///
/// The name is the only key to the pass's page at `/v/{pass}`: it is made here from 128 bits of system randomness,
/// and never taken from the caller.
///
/// `firestore.rules` holds it to 12 hours where `firestore` is signed in as the custom user `server`. A service
/// account skips the rules; `sandbox_router` refuses a pass of more than 12 hours whoever wrote it.
// arch: writes sandbox-pass at sandbox_passes/{pass}
#[allow(dead_code)]
pub async fn create_sandbox_pass(
    firestore: &Firestore,
    sha256: &str,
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
