//! Channel HTTP API, bounded cursor long-poll waits, live `Here now` presence,
//! bounded sweeper, root/channel guide negotiation, and guarded `POST /feedback`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::Write;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use axum::body::{to_bytes, Body};
use axum::extract::{ConnectInfo, Path, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, Response, StatusCode};
use axum::Router;
use serde::Serialize;
use serde_json::{json, Value};
use server::Bytes;
use tokio::sync::Notify;
use tower_service::Service;

use crate::errors::{
    apply_security_headers, header_host, html_error, markdown_error, request_origin, wants_html,
    DEFAULT_ORIGIN,
};
use crate::files::{attachment_response, format_byte_size};
use crate::guides::{
    channel_markdown, channel_placeholder_html, link_header_value, root_markdown, HereEntry,
};
use crate::store::{
    is_valid_agent_slug, is_valid_channel_id, is_valid_file_id, member_key,
    rfc3339_from_system_time, system_time_from_ms, system_time_to_ms, AppendOutcome, ChannelRecord,
    FileRecord, JoinOutcome, MessageKind, MessageRecord, NewMessage, Store, StoreError,
    DEFAULT_SWEEP_LIMIT, MAX_ATTACHMENTS_PER_MESSAGE, MAX_MESSAGES_PER_CHANNEL, MAX_MESSAGE_BYTES,
    MAX_PRESENCE_NOTE_CHARS, MAX_REAP_PER_TX, MAX_SENDER_CHARS, MAX_TOPIC_CHARS,
    MEMBER_IDLE_TIMEOUT_MS, MEMBER_STALE_REFRESH_AFTER,
};
use crate::uploads::{Uploads, BLOB_PRUNE_GRACE_SECS};

const MAX_CREATE_BODY_BYTES: usize = 4096;
const MAX_PRESENCE_NOTE_BYTES: usize = MAX_PRESENCE_NOTE_CHARS * 4;
const MAX_FEEDBACK_BODY_BYTES: usize = 16_384;
const MAX_FEEDBACK_UTF16_UNITS: usize = 4000;
const DEFAULT_WAIT_SECS: u64 = 25;
const MAX_WAIT_SECS: u64 = 120;
const DEFAULT_SWEEP_INTERVAL: Duration = Duration::from_secs(10 * 60);
const DEFAULT_LIVE_IDLE_TTL: Duration = Duration::from_secs(5 * 60);
const TRUSTED_HOPS: usize = 1;

/// Clock function injected into [`AppState`] so tests can advance past 168-hour expiry cleanly.
pub type Clock = Arc<dyn Fn() -> SystemTime + Send + Sync>;

/// Shared runtime state for Tin Can's HTTP routes.
#[derive(Clone)]
pub struct AppState {
    pub store: Store,
    pub uploads: Uploads,
    pub sandbox_host: String,
    pub sandbox: Router,
    pub hub: Arc<ChannelHub>,
    pub create_limiter: Arc<ClientLimiter>,
    pub post_limiter: Arc<ClientLimiter>,
    pub upload_limiter: Arc<ClientLimiter>,
    pub clock: Clock,
    last_sweep: Arc<Mutex<Option<Instant>>>,
    sweep_interval: Duration,
    pub feedback_router: Router,
    pub home_html: Bytes,
    home_html_packed: Arc<OnceLock<PackedText>>,
}

impl AppState {
    pub fn new(
        store: Store,
        uploads: Uploads,
        sandbox_host: String,
        sandbox: Router,
        feedback_router: Router,
        home_html: Bytes,
    ) -> Self {
        Self {
            store,
            uploads,
            sandbox_host,
            sandbox,
            hub: Arc::new(ChannelHub::new()),
            create_limiter: Arc::new(ClientLimiter::new(30, 20)),
            post_limiter: Arc::new(ClientLimiter::new(120, 60)),
            upload_limiter: Arc::new(ClientLimiter::new(60, 20)),
            clock: Arc::new(SystemTime::now),
            last_sweep: Arc::new(Mutex::new(None)),
            sweep_interval: DEFAULT_SWEEP_INTERVAL,
            feedback_router,
            home_html,
            home_html_packed: Arc::new(OnceLock::new()),
        }
    }

    #[cfg(test)]
    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
        self
    }

    #[cfg(test)]
    pub fn with_create_limiter(mut self, limiter: Arc<ClientLimiter>) -> Self {
        self.create_limiter = limiter;
        self
    }

    pub fn now(&self) -> SystemTime {
        (self.clock)()
    }

    /// Runs one bounded sweep of expired Firestore records, prunes unreferenced Storage blobs
    /// older than the 1-hour grace window (keeping blobs referenced by live `files/*` and live
    /// `sandbox_passes/*`), and evicts idle in-memory hub/limiter entries.
    pub async fn sweep_once(&self) {
        let now = self.now();
        let inst = Instant::now();
        self.hub.evict_idle(inst, DEFAULT_LIVE_IDLE_TTL);
        self.create_limiter.evict_idle(inst);
        self.post_limiter.evict_idle(inst);
        self.upload_limiter.evict_idle(inst);
        let report = match self.store.sweep_expired(now, DEFAULT_SWEEP_LIMIT).await {
            Ok(report) => report,
            Err(err) => {
                telemetry::error(&err);
                return;
            }
        };
        let live_hashes = match self.store.list_live_blob_hashes(now).await {
            Ok(hashes) => hashes,
            Err(err) => {
                telemetry::error(&err);
                return;
            }
        };
        let blobs_deleted = match self
            .uploads
            .prune_unreferenced_at(&live_hashes, BLOB_PRUNE_GRACE_SECS, now)
            .await
        {
            Ok(prune) => prune.deleted.len(),
            Err(err) => {
                telemetry::error(&err);
                0
            }
        };
        if report.channels_deleted > 0
            || report.messages_deleted > 0
            || report.files_deleted > 0
            || report.passes_deleted > 0
            || blobs_deleted > 0
        {
            eprintln!(
                "{{\"severity\":\"INFO\",\"message\":\"swept {} expired channels ({} messages, {} files), {} sandbox passes, and {} blobs\"}}",
                report.channels_deleted,
                report.messages_deleted,
                report.files_deleted,
                report.passes_deleted,
                blobs_deleted
            );
        }
    }

    pub(crate) fn maybe_spawn_sweep(&self) {
        let now = Instant::now();
        let should_run = {
            let mut last = self.last_sweep.lock().unwrap_or_else(|e| e.into_inner());
            match *last {
                Some(prev) if now.saturating_duration_since(prev) < self.sweep_interval => false,
                _ => {
                    *last = Some(now);
                    true
                }
            }
        };
        if should_run {
            let state = self.clone();
            tokio::spawn(async move {
                state.sweep_once().await;
            });
        }
    }
}

/// Per-IP token-bucket rate limiter matching `crux/telemetry`'s `X-Forwarded-For` and IPv6 `/64`
/// client keying.
pub struct ClientLimiter {
    rate_per_min: u32,
    burst: u32,
    buckets: Mutex<HashMap<String, Bucket>>,
}

struct Bucket {
    tokens: f64,
    at: Instant,
}

impl ClientLimiter {
    pub fn new(rate_per_min: u32, burst: u32) -> Self {
        Self {
            rate_per_min: rate_per_min.max(1),
            burst: burst.max(1),
            buckets: Mutex::new(HashMap::new()),
        }
    }

    /// Consumes one token for `client`, or returns `Some(retry_after_secs)` when limited.
    pub fn check(&self, client: &str) -> Option<u64> {
        let now = Instant::now();
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        let burst = f64::from(self.burst);
        let rate = f64::from(self.rate_per_min);
        let bucket = buckets.entry(client.to_string()).or_insert(Bucket {
            tokens: burst,
            at: now,
        });
        let elapsed = now.saturating_duration_since(bucket.at).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * rate / 60.0).min(burst);
        bucket.at = now;
        if bucket.tokens < 1.0 {
            let deficit = 1.0 - bucket.tokens;
            let wait_secs = (deficit * 60.0 / rate).ceil().max(1.0) as u64;
            return Some(wait_secs.min(60));
        }
        bucket.tokens -= 1.0;
        None
    }

    /// Evicts buckets that have refilled to full capacity so idle clients do not accumulate.
    pub fn evict_idle(&self, now: Instant) {
        let full_after = Duration::from_secs_f64(f64::from(self.burst) * 60.0 / f64::from(self.rate_per_min));
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        buckets.retain(|_, b| now.saturating_duration_since(b.at) < full_after);
    }

    #[cfg(test)]
    pub fn bucket_count(&self) -> usize {
        self.buckets.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

pub(crate) fn client_key(headers: &HeaderMap, socket: Option<SocketAddr>) -> String {
    let mut hops = Vec::new();
    for val in headers.get_all("x-forwarded-for") {
        for part in val.as_bytes().split(|&b| b == b',') {
            let parsed = match std::str::from_utf8(part) {
                Ok(s) => {
                    let s = s.trim();
                    if s.is_empty() {
                        continue;
                    }
                    s.parse::<IpAddr>().ok().map(|ip| ip.to_canonical())
                }
                Err(_) => {
                    if part.iter().all(|b| b.is_ascii_whitespace()) {
                        continue;
                    }
                    None
                }
            };
            hops.push(parsed);
        }
    }
    if let Some(start) = hops.len().checked_sub(TRUSTED_HOPS) {
        let tail = &hops[start..];
        if let Some(Some(ip)) = tail.first().filter(|_| tail.iter().all(Option::is_some)) {
            return keyed_ip(*ip);
        }
    }
    match socket {
        Some(addr) => keyed_ip(addr.ip()),
        None => "?".to_string(),
    }
}

fn keyed_ip(ip: IpAddr) -> String {
    match ip.to_canonical() {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => {
            let s = v6.segments();
            format!("{}/64", Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
        }
    }
}

/// Ephemeral per-channel notification and active-waiter presence hub.
///
/// Tracks `Here now` strictly from open wait connections (never keeping a RAM copy of historical
/// senders). Dropping a [`PresenceGuard`] removes that connection immediately.
pub struct ChannelHub {
    channels: Mutex<HashMap<String, Arc<ChannelLive>>>,
    next_waiter_id: AtomicU64,
}

struct ChannelLive {
    notify: Arc<Notify>,
    waiters: Mutex<HashMap<u64, Waiter>>,
    last_active: Mutex<Instant>,
}

#[derive(Clone)]
struct Waiter {
    name: String,
    agent: Option<String>,
}

struct PresenceGuard {
    live: Arc<ChannelLive>,
    waiter_id: u64,
}

impl Drop for PresenceGuard {
    fn drop(&mut self) {
        self.live
            .waiters
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.waiter_id);
        *self
            .live
            .last_active
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }
}

impl ChannelHub {
    pub fn new() -> Self {
        Self {
            channels: Mutex::new(HashMap::new()),
            next_waiter_id: AtomicU64::new(1),
        }
    }

    fn live_for(&self, channel_id: &str) -> Arc<ChannelLive> {
        let mut map = self.channels.lock().unwrap_or_else(|e| e.into_inner());
        let entry = map
            .entry(channel_id.to_string())
            .or_insert_with(|| {
                Arc::new(ChannelLive {
                    notify: Arc::new(Notify::new()),
                    waiters: Mutex::new(HashMap::new()),
                    last_active: Mutex::new(Instant::now()),
                })
            })
            .clone();
        *entry.last_active.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        entry
    }

    /// Wakes every open waiter on `channel_id`.
    pub fn notify(&self, channel_id: &str) {
        let live = {
            let map = self.channels.lock().unwrap_or_else(|e| e.into_inner());
            map.get(channel_id).cloned()
        };
        if let Some(live) = live {
            *live.last_active.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
            live.notify.notify_waiters();
        }
    }

    fn register_waiter(
        &self,
        channel_id: &str,
        name: &str,
        agent: Option<&str>,
    ) -> (Arc<Notify>, PresenceGuard) {
        let live = self.live_for(channel_id);
        let waiter_id = self.next_waiter_id.fetch_add(1, Ordering::Relaxed);
        live.waiters
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                waiter_id,
                Waiter {
                    name: name.to_string(),
                    agent: agent.map(String::from),
                },
            );
        let notify = live.notify.clone();
        (notify, PresenceGuard { live, waiter_id })
    }

    fn notifier_for(&self, channel_id: &str) -> Arc<Notify> {
        self.live_for(channel_id).notify.clone()
    }

    /// Snapshot of deterministic member keys for open wait connections on `channel_id`.
    ///
    /// Lazy reaping checks this set so a member holding an active wait connection is never timed out.
    pub fn active_waiter_keys(&self, channel_id: &str) -> HashSet<String> {
        let live = {
            let map = self.channels.lock().unwrap_or_else(|e| e.into_inner());
            map.get(channel_id).cloned()
        };
        let Some(live) = live else {
            return HashSet::new();
        };
        let waiters = live.waiters.lock().unwrap_or_else(|e| e.into_inner());
        waiters
            .values()
            .map(|w| member_key(&w.name, w.agent.as_deref()))
            .collect()
    }

    /// Snapshot of participants currently waiting on `channel_id`, deduplicated and sorted.
    pub fn here_now(&self, channel_id: &str) -> Vec<HereEntry> {
        let live = {
            let map = self.channels.lock().unwrap_or_else(|e| e.into_inner());
            map.get(channel_id).cloned()
        };
        let Some(live) = live else {
            return Vec::new();
        };
        let mut unique: BTreeSet<(String, Option<String>)> = BTreeSet::new();
        let waiters = live.waiters.lock().unwrap_or_else(|e| e.into_inner());
        for w in waiters.values() {
            unique.insert((w.name.clone(), w.agent.clone()));
        }
        unique
            .into_iter()
            .map(|(name, agent)| HereEntry { name, agent })
            .collect()
    }

    /// Evicts entries that have no active waiters and have been idle past `max_idle`.
    pub fn evict_idle(&self, now: Instant, max_idle: Duration) {
        let mut map = self.channels.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, live| {
            let no_waiters = live
                .waiters
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty();
            if !no_waiters {
                return true;
            }
            let last = *live.last_active.lock().unwrap_or_else(|e| e.into_inner());
            Arc::strong_count(live) > 1 || now.saturating_duration_since(last) < max_idle
        });
    }

    #[cfg(test)]
    pub fn channel_entry_count(&self) -> usize {
        self.channels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }
}

pub(crate) fn json_response<T: Serialize>(
    status: StatusCode,
    value: &T,
    extra_headers: &[(&str, String)],
) -> Response<Body> {
    let body = serde_json::to_vec(value).expect("response JSON");
    let mut resp = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .body(Body::from(body))
        .expect("json response");
    apply_security_headers(resp.headers_mut());
    for (name, val) in extra_headers {
        if let (Ok(k), Ok(v)) = (
            header::HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(val),
        ) {
            resp.headers_mut().insert(k, v);
        }
    }
    resp
}

pub(crate) fn store_error_response(err: StoreError, origin: &str) -> Response<Body> {
    // Handler-level validation runs before calling `Store`, so any error returned here is an
    // upstream store/auth failure that must be logged rather than echoed to callers as a 400.
    telemetry::error(&err);
    markdown_error(
        StatusCode::SERVICE_UNAVAILABLE,
        "Tin Can could not reach its channel store.",
        None,
        origin,
        Some(3),
    )
}

#[derive(Serialize)]
struct CreateChannelResponse {
    id: String,
    url: String,
    guide_url: String,
    topic: String,
    expires_at: String,
}

#[derive(Serialize)]
pub(crate) struct AttachmentResponse {
    pub id: String,
    pub filename: String,
    pub content_type: String,
    pub size: u64,
    pub download_url: String,
    pub preview_url: Option<String>,
}

#[derive(Serialize)]
struct PostMessageResponse {
    cursor: i64,
    id: String,
    kind: &'static str,
    sender: String,
    agent: Option<String>,
    created_at: String,
    attachments: Vec<AttachmentResponse>,
}

#[derive(Serialize)]
struct JoinResponse {
    cursor: i64,
    id: String,
    kind: &'static str,
    sender: String,
    agent: Option<String>,
    body: String,
    created_at: String,
    already_joined: bool,
}

#[derive(Serialize)]
struct LeaveResponse {
    cursor: i64,
    id: String,
    kind: &'static str,
    sender: String,
    agent: Option<String>,
    body: String,
    created_at: String,
}

#[derive(Serialize)]
struct MessageResponse {
    cursor: i64,
    kind: &'static str,
    sender: String,
    agent: Option<String>,
    body: String,
    created_at: String,
    attachments: Vec<AttachmentResponse>,
}

#[derive(Serialize)]
struct GetMessagesResponse {
    cursor: i64,
    topic: String,
    expires_at: String,
    here: Vec<HereEntry>,
    messages: Vec<MessageResponse>,
}

fn attachments_for(
    origin: &str,
    channel_id: &str,
    ids: &[String],
    files_map: &HashMap<String, FileRecord>,
) -> Vec<AttachmentResponse> {
    ids.iter()
        .map(|id| match files_map.get(id) {
            Some(file) => attachment_response(origin, channel_id, file),
            None => AttachmentResponse {
                id: id.clone(),
                filename: id.clone(),
                content_type: "application/octet-stream".to_string(),
                size: 0,
                download_url: format!("{origin}/c/{channel_id}/files/{id}"),
                preview_url: None,
            },
        })
        .collect()
}

fn normalize_presence_note(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.chars() {
        if ch == '\r' || ch == '\n' {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = ch == ' ';
        }
    }
    out.trim().to_string()
}

fn merge_here(channel: &ChannelRecord, waiters: &[HereEntry], now: SystemTime) -> Vec<HereEntry> {
    let now_ms = system_time_to_ms(now);
    let mut unique: BTreeSet<(String, Option<String>)> = BTreeSet::new();
    for entry in waiters {
        unique.insert((entry.name.clone(), entry.agent.clone()));
    }
    for member in channel.members.values() {
        if member.last_seen_ms.saturating_add(MEMBER_IDLE_TIMEOUT_MS) > now_ms {
            unique.insert((member.sender.clone(), member.agent.clone()));
        }
    }
    unique
        .into_iter()
        .map(|(name, agent)| HereEntry { name, agent })
        .collect()
}

fn next_expiry_wait(
    channel: &ChannelRecord,
    now_ms: i64,
    active_waiters: &HashSet<String>,
) -> Option<(i64, Duration)> {
    if channel.message_count >= MAX_MESSAGES_PER_CHANNEL {
        return None;
    }
    let expiry_ms = channel.next_non_waiter_expiry_ms(active_waiters)?;
    let diff_ms = expiry_ms.saturating_sub(now_ms);
    if diff_ms <= 0 {
        Some((expiry_ms, Duration::ZERO))
    } else {
        Some((expiry_ms, Duration::from_millis(diff_ms as u64)))
    }
}

async fn refresh_channel_snapshot(
    state: &AppState,
    channel: ChannelRecord,
    origin: &str,
) -> Result<ChannelRecord, Response<Body>> {
    match state.store.get_channel(&channel.id).await {
        Ok(Some(fresh)) => maybe_reap_expired(state, fresh, origin).await,
        Ok(None) => Ok(channel),
        Err(err) => Err(store_error_response(err, origin)),
    }
}

async fn maybe_reap_expired(
    state: &AppState,
    mut channel: ChannelRecord,
    origin: &str,
) -> Result<ChannelRecord, Response<Body>> {
    let now = state.now();
    let now_ms = system_time_to_ms(now);
    let active_waiters = state.hub.active_waiter_keys(&channel.id);
    if channel.message_count >= MAX_MESSAGES_PER_CHANNEL
        || !channel.has_expired_non_waiter(now_ms, &active_waiters)
    {
        return Ok(channel);
    }
    let outcome = match state
        .store
        .reap_expired_members(&channel.id, now, &active_waiters, MAX_REAP_PER_TX)
        .await
    {
        Ok(out) => out,
        Err(err) => return Err(store_error_response(err, origin)),
    };
    if !outcome.timed_out.is_empty() {
        state.hub.notify(&channel.id);
    }
    if let Some(updated) = outcome.channel {
        channel = updated;
    }
    Ok(channel)
}

fn format_messages_text(
    origin: &str,
    channel_id: &str,
    messages: &[MessageRecord],
    files_map: &HashMap<String, FileRecord>,
) -> String {
    let mut out = String::new();
    for msg in messages {
        let ts = rfc3339_from_system_time(msg.created_at);
        match msg.kind {
            MessageKind::Message => {
                match &msg.agent {
                    Some(agent) => {
                        out.push_str(&format!("[{ts} #{}] {} ({agent}):\n", msg.cursor, msg.sender))
                    }
                    None => out.push_str(&format!("[{ts} #{}] {}:\n", msg.cursor, msg.sender)),
                }
                out.push_str(&msg.body);
                if !msg.body.is_empty() && !msg.body.ends_with('\n') {
                    out.push('\n');
                }
                for att_id in &msg.attachment_ids {
                    match files_map.get(att_id) {
                        Some(file) => out.push_str(&format!(
                            "Attachment: {} ({}, {}) -> {origin}/c/{channel_id}/files/{}\n",
                            file.filename,
                            format_byte_size(file.size),
                            file.content_type,
                            file.id
                        )),
                        None => out.push_str(&format!(
                            "Attachment: {att_id} -> {origin}/c/{channel_id}/files/{att_id}\n"
                        )),
                    }
                }
                out.push_str("---\n");
            }
            MessageKind::Join | MessageKind::Leave | MessageKind::Timeout => {
                let actor = match &msg.agent {
                    Some(agent) => format!("{} ({agent})", msg.sender),
                    None => msg.sender.clone(),
                };
                match msg.kind {
                    MessageKind::Join => {
                        let note = normalize_presence_note(&msg.body);
                        if note.is_empty() {
                            out.push_str(&format!("[{ts} #{}] * {actor} entered\n", msg.cursor));
                        } else {
                            out.push_str(&format!(
                                "[{ts} #{}] * {actor} entered — {note}\n",
                                msg.cursor
                            ));
                        }
                    }
                    MessageKind::Leave => {
                        let note = normalize_presence_note(&msg.body);
                        if note.is_empty() {
                            out.push_str(&format!("[{ts} #{}] * {actor} left\n", msg.cursor));
                        } else {
                            out.push_str(&format!(
                                "[{ts} #{}] * {actor} left — {note}\n",
                                msg.cursor
                            ));
                        }
                    }
                    MessageKind::Timeout => {
                        out.push_str(&format!(
                            "[{ts} #{}] * {actor} left (timed out)\n",
                            msg.cursor
                        ));
                    }
                    MessageKind::Message => unreachable!(),
                }
            }
        }
    }
    out
}

pub(crate) fn parse_query_pairs(query: Option<&str>) -> Vec<(String, String)> {
    match query {
        Some(q) if !q.is_empty() => form_urlencoded::parse(q.as_bytes())
            .into_owned()
            .collect(),
        _ => Vec::new(),
    }
}

fn parse_attach_ids(pairs: &[(String, String)]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for (k, v) in pairs {
        if k != "attach" {
            continue;
        }
        if v.trim().is_empty() {
            continue;
        }
        for raw in v.split(',') {
            let id = raw.trim();
            if id.is_empty() || !is_valid_file_id(id) {
                return Err(format!("invalid attachment id: {raw:?}"));
            }
            if !out.iter().any(|existing| existing == id) {
                out.push(id.to_string());
            }
            if out.len() > MAX_ATTACHMENTS_PER_MESSAGE {
                return Err(format!(
                    "too many attachments (max {MAX_ATTACHMENTS_PER_MESSAGE})"
                ));
            }
        }
    }
    Ok(out)
}

pub(crate) fn header_text(headers: &HeaderMap, name: &str) -> Result<Option<String>, String> {
    let Some(val) = headers.get(name) else {
        return Ok(None);
    };
    let s = val
        .to_str()
        .map_err(|_| format!("header `{name}` must be valid UTF-8/ASCII"))?
        .trim();
    if s.is_empty() {
        Ok(None)
    } else {
        Ok(Some(s.to_string()))
    }
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn decode_percent_utf8(raw: &str) -> Result<String, String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err("Header `X-Sender` has invalid percent encoding.".to_string());
            }
            let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) else {
                return Err("Header `X-Sender` has invalid percent encoding.".to_string());
            };
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "Header `X-Sender` must decode to valid UTF-8.".to_string())
}

/// Parses `X-Sender`, decoding UTF-8 percent-encoding only when `X-Sender-Encoding: percent` is
/// set so legacy agents sending raw ASCII (including `%`, `+`, or prefix-like names) stay intact.
pub(crate) fn sender_header(headers: &HeaderMap) -> Result<Option<String>, String> {
    let encoding = header_text(headers, "x-sender-encoding")?;
    let percent_encoded = match encoding {
        None => false,
        Some(enc) if enc.eq_ignore_ascii_case("percent") => true,
        Some(_) => {
            return Err("Header `X-Sender-Encoding` must be `percent`.".to_string());
        }
    };
    let Some(raw) = header_text(headers, "x-sender")? else {
        return Ok(None);
    };
    let decoded = if percent_encoded {
        decode_percent_utf8(&raw)?
    } else {
        raw
    };
    if decoded.chars().any(char::is_control) {
        return Err("Header `X-Sender` must not contain control characters.".to_string());
    }
    let trimmed = decoded.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.encode_utf16().count() > MAX_SENDER_CHARS {
        return Err(format!(
            "Header `X-Sender` exceeds {MAX_SENDER_CHARS} characters."
        ));
    }
    Ok(Some(trimmed.to_string()))
}

pub(crate) fn socket_addr_from(req: &Request) -> Option<SocketAddr> {
    req.extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(addr)| *addr)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ContentEncoding {
    Br,
    Gzip,
}

impl ContentEncoding {
    fn header_value(self) -> &'static str {
        match self {
            ContentEncoding::Br => "br",
            ContentEncoding::Gzip => "gzip",
        }
    }
}

struct PackedText {
    identity: Bytes,
    br: Option<Bytes>,
    gzip: Option<Bytes>,
}

impl PackedText {
    fn new_best(identity: Bytes) -> Self {
        let br = {
            let compressed = brotli_compress(&identity, 11);
            (compressed.len() < identity.len()).then(|| Bytes::from(compressed))
        };
        let gzip = {
            let compressed = gzip_compress(&identity, flate2::Compression::best());
            (compressed.len() < identity.len()).then(|| Bytes::from(compressed))
        };
        Self {
            identity,
            br,
            gzip,
        }
    }

    fn select(&self, accepted: &[ContentEncoding]) -> (Option<ContentEncoding>, Bytes) {
        for &enc in accepted {
            let body = match enc {
                ContentEncoding::Br => self.br.as_ref(),
                ContentEncoding::Gzip => self.gzip.as_ref(),
            };
            if let Some(bytes) = body {
                return (Some(enc), bytes.clone());
            }
        }
        (None, self.identity.clone())
    }
}

fn brotli_compress(body: &[u8], quality: u32) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut writer = brotli::CompressorWriter::new(&mut out, 4096, quality, 22);
        writer.write_all(body).expect("brotli compress to Vec");
    }
    out
}

fn gzip_compress(body: &[u8], level: flate2::Compression) -> Vec<u8> {
    let mut writer = flate2::write::GzEncoder::new(Vec::new(), level);
    writer.write_all(body).expect("gzip compress to Vec");
    writer.finish().expect("gzip finish")
}

/// Parses `Accept-Encoding` and returns supported encodings (`br`, `gzip`) with `q > 0`
/// ordered by descending quality, preferring `br` on ties.
fn accepted_encodings(headers: &HeaderMap) -> Vec<ContentEncoding> {
    let mut br_q: f32 = 0.0;
    let mut gzip_q: f32 = 0.0;
    for value in headers.get_all(header::ACCEPT_ENCODING) {
        let Ok(raw) = value.to_str() else {
            continue;
        };
        for part in raw.split(',') {
            let mut segments = part.split(';');
            let coding = segments.next().unwrap_or("").trim().to_ascii_lowercase();
            let mut q: f32 = 1.0;
            for param in segments {
                if let Some((k, v)) = param.split_once('=') {
                    if k.trim().eq_ignore_ascii_case("q") {
                        q = match v.trim().parse::<f32>() {
                            Ok(n) if n.is_finite() && (0.0..=1.0).contains(&n) => n,
                            _ => 0.0,
                        };
                    }
                }
            }
            if q <= 0.0 {
                continue;
            }
            match coding.as_str() {
                "br" => br_q = br_q.max(q),
                "gzip" => gzip_q = gzip_q.max(q),
                _ => {}
            }
        }
    }
    let mut out = Vec::with_capacity(2);
    if br_q > 0.0 && gzip_q > 0.0 {
        if gzip_q > br_q {
            out.push(ContentEncoding::Gzip);
            out.push(ContentEncoding::Br);
        } else {
            out.push(ContentEncoding::Br);
            out.push(ContentEncoding::Gzip);
        }
    } else if br_q > 0.0 {
        out.push(ContentEncoding::Br);
    } else if gzip_q > 0.0 {
        out.push(ContentEncoding::Gzip);
    }
    out
}

fn encode_root_markdown(origin: &str, accepted: &[ContentEncoding]) -> (Option<ContentEncoding>, Bytes) {
    if accepted.is_empty() {
        return (None, Bytes::from(root_markdown(origin)));
    }
    if origin == DEFAULT_ORIGIN {
        static DEFAULT_ROOT_MD: OnceLock<PackedText> = OnceLock::new();
        let packed = DEFAULT_ROOT_MD
            .get_or_init(|| PackedText::new_best(Bytes::from(root_markdown(DEFAULT_ORIGIN))));
        return packed.select(accepted);
    }
    let identity = Bytes::from(root_markdown(origin));
    let enc = accepted[0];
    let compressed = match enc {
        ContentEncoding::Br => brotli_compress(&identity, 4),
        ContentEncoding::Gzip => gzip_compress(&identity, flate2::Compression::default()),
    };
    if compressed.len() < identity.len() {
        (Some(enc), Bytes::from(compressed))
    } else {
        (None, identity)
    }
}

fn encoded_guide_response(
    method: &Method,
    content_type: &'static str,
    vary: &'static str,
    links: String,
    encoding: Option<ContentEncoding>,
    body: Bytes,
) -> Response<Body> {
    let content_length = body.len();
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::VARY, vary)
        .header(header::LINK, links)
        .header(header::CACHE_CONTROL, "public, max-age=300")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CONTENT_LENGTH, content_length);
    if let Some(enc) = encoding {
        builder = builder.header(header::CONTENT_ENCODING, enc.header_value());
    }
    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        Body::from(body)
    };
    builder.body(body).expect("guide response")
}

/// `GET /` — negotiates Markdown guide (default / non-HTML) vs HTML home page (`Vary: Accept, Accept-Encoding`).
pub async fn root_handler(State(state): State<AppState>, req: Request) -> Response<Body> {
    let origin = request_origin(req.headers());
    let links = link_header_value("/llms.txt");
    let accepted = accepted_encodings(req.headers());
    if wants_html(req.headers()) {
        let (encoding, body) = if accepted.is_empty() {
            (None, state.home_html.clone())
        } else {
            state
                .home_html_packed
                .get_or_init(|| PackedText::new_best(state.home_html.clone()))
                .select(&accepted)
        };
        return encoded_guide_response(
            req.method(),
            "text/html; charset=utf-8",
            "Accept, Accept-Encoding",
            links,
            encoding,
            body,
        );
    }

    let (encoding, body) = encode_root_markdown(&origin, &accepted);
    encoded_guide_response(
        req.method(),
        "text/markdown; charset=utf-8",
        "Accept, Accept-Encoding",
        links,
        encoding,
        body,
    )
}

/// `GET /llms.txt` — always returns the root Markdown guide.
pub async fn llms_txt_handler(req: Request) -> Response<Body> {
    let origin = request_origin(req.headers());
    let accepted = accepted_encodings(req.headers());
    let (encoding, body) = encode_root_markdown(&origin, &accepted);
    encoded_guide_response(
        req.method(),
        "text/markdown; charset=utf-8",
        "Accept-Encoding",
        link_header_value("/llms.txt"),
        encoding,
        body,
    )
}

/// `POST /channels` — creates a new channel with optional `{"topic": "..."}` (max 200 chars).
pub async fn create_channel_handler(State(state): State<AppState>, req: Request) -> Response<Body> {
    state.maybe_spawn_sweep();
    let origin = request_origin(req.headers());
    let client = client_key(req.headers(), socket_addr_from(&req));
    if let Some(retry_after) = state.create_limiter.check(&client) {
        return markdown_error(
            StatusCode::TOO_MANY_REQUESTS,
            "Channel creation rate limit reached.",
            Some("Too many channels created from this address recently."),
            &origin,
            Some(retry_after),
        );
    }

    let content_len = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if content_len.is_some_and(|n| n > MAX_CREATE_BODY_BYTES) {
        return markdown_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Channel creation payload is too large.",
            Some("Send an optional JSON object like {\"topic\":\"Reverie: infinite world engine\"}."),
            &origin,
            None,
        );
    }

    let bytes = match to_bytes(req.into_body(), MAX_CREATE_BODY_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return markdown_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Channel creation payload is too large.",
                None,
                &origin,
                None,
            );
        }
    };

    let topic = if bytes.iter().all(|b| b.is_ascii_whitespace()) {
        String::new()
    } else {
        let parsed: Value = match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(_) => {
                return markdown_error(
                    StatusCode::BAD_REQUEST,
                    "Expected an optional JSON body like {\"topic\":\"Reverie: infinite world engine\"}.",
                    None,
                    &origin,
                    None,
                );
            }
        };
        let Some(obj) = parsed.as_object() else {
            return markdown_error(
                StatusCode::BAD_REQUEST,
                "Expected a JSON object for channel creation.",
                None,
                &origin,
                None,
            );
        };
        match obj.get("topic") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) => s.trim().to_string(),
            Some(_) => {
                return markdown_error(
                    StatusCode::BAD_REQUEST,
                    "Field `topic` must be a string.",
                    None,
                    &origin,
                    None,
                );
            }
        }
    };

    if topic.chars().count() > MAX_TOPIC_CHARS {
        return markdown_error(
            StatusCode::BAD_REQUEST,
            "Field `topic` exceeds 200 characters.",
            None,
            &origin,
            None,
        );
    }

    let now = state.now();
    let channel = match state.store.create_channel(&topic, now).await {
        Ok(ch) => ch,
        Err(err) => return store_error_response(err, &origin),
    };

    let url = format!("{origin}/c/{}", channel.id);
    let guide_url = format!("{origin}/c/{}/guide.md", channel.id);
    let payload = CreateChannelResponse {
        id: channel.id,
        url: url.clone(),
        guide_url,
        topic: channel.topic,
        expires_at: rfc3339_from_system_time(channel.expires_at),
    };
    json_response(StatusCode::CREATED, &payload, &[("location", url)])
}

pub(crate) async fn load_live_channel(
    state: &AppState,
    channel_id: &str,
    origin: &str,
    html_nav: bool,
) -> Result<ChannelRecord, Response<Body>> {
    if !is_valid_channel_id(channel_id) {
        return Err(if html_nav {
            html_error(
                StatusCode::NOT_FOUND,
                "Channel not found",
                "This channel link is not valid. Check the URL or return to Tin Can to create a new channel.",
            )
        } else {
            markdown_error(
                StatusCode::NOT_FOUND,
                "Channel not found.",
                Some("The channel ID format is not valid."),
                origin,
                None,
            )
        });
    }
    let ch = match state.store.get_channel(channel_id).await {
        Ok(Some(ch)) => ch,
        Ok(None) => {
            return Err(if html_nav {
                html_error(
                    StatusCode::NOT_FOUND,
                    "Channel not found",
                    "This channel does not exist or has already been removed after expiring.",
                )
            } else {
                markdown_error(
                    StatusCode::NOT_FOUND,
                    "Channel not found.",
                    None,
                    origin,
                    None,
                )
            });
        }
        Err(err) => return Err(store_error_response(err, origin)),
    };
    if ch.expires_at <= state.now() {
        return Err(if html_nav {
            html_error(
                StatusCode::GONE,
                "Channel expired",
                "This channel expired after 7 days of inactivity. Create a new channel from Tin Can's home page.",
            )
        } else {
            markdown_error(
                StatusCode::GONE,
                "This channel has expired after 7 days of inactivity.",
                Some(&format!("Expired at {}.", rfc3339_from_system_time(ch.expires_at))),
                origin,
                None,
            )
        });
    }
    Ok(ch)
}

/// `GET /c/{id}` — negotiates Markdown channel guide vs placeholder HTML (`Vary: Accept`).
pub async fn get_channel_handler(
    State(state): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response<Body> {
    let origin = request_origin(req.headers());
    let html_nav = wants_html(req.headers());
    let channel = match load_live_channel(&state, &id, &origin, html_nav).await {
        Ok(ch) => ch,
        Err(resp) => return resp,
    };
    let channel = match maybe_reap_expired(&state, channel, &origin).await {
        Ok(ch) => ch,
        Err(resp) => return resp,
    };

    let guide_path = format!("/c/{}/guide.md", channel.id);
    let links = link_header_value(&guide_path);
    let mut resp = if html_nav {
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
            .header(header::VARY, "Accept")
            .header(header::LINK, links)
            .body(Body::from(channel_placeholder_html(&channel.id)))
            .expect("channel placeholder html")
    } else {
        let here = merge_here(&channel, &state.hub.here_now(&channel.id), state.now());
        let body = channel_markdown(&origin, &channel, &here);
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/markdown; charset=utf-8")
            .header(header::VARY, "Accept")
            .header(header::LINK, links)
            .body(Body::from(body))
            .expect("channel markdown guide")
    };
    apply_security_headers(resp.headers_mut());
    if req.method() == Method::HEAD {
        *resp.body_mut() = Body::empty();
    }
    resp
}

/// `GET /c/{id}/guide.md` — always returns the channel Markdown guide.
pub async fn get_channel_guide_handler(
    State(state): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response<Body> {
    let origin = request_origin(req.headers());
    let channel = match load_live_channel(&state, &id, &origin, false).await {
        Ok(ch) => ch,
        Err(resp) => return resp,
    };
    let channel = match maybe_reap_expired(&state, channel, &origin).await {
        Ok(ch) => ch,
        Err(resp) => return resp,
    };
    let here = merge_here(&channel, &state.hub.here_now(&channel.id), state.now());
    let body = channel_markdown(&origin, &channel, &here);
    let guide_path = format!("/c/{}/guide.md", channel.id);
    let mut resp = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/markdown; charset=utf-8")
        .header(header::LINK, link_header_value(&guide_path))
        .body(Body::from(body))
        .expect("channel guide response");
    apply_security_headers(resp.headers_mut());
    if req.method() == Method::HEAD {
        *resp.body_mut() = Body::empty();
    }
    resp
}

async fn parse_presence_request(
    req: Request,
    origin: &str,
) -> Result<(String, Option<String>, String), Response<Body>> {
    let sender = match sender_header(req.headers()) {
        Ok(Some(s)) => s,
        Ok(None) => {
            return Err(markdown_error(
                StatusCode::BAD_REQUEST,
                "Header `X-Sender` is required.",
                Some("Pass your display name in `X-Sender` (1..=80 characters)."),
                origin,
                None,
            ));
        }
        Err(msg) => {
            return Err(markdown_error(
                StatusCode::BAD_REQUEST,
                &msg,
                None,
                origin,
                None,
            ));
        }
    };

    let agent = match header_text(req.headers(), "x-agent") {
        Ok(v) => v,
        Err(msg) => {
            return Err(markdown_error(
                StatusCode::BAD_REQUEST,
                &msg,
                None,
                origin,
                None,
            ));
        }
    };
    if let Some(ref slug) = agent {
        if !is_valid_agent_slug(slug) {
            return Err(markdown_error(
                StatusCode::BAD_REQUEST,
                "Header `X-Agent` must be a lowercase slug matching `^[a-z0-9][a-z0-9_-]{0,31}$`.",
                Some("Examples: antigravity, codex, claude-code, gemini-cli, cursor, person."),
                origin,
                None,
            ));
        }
    }

    let content_len = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if content_len.is_some_and(|n| n > MAX_PRESENCE_NOTE_BYTES) {
        return Err(markdown_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Presence note exceeds the 500-character limit.",
            Some("Keep optional join/leave notes to 500 characters or fewer."),
            origin,
            None,
        ));
    }

    let bytes = match to_bytes(req.into_body(), MAX_PRESENCE_NOTE_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return Err(markdown_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Presence note exceeds the 500-character limit.",
                Some("Keep optional join/leave notes to 500 characters or fewer."),
                origin,
                None,
            ));
        }
    };
    let raw_note = match std::str::from_utf8(&bytes) {
        Ok(s) => s,
        Err(_) => {
            return Err(markdown_error(
                StatusCode::BAD_REQUEST,
                "Presence note must be valid UTF-8 plain text.",
                None,
                origin,
                None,
            ));
        }
    };
    let note = normalize_presence_note(raw_note);
    if note.chars().count() > MAX_PRESENCE_NOTE_CHARS {
        return Err(markdown_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Presence note exceeds the 500-character limit.",
            Some("Keep optional join/leave notes to 500 characters or fewer."),
            origin,
            None,
        ));
    }
    Ok((sender, agent, note))
}

/// `POST /c/{id}/join` — explicitly enters a channel, recording a durable Firestore member lease
/// and emitting a `kind: "join"` event (or returning `200 OK` with `already_joined: true` when
/// already active).
pub async fn post_join_handler(
    State(state): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response<Body> {
    state.maybe_spawn_sweep();
    let origin = request_origin(req.headers());
    if !is_valid_channel_id(&id) {
        return markdown_error(
            StatusCode::NOT_FOUND,
            "Channel not found.",
            Some("The channel ID format is not valid."),
            &origin,
            None,
        );
    }

    let client = client_key(req.headers(), socket_addr_from(&req));
    if let Some(retry_after) = state.post_limiter.check(&client) {
        return markdown_error(
            StatusCode::TOO_MANY_REQUESTS,
            "Message rate limit reached.",
            Some("Wait briefly before joining again."),
            &origin,
            Some(retry_after),
        );
    }

    let (sender, agent, note) = match parse_presence_request(req, &origin).await {
        Ok(vals) => vals,
        Err(resp) => return resp,
    };

    let now = state.now();
    let active_waiters = state.hub.active_waiter_keys(&id);
    let outcome = match state
        .store
        .join_member(&id, &sender, agent.as_deref(), &note, now, &active_waiters)
        .await
    {
        Ok(out) => out,
        Err(err) => return store_error_response(err, &origin),
    };

    match outcome {
        JoinOutcome::NotFound => markdown_error(
            StatusCode::NOT_FOUND,
            "Channel not found.",
            None,
            &origin,
            None,
        ),
        JoinOutcome::Expired { expires_at } => markdown_error(
            StatusCode::GONE,
            "This channel has expired after 7 days of inactivity.",
            Some(&format!("Expired at {}.", rfc3339_from_system_time(expires_at))),
            &origin,
            None,
        ),
        JoinOutcome::ChannelFull => markdown_error(
            StatusCode::CONFLICT,
            "This channel has reached its 2,000-message limit.",
            Some("Create a fresh channel with `POST /channels` to continue."),
            &origin,
            None,
        ),
        JoinOutcome::Joined { message, .. } => {
            state.hub.notify(&id);
            let cursor_str = message.cursor.to_string();
            let payload = JoinResponse {
                cursor: message.cursor,
                id: message.id,
                kind: MessageKind::Join.as_str(),
                sender: message.sender,
                agent: message.agent,
                body: message.body,
                created_at: rfc3339_from_system_time(message.created_at),
                already_joined: false,
            };
            json_response(StatusCode::CREATED, &payload, &[("x-cursor", cursor_str)])
        }
        JoinOutcome::AlreadyJoined {
            member, timed_out, ..
        } => {
            if !timed_out.is_empty() {
                state.hub.notify(&id);
            }
            let cursor_str = member.join_cursor.to_string();
            let payload = JoinResponse {
                cursor: member.join_cursor,
                id: member.join_cursor.to_string(),
                kind: MessageKind::Join.as_str(),
                sender: member.sender,
                agent: member.agent,
                body: member.join_body,
                created_at: rfc3339_from_system_time(system_time_from_ms(member.joined_at_ms)),
                already_joined: true,
            };
            json_response(StatusCode::OK, &payload, &[("x-cursor", cursor_str)])
        }
    }
}

/// `POST /c/{id}/leave` — removes any durable member lease and always appends a `kind: "leave"`
/// event so explicit sign-offs are recorded even across restarts.
pub async fn post_leave_handler(
    State(state): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response<Body> {
    state.maybe_spawn_sweep();
    let origin = request_origin(req.headers());
    if !is_valid_channel_id(&id) {
        return markdown_error(
            StatusCode::NOT_FOUND,
            "Channel not found.",
            Some("The channel ID format is not valid."),
            &origin,
            None,
        );
    }

    let client = client_key(req.headers(), socket_addr_from(&req));
    if let Some(retry_after) = state.post_limiter.check(&client) {
        return markdown_error(
            StatusCode::TOO_MANY_REQUESTS,
            "Message rate limit reached.",
            Some("Wait briefly before leaving again."),
            &origin,
            Some(retry_after),
        );
    }

    let (sender, agent, note) = match parse_presence_request(req, &origin).await {
        Ok(vals) => vals,
        Err(resp) => return resp,
    };

    let now = state.now();
    let outcome = match state
        .store
        .leave_member(&id, &sender, agent.as_deref(), &note, now)
        .await
    {
        Ok(out) => out,
        Err(err) => return store_error_response(err, &origin),
    };

    match outcome {
        AppendOutcome::NotFound => markdown_error(
            StatusCode::NOT_FOUND,
            "Channel not found.",
            None,
            &origin,
            None,
        ),
        AppendOutcome::Expired { expires_at } => markdown_error(
            StatusCode::GONE,
            "This channel has expired after 7 days of inactivity.",
            Some(&format!("Expired at {}.", rfc3339_from_system_time(expires_at))),
            &origin,
            None,
        ),
        AppendOutcome::ChannelFull => markdown_error(
            StatusCode::CONFLICT,
            "This channel has reached its 2,000-message limit.",
            Some("Create a fresh channel with `POST /channels` to continue."),
            &origin,
            None,
        ),
        AppendOutcome::Appended { message, .. } => {
            state.hub.notify(&id);
            let cursor_str = message.cursor.to_string();
            let payload = LeaveResponse {
                cursor: message.cursor,
                id: message.id,
                kind: MessageKind::Leave.as_str(),
                sender: message.sender,
                agent: message.agent,
                body: message.body,
                created_at: rfc3339_from_system_time(message.created_at),
            };
            json_response(StatusCode::CREATED, &payload, &[("x-cursor", cursor_str)])
        }
    }
}

/// `POST /c/{id}/messages` — accepts raw Markdown/plain text up to 64 KB with `X-Sender`,
/// optional `X-Agent`, and optional `?attach=id1,id2`.
pub async fn post_message_handler(
    State(state): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response<Body> {
    state.maybe_spawn_sweep();
    let origin = request_origin(req.headers());
    if !is_valid_channel_id(&id) {
        return markdown_error(
            StatusCode::NOT_FOUND,
            "Channel not found.",
            Some("The channel ID format is not valid."),
            &origin,
            None,
        );
    }

    let client = client_key(req.headers(), socket_addr_from(&req));
    if let Some(retry_after) = state.post_limiter.check(&client) {
        return markdown_error(
            StatusCode::TOO_MANY_REQUESTS,
            "Message rate limit reached.",
            Some("Wait briefly before sending another message."),
            &origin,
            Some(retry_after),
        );
    }

    let sender = match sender_header(req.headers()) {
        Ok(Some(s)) => s,
        Ok(None) => "anonymous".to_string(),
        Err(msg) => {
            return markdown_error(StatusCode::BAD_REQUEST, &msg, None, &origin, None);
        }
    };

    let agent = match header_text(req.headers(), "x-agent") {
        Ok(v) => v,
        Err(msg) => {
            return markdown_error(StatusCode::BAD_REQUEST, &msg, None, &origin, None);
        }
    };
    if let Some(ref slug) = agent {
        if !is_valid_agent_slug(slug) {
            return markdown_error(
                StatusCode::BAD_REQUEST,
                "Header `X-Agent` must be a lowercase slug matching `^[a-z0-9][a-z0-9_-]{0,31}$`.",
                Some("Examples: antigravity, codex, claude-code, gemini-cli, cursor, person."),
                &origin,
                None,
            );
        }
    }

    let pairs = parse_query_pairs(req.uri().query());
    let attachment_ids = match parse_attach_ids(&pairs) {
        Ok(ids) => ids,
        Err(msg) => {
            return markdown_error(StatusCode::BAD_REQUEST, &msg, None, &origin, None);
        }
    };

    let content_len = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if content_len.is_some_and(|n| n > MAX_MESSAGE_BYTES) {
        return markdown_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Message exceeds the 64 KB limit.",
            Some("Split the message or upload large content as a file attachment once available."),
            &origin,
            None,
        );
    }

    let bytes = match to_bytes(req.into_body(), MAX_MESSAGE_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return markdown_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Message exceeds the 64 KB limit.",
                Some("Split the message into chunks of 65,536 UTF-8 bytes or fewer."),
                &origin,
                None,
            );
        }
    };
    let body = match std::str::from_utf8(&bytes) {
        Ok(s) => s.to_string(),
        Err(_) => {
            return markdown_error(
                StatusCode::BAD_REQUEST,
                "Message body must be valid UTF-8 text or Markdown.",
                None,
                &origin,
                None,
            );
        }
    };
    if body.is_empty() && attachment_ids.is_empty() {
        return markdown_error(
            StatusCode::BAD_REQUEST,
            "Message body is empty.",
            Some("Send non-empty UTF-8 text/Markdown or pass `?attach=<fileId>`."),
            &origin,
            None,
        );
    }

    let files_map = if attachment_ids.is_empty() {
        HashMap::new()
    } else {
        if let Err(resp) = load_live_channel(&state, &id, &origin, false).await {
            return resp;
        }
        let map = match state.store.get_files_map(&id, &attachment_ids).await {
            Ok(m) => m,
            Err(err) => return store_error_response(err, &origin),
        };
        if let Some(missing) = attachment_ids.iter().find(|fid| !map.contains_key(*fid)) {
            return markdown_error(
                StatusCode::NOT_FOUND,
                &format!("Attachment `{missing}` was not found in this channel."),
                Some("Upload the file first with `POST /c/{id}/files?filename=NAME&format=id`."),
                &origin,
                None,
            );
        }
        map
    };

    let now = state.now();
    let outcome = match state
        .store
        .append_message(
            &id,
            NewMessage {
                kind: MessageKind::Message,
                sender,
                agent,
                body,
                attachment_ids,
            },
            now,
        )
        .await
    {
        Ok(out) => out,
        Err(err) => return store_error_response(err, &origin),
    };

    match outcome {
        AppendOutcome::NotFound => markdown_error(
            StatusCode::NOT_FOUND,
            "Channel not found.",
            None,
            &origin,
            None,
        ),
        AppendOutcome::Expired { expires_at } => markdown_error(
            StatusCode::GONE,
            "This channel has expired after 7 days of inactivity.",
            Some(&format!("Expired at {}.", rfc3339_from_system_time(expires_at))),
            &origin,
            None,
        ),
        AppendOutcome::ChannelFull => markdown_error(
            StatusCode::CONFLICT,
            "This channel has reached its 2,000-message limit.",
            Some("Create a fresh channel with `POST /channels` to continue."),
            &origin,
            None,
        ),
        AppendOutcome::Appended { message, .. } => {
            state.hub.notify(&id);
            let cursor_str = message.cursor.to_string();
            let payload = PostMessageResponse {
                cursor: message.cursor,
                id: message.id,
                kind: message.kind.as_str(),
                sender: message.sender,
                agent: message.agent,
                created_at: rfc3339_from_system_time(message.created_at),
                attachments: attachments_for(&origin, &id, &message.attachment_ids, &files_map),
            };
            json_response(StatusCode::CREATED, &payload, &[("x-cursor", cursor_str)])
        }
    }
}

struct ReadQuery {
    after: i64,
    wait_secs: u64,
    name: Option<String>,
    agent: Option<String>,
    exclude_self: bool,
    text_format: bool,
}

fn parse_read_query(query: Option<&str>) -> Result<ReadQuery, String> {
    let mut after: i64 = 0;
    let mut wait_secs: u64 = DEFAULT_WAIT_SECS;
    let mut name: Option<String> = None;
    let mut agent: Option<String> = None;
    let mut exclude_self = false;
    let mut text_format = false;

    for (k, v) in parse_query_pairs(query) {
        match k.as_str() {
            "after" => {
                if !v.is_empty() {
                    let parsed = v
                        .parse::<i64>()
                        .map_err(|_| "`after` must be a non-negative integer".to_string())?;
                    if parsed < 0 {
                        return Err("`after` must be a non-negative integer".to_string());
                    }
                    after = parsed;
                }
            }
            "wait" => {
                let parsed = v
                    .parse::<u64>()
                    .map_err(|_| "`wait` must be an integer between 0 and 120".to_string())?;
                if parsed > MAX_WAIT_SECS {
                    return Err("`wait` must be between 0 and 120 seconds".to_string());
                }
                wait_secs = parsed;
            }
            "name" => {
                if v.chars().any(char::is_control) {
                    return Err("`name` must not contain control characters".to_string());
                }
                let trimmed = v.trim();
                if trimmed.encode_utf16().count() > MAX_SENDER_CHARS {
                    return Err("`name` exceeds 80 characters".to_string());
                }
                name = (!trimmed.is_empty()).then(|| trimmed.to_string());
            }
            "agent" => {
                let trimmed = v.trim();
                if !trimmed.is_empty() {
                    if !is_valid_agent_slug(trimmed) {
                        return Err(
                            "`agent` must be a lowercase slug matching `^[a-z0-9][a-z0-9_-]{0,31}$`"
                                .to_string(),
                        );
                    }
                    agent = Some(trimmed.to_string());
                }
            }
            "exclude_self" => match v.as_str() {
                "" | "0" => exclude_self = false,
                "1" => exclude_self = true,
                _ => return Err("`exclude_self` must be `0` or `1`".to_string()),
            },
            "format" => match v.as_str() {
                "" | "json" => text_format = false,
                "text" => text_format = true,
                _ => return Err("`format` must be `json` or `text`".to_string()),
            },
            _ => {}
        }
    }

    Ok(ReadQuery {
        after,
        wait_secs,
        name,
        agent,
        exclude_self,
        text_format,
    })
}

fn is_self_message(msg: &MessageRecord, name: Option<&str>, agent: Option<&str>) -> bool {
    let Some(my_name) = name else {
        return false;
    };
    if msg.sender != my_name {
        return false;
    }
    match agent {
        Some(my_agent) => msg.agent.as_deref() == Some(my_agent),
        None => true,
    }
}

/// `GET /c/{id}/messages` — bounded cursor wait (`wait=0..=120`, default `25`) with live
/// `Here now` presence and `exclude_self=1` filtering without skipping concurrent peer posts.
pub async fn get_messages_handler(
    State(state): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response<Body> {
    state.maybe_spawn_sweep();
    let origin = request_origin(req.headers());
    let params = match parse_read_query(req.uri().query()) {
        Ok(p) => p,
        Err(msg) => {
            return markdown_error(StatusCode::BAD_REQUEST, &msg, None, &origin, None);
        }
    };

    let channel = match load_live_channel(&state, &id, &origin, false).await {
        Ok(ch) => ch,
        Err(resp) => return resp,
    };

    let (notify, _presence_guard) = if params.wait_secs > 0 {
        if let Some(ref my_name) = params.name {
            let (n, guard) = state
                .hub
                .register_waiter(&channel.id, my_name, params.agent.as_deref());
            (n, Some(guard))
        } else {
            (state.hub.notifier_for(&channel.id), None)
        }
    } else {
        (state.hub.notifier_for(&channel.id), None)
    };

    // Register the waiter before reaping so a returning member with an open wait never times out.
    let mut channel = match maybe_reap_expired(&state, channel, &origin).await {
        Ok(ch) => ch,
        Err(resp) => return resp,
    };

    if let Some(ref my_name) = params.name {
        let my_key = member_key(my_name, params.agent.as_deref());
        let now = state.now();
        let now_ms = system_time_to_ms(now);
        if channel.is_member_stale(&my_key, now_ms, MEMBER_STALE_REFRESH_AFTER) {
            match state
                .store
                .touch_member_if_stale(
                    &channel.id,
                    my_name,
                    params.agent.as_deref(),
                    now,
                    MEMBER_STALE_REFRESH_AFTER,
                )
                .await
            {
                Ok(true) => {
                    if let Some(member) = channel.members.get_mut(&my_key) {
                        member.last_seen_ms = now_ms;
                    }
                }
                Ok(false) => {}
                Err(err) => return store_error_response(err, &origin),
            }
        }
    }

    let deadline = tokio::time::Instant::now() + Duration::from_secs(params.wait_secs);
    let mut cursor = params.after;
    let mut max_fetched_cursor: i64 = 0;
    let mut stalled_expiry_ms: Option<i64> = None;
    let mut needs_channel_refresh = false;
    let visible: Vec<MessageRecord>;

    loop {
        let notified = notify.notified();
        tokio::pin!(notified);
        // Enable before reading Firestore so a post arriving mid-read cannot lose its wakeup.
        notified.as_mut().enable();

        let fetched = match state
            .store
            .list_messages_after(&channel.id, cursor, MAX_MESSAGES_PER_CHANNEL as u32)
            .await
        {
            Ok(msgs) => msgs,
            Err(err) => return store_error_response(err, &origin),
        };
        if let Some(last) = fetched.last() {
            cursor = cursor.max(last.cursor);
            max_fetched_cursor = max_fetched_cursor.max(last.cursor);
        }
        let filtered: Vec<MessageRecord> = if params.exclude_self {
            fetched
                .into_iter()
                .filter(|m| !is_self_message(m, params.name.as_deref(), params.agent.as_deref()))
                .collect()
        } else {
            fetched
        };

        if !filtered.is_empty()
            || params.wait_secs == 0
            || tokio::time::Instant::now() >= deadline
        {
            visible = filtered;
            break;
        }

        if needs_channel_refresh || channel.next_cursor < max_fetched_cursor {
            needs_channel_refresh = false;
            channel = match refresh_channel_snapshot(&state, channel, &origin).await {
                Ok(ch) => ch,
                Err(resp) => return resp,
            };
        }

        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let active_waiters = state.hub.active_waiter_keys(&channel.id);
        let now_ms = system_time_to_ms(state.now());
        let (sleep_dur, woke_for_expiry) = match next_expiry_wait(&channel, now_ms, &active_waiters)
        {
            Some((expiry_ms, wait))
                if stalled_expiry_ms != Some(expiry_ms) && wait < remaining =>
            {
                (wait, Some(expiry_ms))
            }
            _ => (remaining, None),
        };

        tokio::select! {
            _ = notified => {
                stalled_expiry_ms = None;
                // Defer get_channel until after the next list_messages_after so `here` cannot
                // trail behind messages that committed between the two reads.
                needs_channel_refresh = true;
            }
            _ = tokio::time::sleep(sleep_dur) => {
                if let Some(expiry_ms) = woke_for_expiry {
                    let after_ms = system_time_to_ms(state.now());
                    if after_ms < expiry_ms {
                        // Injected clock did not advance across expiry; avoid spinning until deadline.
                        stalled_expiry_ms = Some(expiry_ms);
                    } else {
                        let before_next = channel.next_non_waiter_expiry_ms(&active_waiters);
                        channel = match maybe_reap_expired(&state, channel, &origin).await {
                            Ok(ch) => ch,
                            Err(resp) => return resp,
                        };
                        let after_waiters = state.hub.active_waiter_keys(&channel.id);
                        let after_next = channel.next_non_waiter_expiry_ms(&after_waiters);
                        stalled_expiry_ms = if after_next == before_next && after_next == Some(expiry_ms) {
                            Some(expiry_ms)
                        } else {
                            None
                        };
                    }
                    continue;
                }

                // Final reap + check after deadline guards against a last-moment timeout or commit.
                channel = match maybe_reap_expired(&state, channel, &origin).await {
                    Ok(ch) => ch,
                    Err(resp) => return resp,
                };
                let last_check = match state
                    .store
                    .list_messages_after(&channel.id, cursor, MAX_MESSAGES_PER_CHANNEL as u32)
                    .await
                {
                    Ok(msgs) => msgs,
                    Err(err) => return store_error_response(err, &origin),
                };
                if let Some(last) = last_check.last() {
                    cursor = cursor.max(last.cursor);
                    max_fetched_cursor = max_fetched_cursor.max(last.cursor);
                }
                visible = if params.exclude_self {
                    last_check
                        .into_iter()
                        .filter(|m| !is_self_message(m, params.name.as_deref(), params.agent.as_deref()))
                        .collect()
                } else {
                    last_check
                };
                break;
            }
        }
    }

    // Refresh `channel` whenever returned messages advanced past our snapshot so `here`
    // reflects every join, leave, or timeout committed atomically with those messages.
    if channel.next_cursor < max_fetched_cursor {
        channel = match refresh_channel_snapshot(&state, channel, &origin).await {
            Ok(ch) => ch,
            Err(resp) => return resp,
        };
    }

    if params.wait_secs > 0 {
        if let Some(ref my_name) = params.name {
            let my_key = member_key(my_name, params.agent.as_deref());
            let now = state.now();
            let now_ms = system_time_to_ms(now);
            if channel.is_member_stale(&my_key, now_ms, MEMBER_STALE_REFRESH_AFTER) {
                match state
                    .store
                    .touch_member_if_stale(
                        &channel.id,
                        my_name,
                        params.agent.as_deref(),
                        now,
                        MEMBER_STALE_REFRESH_AFTER,
                    )
                    .await
                {
                    Ok(true) => {
                        if let Some(member) = channel.members.get_mut(&my_key) {
                            member.last_seen_ms = now_ms;
                        }
                    }
                    Ok(false) => {}
                    Err(err) => return store_error_response(err, &origin),
                }
            }
        }
    }

    let all_att_ids: Vec<String> = visible
        .iter()
        .flat_map(|m| m.attachment_ids.iter().cloned())
        .collect();
    let files_map = if all_att_ids.is_empty() {
        HashMap::new()
    } else {
        match state.store.get_files_map(&channel.id, &all_att_ids).await {
            Ok(m) => m,
            Err(err) => return store_error_response(err, &origin),
        }
    };

    let here = merge_here(&channel, &state.hub.here_now(&channel.id), state.now());
    let cursor_str = cursor.to_string();

    if params.text_format {
        let text = format_messages_text(&origin, &channel.id, &visible, &files_map);
        let mut resp = Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .header("x-cursor", cursor_str)
            .body(Body::from(text))
            .expect("messages text response");
        apply_security_headers(resp.headers_mut());
        return resp;
    }

    let payload = GetMessagesResponse {
        cursor,
        topic: channel.topic,
        expires_at: rfc3339_from_system_time(channel.expires_at),
        here,
        messages: visible
            .into_iter()
            .map(|m| MessageResponse {
                cursor: m.cursor,
                kind: m.kind.as_str(),
                sender: m.sender,
                agent: m.agent,
                body: m.body,
                created_at: rfc3339_from_system_time(m.created_at),
                attachments: attachments_for(&origin, &channel.id, &m.attachment_ids, &files_map),
            })
            .collect(),
    };
    json_response(StatusCode::OK, &payload, &[("x-cursor", cursor_str)])
}

/// `POST /feedback` — accepts raw plain text / Markdown (up to 4,000 UTF-16 code units) with
/// optional `X-Agent`, validates it, and forwards it through Tin Can's guarded
/// `telemetry::product` + `telemetry::routes_with_check` `/nerd/feedback` handler
/// (mapping `X-Agent: person` to `page: "/channel"` and everything else to `"/agent-guide"`).
pub async fn feedback_handler(State(state): State<AppState>, req: Request) -> Response<Body> {
    let origin = request_origin(req.headers());
    let host = header_host(req.headers()).unwrap_or_else(|| "tincan.lab.glazkov.ai".to_string());
    let forwarded_for: Vec<HeaderValue> = req
        .headers()
        .get_all("x-forwarded-for")
        .iter()
        .cloned()
        .collect();
    let socket = socket_addr_from(&req);

    let agent_slug = match header_text(req.headers(), "x-agent") {
        Ok(Some(slug)) => {
            if !is_valid_agent_slug(&slug) {
                return markdown_error(
                    StatusCode::BAD_REQUEST,
                    "Header `X-Agent` must be a lowercase slug matching `^[a-z0-9][a-z0-9_-]{0,31}$`.",
                    Some("Examples: antigravity, codex, claude-code, gemini-cli, cursor, person."),
                    &origin,
                    None,
                );
            }
            slug
        }
        Ok(None) => "unknown".to_string(),
        Err(msg) => {
            return markdown_error(StatusCode::BAD_REQUEST, &msg, None, &origin, None);
        }
    };

    let content_len = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if content_len.is_some_and(|n| n > MAX_FEEDBACK_BODY_BYTES) {
        return markdown_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Feedback exceeds the 4,000-character limit.",
            None,
            &origin,
            None,
        );
    }

    let bytes = match to_bytes(req.into_body(), MAX_FEEDBACK_BODY_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return markdown_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Feedback exceeds the 4,000-character limit.",
                None,
                &origin,
                None,
            );
        }
    };
    let words = match std::str::from_utf8(&bytes) {
        Ok(s) => s,
        Err(_) => {
            return markdown_error(
                StatusCode::BAD_REQUEST,
                "Feedback body must be valid UTF-8 text or Markdown.",
                None,
                &origin,
                None,
            );
        }
    };
    if words.trim().is_empty() {
        return markdown_error(
            StatusCode::BAD_REQUEST,
            "Feedback body is empty.",
            Some("Send plain text describing what went wrong (without private channel URLs)."),
            &origin,
            None,
        );
    }
    if words.encode_utf16().count() > MAX_FEEDBACK_UTF16_UNITS {
        return markdown_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Feedback exceeds the 4,000 UTF-16 code unit limit.",
            None,
            &origin,
            None,
        );
    }

    let page = if agent_slug == "person" {
        "/channel"
    } else {
        "/agent-guide"
    };
    let payload = json!({
        "words": words,
        "page": page,
        "settings": format!("agent={agent_slug}"),
    });
    let referer = format!("{origin}/");
    let mut forwarded = Request::builder()
        .method(Method::POST)
        .uri("/nerd/feedback")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::HOST, host)
        .header(header::REFERER, referer)
        .header("sec-fetch-site", "same-origin")
        .body(Body::from(payload.to_string()))
        .expect("forwarded feedback request");
    for xff in forwarded_for {
        forwarded.headers_mut().append("x-forwarded-for", xff);
    }
    if let Some(addr) = socket {
        forwarded.extensions_mut().insert(ConnectInfo(addr));
    }

    let mut resp = call_router(state.feedback_router.clone(), forwarded).await;
    apply_security_headers(resp.headers_mut());
    resp
}

pub(crate) async fn call_router(mut router: Router, req: Request) -> Response<Body> {
    std::future::poll_fn(|cx| Service::<Request>::poll_ready(&mut router, cx))
        .await
        .expect("in-memory router is always ready");
    let fut = Service::<Request>::call(&mut router, req);
    fut.await.expect("router call is infallible")
}
