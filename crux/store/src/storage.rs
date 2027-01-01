//! Cloud Storage REST client: SHA-256 content-addressed write-once uploads, streaming
//! resumable transfers, byte-range reads, authenticated download/metadata/list/delete, bounded
//! retries with backoff/jitter, per-attempt timeouts, and orphan garbage collection.

// arch: client

use std::collections::{BTreeMap, HashSet};
use std::future::Future;
use std::io::SeekFrom;
use std::ops::Range;
use std::path::Path;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use futures_core::Stream;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeek, AsyncSeekExt};

use crate::google_auth::{TokenProvider, TokenSource};
use crate::{
    build_http, env_nonempty, format_reqwest_error, hex_lower, is_reqwest_timeout,
    is_transient_status, parse_content_length_header, parse_retry_after, parse_rfc3339_unix,
    pct_encode, pct_encode_path, send_unary_bytes_once as shared_send_unary_bytes_once,
    send_unary_bytes_with_retry as shared_send_unary_bytes_with_retry, unix_seconds, Error,
};
pub use crate::{
    RetryPolicy, DEFAULT_ATTEMPT_TIMEOUT, DEFAULT_CONNECT_TIMEOUT, DEFAULT_RETRY_PAUSES,
};

/// Default Google Cloud Storage JSON API root.
pub const GCS_API_BASE: &str = "https://storage.googleapis.com";

/// Default prefix for content-addressed SHA-256 blobs.
pub const DEFAULT_BLOB_PREFIX: &str = "blobs";

/// Custom metadata key in which Firebase keeps an object's download tokens, comma-separated.
const DOWNLOAD_TOKENS_KEY: &str = "firebaseStorageDownloadTokens";

/// Default chunk size for GCS resumable uploads (`8 MiB`, a multiple of GCS's `256 KiB` quantum).
pub const DEFAULT_UPLOAD_CHUNK_SIZE: usize = 8 * 1024 * 1024;

/// Write precondition for conditional object uploads via [`Storage::upload_object_if`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expect<'a> {
    /// Object must not exist yet (`ifGenerationMatch=0`).
    Nothing,
    /// Object must currently exist at the given generation (`ifGenerationMatch=<gen>`).
    At(&'a str),
}

impl Expect<'_> {
    fn as_if_generation_match(&self) -> Result<String, Error> {
        match self {
            Expect::Nothing => Ok("0".to_string()),
            Expect::At(gen) => {
                let trimmed = gen.trim();
                if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(Error::Unreached(format!(
                        "invalid expected generation {gen:?}"
                    )));
                }
                Ok(trimmed.to_string())
            }
        }
    }
}

/// Byte range specification for Cloud Storage `Range` reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ByteRange {
    /// Inclusive byte range `[start, end]` (`Range: bytes={start}-{end}`).
    Inclusive { start: u64, end: u64 },
    /// Open-ended range from `start` through the end of the object (`Range: bytes={start}-`).
    From(u64),
    /// Suffix range covering the final `len` bytes (`Range: bytes=-{len}`).
    Suffix(u64),
    /// Invalid/empty range captured during conversion from `std::ops::Range<u64>`.
    Invalid(String),
}

impl From<Range<u64>> for ByteRange {
    fn from(range: Range<u64>) -> Self {
        Self::from_std_range(range)
    }
}

impl ByteRange {
    pub fn from_std_range(range: Range<u64>) -> Self {
        if range.start >= range.end {
            Self::Invalid(format!(
                "invalid byte range {}..{}: start >= end",
                range.start, range.end
            ))
        } else {
            Self::Inclusive {
                start: range.start,
                end: range.end - 1,
            }
        }
    }

    pub fn inclusive(start: u64, end: u64) -> Self {
        Self::Inclusive { start, end }
    }

    pub fn offset_len(offset: u64, len: u64) -> Result<Self, Error> {
        if len == 0 {
            return Err(Error::Unreached(
                "byte range length must be at least 1".into(),
            ));
        }
        let end = offset
            .checked_add(len - 1)
            .ok_or_else(|| Error::Unreached("byte range end overflows u64".into()))?;
        Ok(Self::Inclusive { start: offset, end })
    }

    pub fn from(start: u64) -> Self {
        Self::From(start)
    }

    pub fn suffix(len: u64) -> Self {
        Self::Suffix(len)
    }

    pub fn to_header_value(&self) -> Result<String, Error> {
        match self {
            Self::Inclusive { start, end } => {
                if end < start {
                    return Err(Error::Unreached(format!(
                        "invalid inclusive byte range {start}-{end}: end < start"
                    )));
                }
                Ok(format!("bytes={start}-{end}"))
            }
            Self::From(start) => Ok(format!("bytes={start}-")),
            Self::Suffix(len) => {
                if *len == 0 {
                    return Err(Error::Unreached(
                        "suffix byte range length must be at least 1".into(),
                    ));
                }
                Ok(format!("bytes=-{len}"))
            }
            Self::Invalid(msg) => Err(Error::Unreached(msg.clone())),
        }
    }
}

/// Parsed HTTP `Content-Range` response header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentRange {
    /// Inclusive first byte offset when present (`None` on `bytes */total`).
    pub start: Option<u64>,
    /// Inclusive last byte offset when present (`None` on `bytes */total`).
    pub end: Option<u64>,
    /// Total object size in bytes when reported (`None` for `/*`).
    pub total_size: Option<u64>,
}

impl ContentRange {
    /// Parses an HTTP `Content-Range` header value (`bytes start-end/total` or `bytes */total`).
    pub fn parse(header: &str) -> Option<Self> {
        let trimmed = header.trim();
        let prefix = trimmed.get(..6)?;
        if !prefix.eq_ignore_ascii_case("bytes ") {
            return None;
        }
        let spec = trimmed[6..].trim();
        let (range_part, total_part) = spec.split_once('/')?;
        let total_part = total_part.trim();
        let total_size = if total_part == "*" {
            None
        } else {
            Some(total_part.parse::<u64>().ok()?)
        };
        let range_part = range_part.trim();
        if range_part == "*" {
            return Some(Self {
                start: None,
                end: None,
                total_size,
            });
        }
        let (start_s, end_s) = range_part.split_once('-')?;
        let start = start_s.trim().parse::<u64>().ok()?;
        let end = end_s.trim().parse::<u64>().ok()?;
        if end < start {
            return None;
        }
        Some(Self {
            start: Some(start),
            end: Some(end),
            total_size,
        })
    }

    pub fn byte_span(&self) -> Option<(u64, u64)> {
        self.start.zip(self.end)
    }

    pub fn len(&self) -> Option<u64> {
        self.byte_span()
            .and_then(|(s, e)| e.checked_sub(s)?.checked_add(1))
    }

    pub fn is_empty(&self) -> bool {
        false
    }
}

/// Buffered Cloud Storage download payload paired with HTTP response metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadedBytes {
    pub bytes: Bytes,
    pub content_type: Option<String>,
    pub content_length: Option<u64>,
    pub content_range: Option<ContentRange>,
    pub total_size: Option<u64>,
    pub generation: Option<String>,
    pub etag: Option<String>,
}

type ChunkFuture =
    Pin<Box<dyn Future<Output = (reqwest::Response, Result<Option<Bytes>, Error>)> + Send>>;

enum StreamState {
    Idle(reqwest::Response),
    Reading(ChunkFuture),
    Done,
}

struct ResponseChunkStream {
    read_timeout: Duration,
    state: StreamState,
}

impl Stream for ResponseChunkStream {
    type Item = Result<Bytes, Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = &mut *self;
        loop {
            match std::mem::replace(&mut this.state, StreamState::Done) {
                StreamState::Done => return Poll::Ready(None),
                StreamState::Idle(mut resp) => {
                    let timeout = this.read_timeout;
                    let fut: ChunkFuture = Box::pin(async move {
                        let res = match tokio::time::timeout(timeout, resp.chunk()).await {
                            Ok(Ok(chunk)) => Ok(chunk),
                            Ok(Err(err)) => {
                                let detail = format_reqwest_error(&err);
                                if is_reqwest_timeout(&err) {
                                    Err(Error::Unreached(format!(
                                        "storage stream read timed out after {}ms: {detail}",
                                        timeout.as_millis()
                                    )))
                                } else {
                                    Err(Error::Unreached(detail))
                                }
                            }
                            Err(_) => Err(Error::Unreached(format!(
                                "storage stream read timed out after {}ms",
                                timeout.as_millis()
                            ))),
                        };
                        (resp, res)
                    });
                    this.state = StreamState::Reading(fut);
                }
                StreamState::Reading(mut fut) => match fut.as_mut().poll(cx) {
                    Poll::Pending => {
                        this.state = StreamState::Reading(fut);
                        return Poll::Pending;
                    }
                    Poll::Ready((resp, Ok(Some(chunk)))) => {
                        if chunk.is_empty() {
                            this.state = StreamState::Idle(resp);
                            continue;
                        }
                        this.state = StreamState::Idle(resp);
                        return Poll::Ready(Some(Ok(chunk)));
                    }
                    Poll::Ready((_, Ok(None))) => {
                        this.state = StreamState::Done;
                        return Poll::Ready(None);
                    }
                    Poll::Ready((_, Err(err))) => {
                        this.state = StreamState::Done;
                        return Poll::Ready(Some(Err(err)));
                    }
                },
            }
        }
    }
}

/// Unbuffered streaming Cloud Storage download with HTTP response metadata.
pub struct ByteStream {
    pub len: Option<u64>,
    pub total: Option<u64>,
    pub generation: Option<String>,
    pub content_type: Option<String>,
    pub stream: Pin<Box<dyn Stream<Item = Result<Bytes, Error>> + Send>>,
    content_range: Option<ContentRange>,
    etag: Option<String>,
}

/// Backward-compatible alias for [`ByteStream`].
pub type DownloadStream = ByteStream;

impl std::fmt::Debug for ByteStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ByteStream")
            .field("len", &self.len)
            .field("total", &self.total)
            .field("generation", &self.generation)
            .field("content_type", &self.content_type)
            .field("content_range", &self.content_range)
            .field("etag", &self.etag)
            .finish()
    }
}

impl ByteStream {
    pub fn content_range(&self) -> Option<ContentRange> {
        self.content_range
    }

    pub fn etag(&self) -> Option<&str> {
        self.etag.as_deref()
    }

    /// Reads the next chunk of bytes from the stream, returning `Ok(None)` at EOF.
    pub async fn next_chunk(&mut self) -> Result<Option<Bytes>, Error> {
        std::future::poll_fn(|cx| Pin::new(&mut *self).poll_next(cx))
            .await
            .transpose()
    }

    /// Consumes the stream into a single [`Bytes`] buffer.
    pub async fn collect(mut self) -> Result<Bytes, Error> {
        let cap = self.len.and_then(|n| usize::try_from(n).ok()).unwrap_or(0);
        let mut out = Vec::with_capacity(cap);
        while let Some(chunk) = self.next_chunk().await? {
            out.extend_from_slice(&chunk);
        }
        Ok(Bytes::from(out))
    }

    /// Consumes the stream into a [`DownloadedBytes`] preserving response metadata.
    pub async fn collect_with_metadata(self) -> Result<DownloadedBytes, Error> {
        let content_type = self.content_type.clone();
        let content_length = self.len;
        let content_range = self.content_range;
        let total_size = self.total;
        let generation = self.generation.clone();
        let etag = self.etag.clone();
        let bytes = self.collect().await?;
        Ok(DownloadedBytes {
            bytes,
            content_type,
            content_length,
            content_range,
            total_size,
            generation,
            etag,
        })
    }
}

impl Stream for ByteStream {
    type Item = Result<Bytes, Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.stream.as_mut().poll_next(cx)
    }
}

/// Outcome of a byte-range (`Range`) read from Cloud Storage.
#[derive(Debug)]
pub enum RangeRead<T> {
    /// `206 Partial Content` (or `200 OK` if the server returned the full object).
    Partial(T),
    /// `416 Range Not Satisfiable` with parsed `Content-Range` and total size metadata.
    NotSatisfiable {
        content_range: Option<ContentRange>,
        total_size: Option<u64>,
    },
}

impl<T> RangeRead<T> {
    pub fn is_partial(&self) -> bool {
        matches!(self, Self::Partial(_))
    }

    pub fn is_not_satisfiable(&self) -> bool {
        matches!(self, Self::NotSatisfiable { .. })
    }

    fn map_partial<U>(self, f: impl FnOnce(T) -> U) -> RangeRead<U> {
        match self {
            Self::Partial(inner) => RangeRead::Partial(f(inner)),
            Self::NotSatisfiable {
                content_range,
                total_size,
            } => RangeRead::NotSatisfiable {
                content_range,
                total_size,
            },
        }
    }

    /// Extracts the partial payload or returns `Error::Said(416, ...)` when unsatisfiable.
    pub fn into_partial(self) -> Result<T, Error> {
        match self {
            Self::Partial(inner) => Ok(inner),
            Self::NotSatisfiable { total_size, .. } => {
                let msg = match total_size {
                    Some(total) => format!("requested range not satisfiable (bytes */{total})"),
                    None => "requested range not satisfiable".to_string(),
                };
                Err(Error::Said(416, msg))
            }
        }
    }
}

impl RangeRead<DownloadedBytes> {
    pub fn total_size(&self) -> Option<u64> {
        match self {
            Self::Partial(d) => d.total_size,
            Self::NotSatisfiable { total_size, .. } => *total_size,
        }
    }
}

impl RangeRead<ByteStream> {
    pub fn total_size(&self) -> Option<u64> {
        match self {
            Self::Partial(d) => d.total,
            Self::NotSatisfiable { total_size, .. } => *total_size,
        }
    }
}

/// Metadata of an object stored in Cloud Storage. Its `Debug` says each `metadata` key, and `<redacted>`
/// for the value of `firebaseStorageDownloadTokens`, a permanent download link.
#[derive(Clone, PartialEq, Eq)]
pub struct ObjectMeta {
    pub name: String,
    pub bucket: String,
    pub size: u64,
    pub content_type: String,
    pub generation: String,
    pub etag: String,
    pub md5_hash: Option<String>,
    pub time_created: Option<String>,
    pub updated: Option<String>,
    pub cache_control: Option<String>,
    pub metadata: BTreeMap<String, String>,
}

impl std::fmt::Debug for ObjectMeta {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        struct Metadata<'a>(&'a BTreeMap<String, String>);
        impl std::fmt::Debug for Metadata<'_> {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                let mut map = f.debug_map();
                for (key, value) in self.0 {
                    if key.eq_ignore_ascii_case(DOWNLOAD_TOKENS_KEY) {
                        map.entry(key, &format_args!("<redacted>"));
                    } else {
                        map.entry(key, value);
                    }
                }
                map.finish()
            }
        }
        f.debug_struct("ObjectMeta")
            .field("name", &self.name)
            .field("bucket", &self.bucket)
            .field("size", &self.size)
            .field("content_type", &self.content_type)
            .field("generation", &self.generation)
            .field("etag", &self.etag)
            .field("md5_hash", &self.md5_hash)
            .field("time_created", &self.time_created)
            .field("updated", &self.updated)
            .field("cache_control", &self.cache_control)
            .field("metadata", &Metadata(&self.metadata))
            .finish()
    }
}

impl ObjectMeta {
    /// Parses `timeCreated` (or `updated` fallback) into Unix epoch seconds.
    pub fn time_created_unix(&self) -> Option<u64> {
        self.time_created
            .as_deref()
            .and_then(parse_rfc3339_unix)
            .or_else(|| self.updated.as_deref().and_then(parse_rfc3339_unix))
    }

    pub(crate) fn from_gcs_json(v: &Value) -> ObjectMeta {
        let size = v
            .get("size")
            .and_then(|s| match s {
                Value::String(st) => st.parse::<u64>().ok(),
                Value::Number(n) => n.as_u64(),
                _ => None,
            })
            .unwrap_or(0);
        let mut metadata = BTreeMap::new();
        if let Some(obj) = v.get("metadata").and_then(Value::as_object) {
            for (k, val) in obj {
                if let Some(s) = val.as_str() {
                    metadata.insert(k.clone(), s.to_string());
                } else if !val.is_null() {
                    metadata.insert(k.clone(), val.to_string());
                }
            }
        }
        let str_field = |k: &str| {
            v.get(k)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(String::from)
        };
        ObjectMeta {
            name: str_field("name").unwrap_or_default(),
            bucket: str_field("bucket").unwrap_or_default(),
            size,
            content_type: str_field("contentType")
                .unwrap_or_else(|| "application/octet-stream".to_string()),
            generation: v
                .get("generation")
                .and_then(|g| match g {
                    Value::String(s) => Some(s.clone()),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                })
                .unwrap_or_default(),
            etag: str_field("etag").unwrap_or_default(),
            md5_hash: str_field("md5Hash"),
            time_created: str_field("timeCreated"),
            updated: str_field("updated"),
            cache_control: str_field("cacheControl"),
            metadata,
        }
    }
}

/// Options for uploading a Cloud Storage object.
#[derive(Clone, Debug)]
pub struct UploadOptions {
    pub content_type: String,
    pub cache_control: Option<String>,
    pub metadata: BTreeMap<String, String>,
}

impl Default for UploadOptions {
    fn default() -> Self {
        Self {
            content_type: "application/octet-stream".to_string(),
            cache_control: None,
            metadata: BTreeMap::new(),
        }
    }
}

impl UploadOptions {
    pub fn with_content_type(content_type: impl Into<String>) -> Self {
        Self {
            content_type: content_type.into(),
            ..Default::default()
        }
    }
}

/// Result of a content-addressed SHA-256 write-once upload. Its `Debug` is derived, and says `meta` as
/// [`ObjectMeta`]'s does, with no download token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadedBlob {
    pub object: String,
    pub sha256: String,
    pub content_type: String,
    pub size: u64,
    /// `true` if newly uploaded, `false` if deduplicated against an existing object.
    pub created: bool,
    pub meta: ObjectMeta,
}

/// Summary returned by [`Storage::prune_unreferenced`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PruneReport {
    pub scanned: usize,
    pub deleted: Vec<String>,
    pub kept_live: usize,
    pub kept_grace: usize,
}

/// Authenticated Google Cloud Storage JSON API client.
#[derive(Clone)]
pub struct Storage {
    http: reqwest::Client,
    stream_http: reqwest::Client,
    base: String,
    bucket: String,
    auth: TokenProvider,
    retry: RetryPolicy,
    connect_timeout: Duration,
    attempt_timeout: Duration,
    stream_read_timeout: Option<Duration>,
    upload_chunk_size: usize,
}

impl Storage {
    /// Connects to `FIREBASE_STORAGE_EMULATOR_HOST` (as `Owner`) when set, else production GCS with ADC.
    pub fn new(bucket: impl Into<String>) -> Self {
        let bucket = bucket.into();
        if let Some(host) = env_nonempty("FIREBASE_STORAGE_EMULATOR_HOST") {
            Self::emulator(host, bucket)
        } else {
            Self::google(bucket, TokenSource::Adc)
        }
    }

    /// Connects to a local Storage emulator (`host:port`) with `TokenSource::Owner`.
    pub fn emulator(host: impl Into<String>, bucket: impl Into<String>) -> Self {
        let host = host.into();
        let base = if host.starts_with("http://") || host.starts_with("https://") {
            host.trim_end_matches('/').to_string()
        } else {
            format!("http://{}", host.trim_end_matches('/'))
        };
        Self::with_defaults(base, bucket.into(), TokenSource::Owner)
    }

    /// Connects to production Google Cloud Storage using the given [`TokenSource`].
    pub fn google(bucket: impl Into<String>, source: TokenSource) -> Self {
        Self::with_defaults(GCS_API_BASE.to_string(), bucket.into(), source)
    }

    fn with_defaults(base: String, bucket: String, source: TokenSource) -> Self {
        let connect_timeout = DEFAULT_CONNECT_TIMEOUT;
        let attempt_timeout = DEFAULT_ATTEMPT_TIMEOUT;
        Self {
            http: build_http(connect_timeout, attempt_timeout),
            stream_http: build_stream_http(connect_timeout, attempt_timeout),
            base,
            bucket,
            auth: TokenProvider::new(source),
            retry: RetryPolicy::default(),
            connect_timeout,
            attempt_timeout,
            stream_read_timeout: None,
            upload_chunk_size: DEFAULT_UPLOAD_CHUNK_SIZE,
        }
    }

    pub fn with_auth(mut self, source: TokenSource) -> Self {
        self.auth = TokenProvider::new(source);
        self
    }

    pub fn with_token_provider(mut self, provider: TokenProvider) -> Self {
        self.auth = provider;
        self
    }

    pub fn with_base_url(mut self, base: impl Into<String>) -> Self {
        self.base = base.into().trim_end_matches('/').to_string();
        self
    }

    pub fn with_retry_policy(mut self, mut policy: RetryPolicy) -> Self {
        policy.max_attempts = policy.max_attempts.max(1);
        self.retry = policy;
        self
    }

    /// Sets explicit retry pauses between attempts (e.g. `vec![Duration::ZERO, Duration::ZERO]` in tests).
    pub fn with_retry_pauses(mut self, pauses: impl Into<Vec<Duration>>) -> Self {
        self.retry = RetryPolicy::from_pauses(pauses);
        self
    }

    /// Sets the per-attempt timeout used for unary RPCs, resumable chunks, and response headers.
    pub fn with_attempt_timeout(mut self, timeout: Duration) -> Self {
        let timeout = timeout.max(Duration::from_millis(1));
        self.attempt_timeout = timeout;
        self.http = build_http(self.connect_timeout, self.attempt_timeout);
        self.stream_http = build_stream_http(self.connect_timeout, self.stream_read_timeout());
        self
    }

    /// Alias for [`Storage::with_attempt_timeout`].
    pub fn with_timeout(self, timeout: Duration) -> Self {
        self.with_attempt_timeout(timeout)
    }

    /// Sets the TCP/TLS connect timeout on the underlying HTTP clients.
    pub fn with_connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout.max(Duration::from_millis(1));
        self.http = build_http(self.connect_timeout, self.attempt_timeout);
        self.stream_http = build_stream_http(self.connect_timeout, self.stream_read_timeout());
        self
    }

    /// Sets the per-chunk idle read timeout for streaming downloads/uploads (defaults to `attempt_timeout`).
    pub fn with_stream_read_timeout(mut self, timeout: Duration) -> Self {
        let timeout = timeout.max(Duration::from_millis(1));
        self.stream_read_timeout = Some(timeout);
        self.stream_http = build_stream_http(self.connect_timeout, timeout);
        self
    }

    /// Sets the chunk size (in bytes) for resumable streaming uploads.
    pub fn with_upload_chunk_size(mut self, bytes: usize) -> Self {
        self.upload_chunk_size = bytes.max(1);
        self
    }

    pub fn bucket(&self) -> &str {
        &self.bucket
    }

    pub fn retry_policy(&self) -> &RetryPolicy {
        &self.retry
    }

    pub fn attempt_timeout(&self) -> Duration {
        self.attempt_timeout
    }

    pub fn connect_timeout(&self) -> Duration {
        self.connect_timeout
    }

    pub fn stream_read_timeout(&self) -> Duration {
        self.stream_read_timeout.unwrap_or(self.attempt_timeout)
    }

    pub fn upload_chunk_size(&self) -> usize {
        self.upload_chunk_size
    }

    /// Computes lowercase hex SHA-256 digest for content-addressed storage paths.
    pub fn sha256_hex(bytes: &[u8]) -> String {
        hex_lower(&Sha256::digest(bytes))
    }

    /// Uploads `data` write-once under `blobs/{sha256}` (convenience wrapper around
    /// [`Storage::upload_content_addressed`]).
    pub async fn upload_blob(
        &self,
        data: impl AsRef<[u8]>,
        content_type: impl Into<String>,
    ) -> Result<UploadedBlob, Error> {
        self.upload_content_addressed(
            DEFAULT_BLOB_PREFIX,
            data,
            UploadOptions {
                content_type: content_type.into(),
                cache_control: Some("public, max-age=31536000, immutable".to_string()),
                ..Default::default()
            },
        )
        .await
    }

    /// Content-addressed SHA-256 write-once upload under `{prefix}/{sha256}` (or `{sha256}` when
    /// `prefix` is empty). Skips re-uploading only after verifying an existing object's byte
    /// length and SHA-256 digest match the payload.
    pub async fn upload_content_addressed(
        &self,
        prefix: &str,
        data: impl AsRef<[u8]>,
        opts: UploadOptions,
    ) -> Result<UploadedBlob, Error> {
        let bytes = data.as_ref();
        let sha256 = Self::sha256_hex(bytes);
        let object = content_addressed_object(prefix, &sha256);
        let expected_len = Some(bytes.len() as u64);

        if let Some(existing) = self
            .check_existing_content_addressed(&object, &sha256, expected_len)
            .await?
        {
            return Ok(existing);
        }

        let mut opts = opts;
        opts.metadata
            .entry("sha256".into())
            .or_insert_with(|| sha256.clone());
        let res = if bytes.len() <= DEFAULT_UPLOAD_CHUNK_SIZE {
            self.upload_multipart(&object, bytes, &opts, Some("0"))
                .await
        } else {
            let mut cursor = std::io::Cursor::new(bytes);
            self.upload_resumable(&object, &mut cursor, &opts, Some("0"), None)
                .await
        };
        match res {
            Ok(meta) => Ok(UploadedBlob {
                object,
                sha256,
                content_type: meta.content_type.clone(),
                size: meta.size,
                created: true,
                meta,
            }),
            Err(Error::Said(412, _)) => {
                self.dedup_existing_content_addressed(&object, &sha256, expected_len)
                    .await
            }
            Err(err) => Err(err),
        }
    }

    /// Streams a seekable reader to `{prefix}/{sha256}` via GCS resumable upload without loading
    /// the whole object into memory. Hashes in bounded chunks, verifies any existing object's
    /// byte length and SHA-256 digest before deduplicating, and preserves `ifGenerationMatch=0`
    /// / `412` deduplication semantics.
    pub async fn upload_content_addressed_stream<R>(
        &self,
        prefix: &str,
        mut reader: R,
        opts: UploadOptions,
    ) -> Result<UploadedBlob, Error>
    where
        R: AsyncRead + AsyncSeek + Unpin,
    {
        let start_pos = reader
            .stream_position()
            .await
            .map_err(|e| Error::Unreached(format!("seek position: {e}")))?;
        let (sha256, total_len) = hash_reader(&mut reader).await?;
        let object = content_addressed_object(prefix, &sha256);
        let expected_len = Some(total_len);

        if let Some(existing) = self
            .check_existing_content_addressed(&object, &sha256, expected_len)
            .await?
        {
            return Ok(existing);
        }

        reader
            .seek(SeekFrom::Start(start_pos))
            .await
            .map_err(|e| Error::Unreached(format!("rewind reader: {e}")))?;

        let mut opts = opts;
        opts.metadata
            .entry("sha256".into())
            .or_insert_with(|| sha256.clone());
        match self
            .upload_resumable(&object, &mut reader, &opts, Some("0"), None)
            .await
        {
            Ok(meta) => Ok(UploadedBlob {
                object,
                sha256,
                content_type: meta.content_type.clone(),
                size: meta.size,
                created: true,
                meta,
            }),
            Err(Error::Said(412, _)) => {
                self.dedup_existing_content_addressed(&object, &sha256, expected_len)
                    .await
            }
            Err(err) => Err(err),
        }
    }

    /// Streams a file on disk to `{prefix}/{sha256}` in O(1) memory, computing SHA-256 and
    /// deduplicating via verified content hash and `ifGenerationMatch=0`.
    pub async fn upload_file_content_addressed(
        &self,
        prefix: &str,
        path: impl AsRef<Path>,
        opts: UploadOptions,
    ) -> Result<UploadedBlob, Error> {
        let path_ref = path.as_ref();
        let file = tokio::fs::File::open(path_ref)
            .await
            .map_err(|e| Error::Unreached(format!("open {}: {e}", path_ref.display())))?;
        self.upload_content_addressed_stream(prefix, file, opts)
            .await
    }

    /// Streams a non-seekable reader to `{prefix}/{sha256}` using a caller-supplied SHA-256 digest.
    /// Verifies the digest across any existing object before deduplicating or across the streamed
    /// bytes before finalizing the resumable upload.
    pub async fn upload_content_addressed_with_sha256<R>(
        &self,
        prefix: &str,
        sha256: &str,
        mut reader: R,
        opts: UploadOptions,
    ) -> Result<UploadedBlob, Error>
    where
        R: AsyncRead + Unpin,
    {
        let expected = normalize_sha256(sha256)?;
        let object = content_addressed_object(prefix, &expected);

        if let Some(existing) = self
            .check_existing_content_addressed(&object, &expected, None)
            .await?
        {
            return Ok(existing);
        }

        let mut opts = opts;
        opts.metadata
            .entry("sha256".into())
            .or_insert_with(|| expected.clone());
        match self
            .upload_resumable(&object, &mut reader, &opts, Some("0"), Some(&expected))
            .await
        {
            Ok(meta) => Ok(UploadedBlob {
                object,
                sha256: expected,
                content_type: meta.content_type.clone(),
                size: meta.size,
                created: true,
                meta,
            }),
            Err(Error::Said(412, _)) => {
                self.dedup_existing_content_addressed(&object, &expected, None)
                    .await
            }
            Err(err) => Err(err),
        }
    }

    async fn check_existing_content_addressed(
        &self,
        object: &str,
        expected_sha256: &str,
        expected_size: Option<u64>,
    ) -> Result<Option<UploadedBlob>, Error> {
        match self.metadata(object).await {
            Ok(Some(existing)) => {
                self.verify_existing_content_addressed(
                    object,
                    &existing,
                    expected_sha256,
                    expected_size,
                )
                .await?;
                Ok(Some(UploadedBlob {
                    object: object.to_string(),
                    sha256: expected_sha256.to_string(),
                    content_type: existing.content_type.clone(),
                    size: existing.size,
                    created: false,
                    meta: existing,
                }))
            }
            Ok(None) => Ok(None),
            // Write-only rules (`allow read: if false`) forbid metadata reads; proceed to
            // conditional create (`ifGenerationMatch=0`), which still refuses overwrites.
            Err(err) if err.is_forbidden() => Ok(None),
            Err(err) => Err(err),
        }
    }

    async fn dedup_existing_content_addressed(
        &self,
        object: &str,
        expected_sha256: &str,
        expected_size: Option<u64>,
    ) -> Result<UploadedBlob, Error> {
        let existing = self
            .metadata(object)
            .await?
            .ok_or_else(|| Error::Unreached(format!("missing {object} after 412")))?;
        self.verify_existing_content_addressed(object, &existing, expected_sha256, expected_size)
            .await?;
        Ok(UploadedBlob {
            object: object.to_string(),
            sha256: expected_sha256.to_string(),
            content_type: existing.content_type.clone(),
            size: existing.size,
            created: false,
            meta: existing,
        })
    }

    async fn verify_existing_content_addressed(
        &self,
        object: &str,
        existing: &ObjectMeta,
        expected_sha256: &str,
        expected_size: Option<u64>,
    ) -> Result<(), Error> {
        if let Some(expected_len) = expected_size {
            if existing.size != expected_len {
                return Err(Error::Unreached(format!(
                    "existing object at {object} has size {}, expected {expected_len}",
                    existing.size
                )));
            }
        }
        let gen = existing.generation.trim();
        let generation =
            (!gen.is_empty() && gen.bytes().all(|b| b.is_ascii_digit())).then_some(gen);
        let mut stream = self
            .download_stream_inner(object, None, generation)
            .await?
            .into_partial()?;
        let expected_len = expected_size.unwrap_or(existing.size);
        let mut hasher = Sha256::new();
        let mut actual_len = 0u64;
        while let Some(chunk) = stream.next_chunk().await? {
            actual_len += chunk.len() as u64;
            if actual_len > expected_len {
                return Err(Error::Unreached(format!(
                    "existing object at {object} has byte length at least {actual_len}, expected {expected_len}"
                )));
            }
            hasher.update(&chunk);
        }
        let actual_sha256 = hex_lower(&hasher.finalize());
        if let Some(expected_len) = expected_size {
            if actual_len != expected_len {
                return Err(Error::Unreached(format!(
                    "existing object at {object} has byte length {actual_len}, expected {expected_len}"
                )));
            }
        } else if actual_len != existing.size {
            return Err(Error::Unreached(format!(
                "existing object at {object} has byte length {actual_len}, metadata reported {}",
                existing.size
            )));
        }
        if actual_sha256 != expected_sha256 {
            return Err(Error::Unreached(format!(
                "existing object at {object} has sha256 {actual_sha256}, expected {expected_sha256}"
            )));
        }
        Ok(())
    }

    /// Uploads (or overwrites) an object at an explicit `object` path without blind retries.
    pub async fn upload_object(
        &self,
        object: &str,
        data: impl AsRef<[u8]>,
        opts: UploadOptions,
    ) -> Result<ObjectMeta, Error> {
        let object = clean_object(object)?;
        let bytes = data.as_ref();
        if bytes.len() <= DEFAULT_UPLOAD_CHUNK_SIZE {
            self.upload_multipart(&object, bytes, &opts, None).await
        } else {
            let mut cursor = std::io::Cursor::new(bytes);
            self.upload_resumable(&object, &mut cursor, &opts, None, None)
                .await
        }
    }

    /// Conditionally uploads an object guarded by [`Expect`] (`ifGenerationMatch=0` or
    /// `ifGenerationMatch=<gen>`), returning `Ok(None)` on HTTP `412 Precondition Failed`.
    /// Never blindly retries writes.
    pub async fn upload_object_if(
        &self,
        object: &str,
        data: impl AsRef<[u8]>,
        opts: UploadOptions,
        expect: Expect<'_>,
    ) -> Result<Option<ObjectMeta>, Error> {
        let object = clean_object(object)?;
        let expected_gen = expect.as_if_generation_match()?;
        let bytes = data.as_ref();
        let res = if bytes.len() <= DEFAULT_UPLOAD_CHUNK_SIZE {
            self.upload_multipart(&object, bytes, &opts, Some(&expected_gen))
                .await
        } else {
            let mut cursor = std::io::Cursor::new(bytes);
            self.upload_resumable(&object, &mut cursor, &opts, Some(&expected_gen), None)
                .await
        };
        match res {
            Ok(meta) => Ok(Some(meta)),
            Err(Error::Said(412, _)) => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Streams an object upload via GCS `uploadType=media` without buffering the whole body or
    /// blindly retrying writes.
    pub async fn upload_stream<S, E>(
        &self,
        object: &str,
        len: Option<u64>,
        content_type: impl Into<String>,
        stream: S,
    ) -> Result<ObjectMeta, Error>
    where
        S: Stream<Item = Result<Bytes, E>> + Send + 'static,
        E: Into<Box<dyn std::error::Error + Send + Sync>> + Send + 'static,
    {
        let object = clean_object(object)?;
        let content_type = validate_content_type(&content_type.into())?.to_string();
        let url = format!(
            "{}/upload/storage/v1/b/{}/o?uploadType=media&name={}",
            self.base,
            pct_encode(&self.bucket),
            pct_encode(&object)
        );
        let token = self.auth.bearer_for(&url).await?;
        let mut req = self
            .stream_http
            .post(url)
            .bearer_auth(token)
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .body(reqwest::Body::wrap_stream(stream));
        if let Some(n) = len {
            req = req.header(reqwest::header::CONTENT_LENGTH, n.to_string());
        }
        let resp = req
            .send()
            .await
            .map_err(|e| Error::Unreached(format_reqwest_error(&e)))?;
        let status = resp.status().as_u16();
        let text = tokio::time::timeout(self.attempt_timeout, resp.text())
            .await
            .map_err(|_| {
                Error::Unreached(format!(
                    "storage upload response timed out after {}ms",
                    self.attempt_timeout.as_millis()
                ))
            })?
            .map_err(|e| Error::Unreached(format_reqwest_error(&e)))?;
        if status >= 300 {
            return Err(self.said(status, &text));
        }
        let v: Value = serde_json::from_str(&text)
            .map_err(|e| Error::Unreached(format!("storage upload JSON: {e}")))?;
        Ok(ObjectMeta::from_gcs_json(&v))
    }

    /// Streams an `AsyncRead` upload via GCS resumable uploads (`uploadType=resumable`) in bounded
    /// chunks so large files do not load completely into memory.
    pub async fn upload_resumable_stream<R>(
        &self,
        object: &str,
        mut reader: R,
        opts: UploadOptions,
    ) -> Result<ObjectMeta, Error>
    where
        R: AsyncRead + Unpin,
    {
        let object = clean_object(object)?;
        self.upload_resumable(&object, &mut reader, &opts, None, None)
            .await
    }

    async fn upload_multipart(
        &self,
        object: &str,
        bytes: &[u8],
        opts: &UploadOptions,
        if_generation_match: Option<&str>,
    ) -> Result<ObjectMeta, Error> {
        let content_type = validate_content_type(&opts.content_type)?;
        let meta_json = build_upload_metadata_json(object, opts).to_string();
        let boundary = choose_boundary(&[meta_json.as_bytes(), content_type.as_bytes(), bytes]);

        let mut body = Vec::with_capacity(meta_json.len() + bytes.len() + 256);
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(b"Content-Type: application/json; charset=UTF-8\r\n\r\n");
        body.extend_from_slice(meta_json.as_bytes());
        body.extend_from_slice(format!("\r\n--{boundary}\r\n").as_bytes());
        body.extend_from_slice(format!("Content-Type: {content_type}\r\n\r\n").as_bytes());
        body.extend_from_slice(bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let body = Bytes::from(body);

        let mut url = format!(
            "{}/upload/storage/v1/b/{}/o?uploadType=multipart",
            self.base,
            pct_encode(&self.bucket)
        );
        if let Some(expected_gen) = if_generation_match {
            url.push_str("&ifGenerationMatch=");
            url.push_str(&pct_encode(expected_gen));
        }
        let content_type_hdr = format!("multipart/related; boundary={boundary}");
        let token = self.auth.bearer_for(&url).await?;
        let req = self
            .http
            .post(url)
            .bearer_auth(token)
            .header("content-type", content_type_hdr)
            .body(body);
        let (status, _, bytes) = self.send_unary_bytes_once(req).await?;
        let text = String::from_utf8_lossy(&bytes);

        if status >= 300 {
            return Err(self.said(status, &text));
        }
        let v: Value = serde_json::from_str(&text)
            .map_err(|e| Error::Unreached(format!("storage upload JSON: {e}")))?;
        Ok(ObjectMeta::from_gcs_json(&v))
    }

    async fn upload_resumable<R>(
        &self,
        object: &str,
        reader: &mut R,
        opts: &UploadOptions,
        if_generation_match: Option<&str>,
        expected_sha256: Option<&str>,
    ) -> Result<ObjectMeta, Error>
    where
        R: AsyncRead + Unpin,
    {
        validate_content_type(&opts.content_type)?;
        let session_uri = self
            .start_resumable_session(object, opts, if_generation_match)
            .await?;

        let chunk_size = self.upload_chunk_size;
        let mut carry: Vec<u8> = Vec::new();
        let mut offset: u64 = 0;
        let mut hasher = expected_sha256.map(|_| Sha256::new());

        loop {
            let (chunk, is_final) = read_chunk_with_lookahead(reader, &mut carry, chunk_size)
                .await
                .map_err(|e| Error::Unreached(format!("read upload stream: {e}")))?;
            if let Some(h) = &mut hasher {
                h.update(&chunk);
            }
            if is_final {
                if let (Some(expected), Some(h)) = (expected_sha256, hasher.take()) {
                    let actual = hex_lower(&h.finalize());
                    if actual != expected {
                        self.cancel_resumable_session(&session_uri).await;
                        return Err(Error::Unreached(format!(
                            "sha256 mismatch for {object}: expected {expected}, got {actual}"
                        )));
                    }
                }
            }

            let outcome = self
                .upload_resumable_chunk(&session_uri, &opts.content_type, offset, chunk, is_final)
                .await?;
            match outcome {
                ChunkResult::More(next_offset) => {
                    offset = next_offset;
                    if is_final {
                        return Err(Error::Unreached(
                            "storage resumable upload returned 308 on final chunk".into(),
                        ));
                    }
                }
                ChunkResult::Final(meta) => return Ok(*meta),
            }
        }
    }

    async fn start_resumable_session(
        &self,
        object: &str,
        opts: &UploadOptions,
        if_generation_match: Option<&str>,
    ) -> Result<String, Error> {
        let mut url = format!(
            "{}/upload/storage/v1/b/{}/o?uploadType=resumable&name={}",
            self.base,
            pct_encode(&self.bucket),
            pct_encode(object),
        );
        if let Some(expected_gen) = if_generation_match {
            url.push_str("&ifGenerationMatch=");
            url.push_str(&pct_encode(expected_gen));
        }
        let upload_ct = validate_content_type(&opts.content_type)?.to_string();
        let body = Bytes::from(build_upload_metadata_json(object, opts).to_string());

        let (status, headers, text) =
            if if_generation_match.is_none() || if_generation_match == Some("0") {
                self.send_unary_with_retry(|| {
                    let url = url.clone();
                    let body = body.clone();
                    let upload_ct = upload_ct.clone();
                    async move {
                        let token = self.auth.bearer_for(&url).await?;
                        Ok(self
                            .http
                            .post(url)
                            .bearer_auth(token)
                            .header("content-type", "application/json; charset=UTF-8")
                            .header("x-upload-content-type", upload_ct)
                            .body(body))
                    }
                })
                .await?
            } else {
                let token = self.auth.bearer_for(&url).await?;
                let req = self
                    .http
                    .post(url)
                    .bearer_auth(token)
                    .header("content-type", "application/json; charset=UTF-8")
                    .header("x-upload-content-type", upload_ct)
                    .body(body);
                let (status, headers, bytes) = self.send_unary_bytes_once(req).await?;
                (
                    status,
                    headers,
                    String::from_utf8_lossy(&bytes).into_owned(),
                )
            };

        if status >= 300 {
            return Err(self.said(status, &text));
        }
        let location = headers
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                Error::Unreached("resumable upload start response missing Location header".into())
            })?;
        resolve_location_url(&self.base, location)
    }

    async fn upload_resumable_chunk(
        &self,
        session_uri: &str,
        content_type: &str,
        mut offset: u64,
        mut chunk: Bytes,
        is_final: bool,
    ) -> Result<ChunkResult, Error> {
        let max_attempts = self.retry.max_attempts.max(1);
        let mut attempts = 0usize;

        loop {
            let chunk_end = offset + chunk.len() as u64;
            let content_range = if offset == 0 && chunk.is_empty() && is_final {
                None
            } else {
                let end = chunk_end - 1;
                if is_final {
                    Some(format!("bytes {offset}-{end}/{chunk_end}"))
                } else {
                    Some(format!("bytes {offset}-{end}/*"))
                }
            };

            let req_future = async {
                let token = self.auth.bearer_for(session_uri).await?;
                let mut req = self
                    .http
                    .put(session_uri)
                    .bearer_auth(token)
                    .header("content-type", content_type)
                    .body(chunk.clone());
                if let Some(cr) = &content_range {
                    req = req.header(reqwest::header::CONTENT_RANGE, cr);
                }
                let resp = req
                    .send()
                    .await
                    .map_err(|e| Error::Unreached(format_reqwest_error(&e)))?;
                let status = resp.status().as_u16();
                let headers = resp.headers().clone();
                let bytes = resp
                    .bytes()
                    .await
                    .map_err(|e| Error::Unreached(format_reqwest_error(&e)))?;
                Ok::<_, Error>((status, headers, bytes))
            };

            let result = match tokio::time::timeout(self.attempt_timeout, req_future).await {
                Ok(res) => res,
                Err(_) => Err(Error::Unreached(format!(
                    "storage request timed out after {}ms",
                    self.attempt_timeout.as_millis()
                ))),
            };

            match result {
                Ok((status, _headers, body_bytes)) if status == 200 || status == 201 => {
                    let text = String::from_utf8_lossy(&body_bytes);
                    let v: Value = serde_json::from_str(&text)
                        .map_err(|e| Error::Unreached(format!("storage upload JSON: {e}")))?;
                    return Ok(ChunkResult::Final(Box::new(ObjectMeta::from_gcs_json(&v))));
                }
                Ok((308, headers, _)) => {
                    let committed = match headers
                        .get(reqwest::header::RANGE)
                        .and_then(|v| v.to_str().ok())
                        .and_then(parse_resume_range_end)
                    {
                        Some(end) => end.checked_add(1).ok_or_else(|| {
                            Error::Unreached(format!(
                                "resumable upload Range overflowed at offset {offset}: {end}"
                            ))
                        })?,
                        None => 0,
                    };

                    if committed < offset {
                        return Err(Error::Unreached(format!(
                            "resumable upload regressed from {offset} to {committed}"
                        )));
                    }
                    if committed > chunk_end {
                        return Err(Error::Unreached(format!(
                            "resumable upload acknowledged beyond chunk end: {committed} > {chunk_end}"
                        )));
                    }
                    if committed == chunk_end {
                        return Ok(ChunkResult::More(committed));
                    }
                    if committed > offset {
                        // Server accepted a prefix of this chunk; advance without counting as failure.
                        let consumed = (committed - offset) as usize;
                        chunk = chunk.slice(consumed..);
                        offset = committed;
                        attempts = 0;
                        continue;
                    }

                    // Server acknowledged 0 new bytes of this chunk; treat as transient stall.
                    attempts += 1;
                    if attempts >= max_attempts {
                        return Err(Error::Unreached(format!(
                            "resumable upload made no progress at offset {offset} after {attempts} attempts"
                        )));
                    }
                    let delay = self.retry.delay_for(attempts - 1, None);
                    if !delay.is_zero() {
                        tokio::time::sleep(delay).await;
                    }
                }
                Ok((status, headers, body_bytes)) => {
                    let text = String::from_utf8_lossy(&body_bytes).trim().to_string();
                    let err = self.said(status, &text);
                    if is_transient_status(status) {
                        attempts += 1;
                        if attempts >= max_attempts {
                            return Err(err);
                        }
                        let ra = parse_retry_after(&headers);
                        let delay = self.retry.delay_for(attempts - 1, ra);
                        if !delay.is_zero() {
                            tokio::time::sleep(delay).await;
                        }
                    } else {
                        return Err(err);
                    }
                }
                Err(err) => {
                    attempts += 1;
                    if attempts >= max_attempts {
                        return Err(err);
                    }
                    let delay = self.retry.delay_for(attempts - 1, None);
                    if !delay.is_zero() {
                        tokio::time::sleep(delay).await;
                    }
                }
            }
        }
    }

    async fn cancel_resumable_session(&self, session_uri: &str) {
        if let Ok(token) = self.auth.bearer_for(session_uri).await {
            let _ = tokio::time::timeout(
                self.attempt_timeout,
                self.http.delete(session_uri).bearer_auth(token).send(),
            )
            .await;
        }
    }

    /// Reads object metadata, returning `Ok(None)` when the object does not exist.
    pub async fn metadata(&self, object: &str) -> Result<Option<ObjectMeta>, Error> {
        let object = clean_object(object)?;
        let url = format!(
            "{}/storage/v1/b/{}/o/{}",
            self.base,
            pct_encode(&self.bucket),
            pct_encode(&object)
        );
        let (status, _, text) = self
            .send_unary_with_retry(|| {
                let url = url.clone();
                async move {
                    let token = self.auth.bearer_for(&url).await?;
                    Ok(self.http.get(url).bearer_auth(token))
                }
            })
            .await?;
        if status == 404 {
            return Ok(None);
        }
        if status >= 300 {
            return Err(self.said(status, &text));
        }
        let v: Value = serde_json::from_str(&text)
            .map_err(|e| Error::Unreached(format!("storage metadata JSON: {e}")))?;
        Ok(Some(ObjectMeta::from_gcs_json(&v)))
    }

    /// Removes every Firebase download token from `object`, so that no permanent link
    /// (`?alt=media&token=…`) opens it, and returns its metadata.
    ///
    /// Firebase gives each browser upload a token that skips Storage rules and never expires: call
    /// this on a private upload before anything records it. The rest of its metadata stays, and
    /// signed URLs still open it. Where the object has no token, nothing changes, so a retry is
    /// safe. A missing object is an error, and so is an answer that still lists a token.
    ///
    /// Call it with the server's own account (`TokenSource::Adc`, with `storage.objects.update`),
    /// which Storage rules do not judge.
    pub async fn remove_download_tokens(&self, object: &str) -> Result<ObjectMeta, Error> {
        let object = clean_object(object)?;
        let url = format!(
            "{}/storage/v1/b/{}/o/{}",
            self.base,
            pct_encode(&self.bucket),
            pct_encode(&object)
        );
        let body = json!({ "metadata": { DOWNLOAD_TOKENS_KEY: null } }).to_string();
        let (status, _, text) = self
            .send_unary_with_retry(|| {
                let (url, body) = (url.clone(), body.clone());
                async move {
                    let token = self.auth.bearer_for(&url).await?;
                    Ok(self
                        .http
                        .patch(url)
                        .bearer_auth(token)
                        .header("content-type", "application/json; charset=UTF-8")
                        .body(body))
                }
            })
            .await?;
        if status >= 300 {
            return Err(self.said(status, &text));
        }
        let v: Value = serde_json::from_str(&text)
            .map_err(|e| Error::Unreached(format!("storage metadata JSON: {e}")))?;
        let meta = ObjectMeta::from_gcs_json(&v);
        if meta.name != object {
            return Err(Error::Unreached(format!(
                "removing download tokens of {object}: answered for {:?}",
                meta.name
            )));
        }
        if meta.metadata.contains_key(DOWNLOAD_TOKENS_KEY) {
            return Err(Error::Unreached(format!(
                "{object} still has download tokens after their removal"
            )));
        }
        Ok(meta)
    }

    /// Streams `object` (pinned to `existing.generation` when present) and verifies that its byte
    /// length matches `existing.size` and its SHA-256 digest matches `expected_sha256`.
    ///
    /// Use alongside [`Storage::remove_download_tokens`] before recording a browser-uploaded
    /// content-addressed object, because Storage security rules cannot verify object bytes.
    pub async fn verify_sha256(
        &self,
        object: &str,
        existing: &ObjectMeta,
        expected_sha256: &str,
    ) -> Result<(), Error> {
        let object = clean_object(object)?;
        let expected_sha256 = normalize_sha256(expected_sha256)?;
        if !existing.name.is_empty() && existing.name != object {
            return Err(Error::Unreached(format!(
                "metadata for {:?} does not match object {object}",
                existing.name
            )));
        }
        self.verify_existing_content_addressed(&object, existing, &expected_sha256, None)
            .await
    }

    /// Downloads object bytes via authenticated GCS JSON media endpoint.
    pub async fn download(&self, object: &str) -> Result<Bytes, Error> {
        let (bytes, _) = self.download_with_content_type(object).await?;
        Ok(bytes)
    }

    /// Downloads object bytes along with the `Content-Type` header returned by Cloud Storage.
    pub async fn download_with_content_type(
        &self,
        object: &str,
    ) -> Result<(Bytes, Option<String>), Error> {
        let dl = self
            .download_buffered_inner(object, None, None)
            .await?
            .into_partial()?;
        Ok((dl.bytes, dl.content_type))
    }

    /// Downloads object bytes pinned to a specific GCS `generation`, returning `404` if the live
    /// object has moved or does not exist.
    pub async fn download_at_generation(
        &self,
        object: &str,
        generation: &str,
    ) -> Result<Bytes, Error> {
        let generation = generation.trim();
        if generation.is_empty() || !generation.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::Unreached(format!(
                "invalid object generation {generation:?}"
            )));
        }
        let dl = self
            .download_buffered_inner(object, None, Some(generation))
            .await?
            .into_partial()?;
        Ok(dl.bytes)
    }

    /// Downloads a byte range of an object into memory, accepting either a `Range<u64>` (half-open)
    /// or [`ByteRange`], returning [`RangeRead::Partial`] on `206` (or `200`) and
    /// [`RangeRead::NotSatisfiable`] on `416`.
    pub async fn download_range(
        &self,
        object: &str,
        range: impl Into<ByteRange>,
    ) -> Result<RangeRead<DownloadedBytes>, Error> {
        let range_hdr = range.into().to_header_value()?;
        self.download_buffered_inner(object, Some(range_hdr), None)
            .await
    }

    async fn download_buffered_inner(
        &self,
        object: &str,
        range_hdr: Option<String>,
        generation: Option<&str>,
    ) -> Result<RangeRead<DownloadedBytes>, Error> {
        let object = clean_object(object)?;
        let mut url = format!(
            "{}/storage/v1/b/{}/o/{}?alt=media",
            self.base,
            pct_encode(&self.bucket),
            pct_encode(&object)
        );
        if let Some(gen) = generation {
            url.push_str("&generation=");
            url.push_str(&pct_encode(gen));
        }
        let (status, headers, bytes) = self
            .send_unary_bytes_with_retry(|| {
                let url = url.clone();
                let range_hdr = range_hdr.clone();
                async move {
                    let token = self.auth.bearer_for(&url).await?;
                    let mut req = self.http.get(url).bearer_auth(token);
                    if let Some(rh) = range_hdr {
                        req = req.header(reqwest::header::RANGE, rh);
                    }
                    Ok(req)
                }
            })
            .await?;

        let read = download_headers(status, &headers)
            .map_err(|status| self.said(status, &String::from_utf8_lossy(&bytes)))?;
        Ok(read.map_partial(|h| DownloadedBytes {
            bytes,
            content_type: h.content_type,
            content_length: h.content_length,
            content_range: h.content_range,
            total_size: h.total_size,
            generation: h.generation,
            etag: h.etag,
        }))
    }

    /// Opens an unbuffered streaming download for `object` (optionally constrained to half-open
    /// byte `range`), returning [`ByteStream`]. Handles `206 Partial Content` and surfaces `416`
    /// as `Error::Said(416, ...)`.
    pub async fn download_stream(
        &self,
        object: &str,
        range: Option<Range<u64>>,
    ) -> Result<ByteStream, Error> {
        let range_hdr = match range {
            Some(r) => Some(ByteRange::from_std_range(r).to_header_value()?),
            None => None,
        };
        self.download_stream_inner(object, range_hdr, None)
            .await?
            .into_partial()
    }

    /// Opens an unbuffered streaming download for a [`ByteRange`] of `object`, returning
    /// [`RangeRead::Partial`] on `206` (or `200`) and [`RangeRead::NotSatisfiable`] on `416`.
    pub async fn download_range_stream(
        &self,
        object: &str,
        range: impl Into<ByteRange>,
    ) -> Result<RangeRead<ByteStream>, Error> {
        let range_hdr = range.into().to_header_value()?;
        self.download_stream_inner(object, Some(range_hdr), None)
            .await
    }

    async fn download_stream_inner(
        &self,
        object: &str,
        range_hdr: Option<String>,
        generation: Option<&str>,
    ) -> Result<RangeRead<ByteStream>, Error> {
        let object = clean_object(object)?;
        let mut url = format!(
            "{}/storage/v1/b/{}/o/{}?alt=media",
            self.base,
            pct_encode(&self.bucket),
            pct_encode(&object)
        );
        if let Some(gen) = generation {
            url.push_str("&generation=");
            url.push_str(&pct_encode(gen));
        }
        // Told at once: the loop below tries again after an error, and this one does not pass.
        self.auth.refuse_clear_text(&url)?;
        let max_attempts = self.retry.max_attempts.max(1);
        let mut attempts = 0usize;

        loop {
            let send_fut = async {
                let token = self.auth.bearer_for(&url).await?;
                let mut req = self.stream_http.get(&url).bearer_auth(token);
                if let Some(rh) = &range_hdr {
                    req = req.header(reqwest::header::RANGE, rh);
                }
                req.send()
                    .await
                    .map_err(|e| Error::Unreached(format_reqwest_error(&e)))
            };

            let resp_res = match tokio::time::timeout(self.attempt_timeout, send_fut).await {
                Ok(res) => res,
                Err(_) => Err(Error::Unreached(format!(
                    "storage request timed out after {}ms",
                    self.attempt_timeout.as_millis()
                ))),
            };

            let resp = match resp_res {
                Ok(r) => r,
                Err(err) => {
                    attempts += 1;
                    if attempts >= max_attempts {
                        return Err(err);
                    }
                    let delay = self.retry.delay_for(attempts - 1, None);
                    if !delay.is_zero() {
                        tokio::time::sleep(delay).await;
                    }
                    continue;
                }
            };

            let status = resp.status().as_u16();
            if let Ok(read) = download_headers(status, resp.headers()) {
                return Ok(read.map_partial(|h| ByteStream {
                    len: h.content_length,
                    total: h.total_size,
                    generation: h.generation,
                    content_type: h.content_type,
                    stream: Box::pin(ResponseChunkStream {
                        read_timeout: self.stream_read_timeout(),
                        state: StreamState::Idle(resp),
                    }),
                    content_range: h.content_range,
                    etag: h.etag,
                }));
            }

            let ra = parse_retry_after(resp.headers());
            let body_res = tokio::time::timeout(self.attempt_timeout, resp.text()).await;
            let text = match body_res {
                Ok(Ok(t)) => t.trim().to_string(),
                Ok(Err(e)) => format_reqwest_error(&e),
                Err(_) => "timed out reading error body".to_string(),
            };
            let err = self.said(status, &text);
            if is_transient_status(status) {
                attempts += 1;
                if attempts >= max_attempts {
                    return Err(err);
                }
                let delay = self.retry.delay_for(attempts - 1, ra);
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                continue;
            }
            return Err(err);
        }
    }

    /// Lists all objects under `prefix`, transparently following `nextPageToken`.
    pub async fn list(&self, prefix: &str) -> Result<Vec<ObjectMeta>, Error> {
        let mut out = Vec::new();
        let mut page_token: Option<String> = None;
        loop {
            // The serializer holds a `&dyn Fn` encoder (not `Sync`), so it must be gone before
            // the first `.await` for this future to stay `Send` (crux#628).
            let qs = {
                let mut serializer = form_urlencoded::Serializer::new(String::new());
                if !prefix.is_empty() {
                    serializer.append_pair("prefix", prefix);
                }
                if let Some(tok) = &page_token {
                    serializer.append_pair("pageToken", tok);
                }
                serializer.finish()
            };
            let mut url = format!("{}/storage/v1/b/{}/o", self.base, pct_encode(&self.bucket));
            if !qs.is_empty() {
                url.push('?');
                url.push_str(&qs);
            }
            let (status, _, text) = self
                .send_unary_with_retry(|| {
                    let url = url.clone();
                    async move {
                        let token = self.auth.bearer_for(&url).await?;
                        Ok(self.http.get(url).bearer_auth(token))
                    }
                })
                .await?;
            if status >= 300 {
                return Err(self.said(status, &text));
            }
            let v: Value = serde_json::from_str(&text)
                .map_err(|e| Error::Unreached(format!("storage list JSON: {e}")))?;
            if let Some(items) = v.get("items").and_then(Value::as_array) {
                for item in items {
                    out.push(ObjectMeta::from_gcs_json(item));
                }
            }
            match v
                .get("nextPageToken")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                Some(next) => page_token = Some(next.to_string()),
                None => break,
            }
        }
        Ok(out)
    }

    /// Deletes an object from Cloud Storage without blind retries.
    pub async fn delete(&self, object: &str) -> Result<(), Error> {
        let object = clean_object(object)?;
        let url = format!(
            "{}/storage/v1/b/{}/o/{}",
            self.base,
            pct_encode(&self.bucket),
            pct_encode(&object)
        );
        let token = self.auth.bearer_for(&url).await?;
        let req = self.http.delete(url).bearer_auth(token);
        let (status, _, bytes) = self.send_unary_bytes_once(req).await?;
        if status >= 300 {
            return Err(self.said(status, &String::from_utf8_lossy(&bytes)));
        }
        Ok(())
    }

    /// The error for an answer of `status` and `body`, without the token it may repeat (crux#733).
    fn said(&self, status: u16, body: &str) -> Error {
        self.auth
            .redact(Error::Said(status, body.trim().to_string()))
    }

    async fn send_unary_bytes_once(
        &self,
        req: reqwest::RequestBuilder,
    ) -> Result<(u16, reqwest::header::HeaderMap, Bytes), Error> {
        shared_send_unary_bytes_once(self.attempt_timeout, "storage", req).await
    }

    async fn send_unary_with_retry<F, Fut>(
        &self,
        make_req: F,
    ) -> Result<(u16, reqwest::header::HeaderMap, String), Error>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<reqwest::RequestBuilder, Error>>,
    {
        let (status, headers, bytes) = self.send_unary_bytes_with_retry(make_req).await?;
        Ok((
            status,
            headers,
            String::from_utf8_lossy(&bytes).into_owned(),
        ))
    }

    async fn send_unary_bytes_with_retry<F, Fut>(
        &self,
        make_req: F,
    ) -> Result<(u16, reqwest::header::HeaderMap, Bytes), Error>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<reqwest::RequestBuilder, Error>>,
    {
        shared_send_unary_bytes_with_retry(&self.retry, self.attempt_timeout, "storage", make_req)
            .await
            .map_err(|err| self.auth.redact(err))
    }

    /// Explicit orphan garbage collection: lists objects under `prefix`, keeps anything in
    /// `live_hashes` or newer than `grace_secs` relative to `SystemTime::now()`, and deletes older
    /// unreferenced objects.
    pub async fn prune_unreferenced(
        &self,
        prefix: &str,
        live_hashes: &HashSet<String>,
        grace_secs: u64,
    ) -> Result<PruneReport, Error> {
        self.prune_unreferenced_at(prefix, live_hashes, grace_secs, SystemTime::now())
            .await
    }

    /// Same as [`Storage::prune_unreferenced`], evaluated against an explicit `now` timestamp.
    pub async fn prune_unreferenced_at(
        &self,
        prefix: &str,
        live_hashes: &HashSet<String>,
        grace_secs: u64,
        now: SystemTime,
    ) -> Result<PruneReport, Error> {
        let objects = self.list(prefix).await?;
        let now_secs = unix_seconds(now);
        let mut report = PruneReport {
            scanned: objects.len(),
            ..Default::default()
        };

        for obj in objects {
            let hash = obj.name.rsplit('/').next().unwrap_or(&obj.name);
            if live_hashes.contains(hash) || live_hashes.contains(&obj.name) {
                report.kept_live += 1;
                continue;
            }
            let Some(created_secs) = obj.time_created_unix() else {
                // Keep conservatively if creation timestamp is missing or unparseable.
                report.kept_grace += 1;
                continue;
            };
            let age_secs = now_secs.saturating_sub(created_secs);
            if now_secs < created_secs || age_secs < grace_secs {
                report.kept_grace += 1;
                continue;
            }
            match self.delete(&obj.name).await {
                Ok(()) => report.deleted.push(obj.name),
                Err(err) if err.is_not_found() => {}
                Err(err) => return Err(err),
            }
        }
        Ok(report)
    }

    /// Canonical encoded path segment helper for XML/signed URL paths (`/{bucket}/{object}`).
    pub fn xml_path(&self, object: &str) -> Result<String, Error> {
        let clean = clean_object(object)?;
        Ok(format!(
            "/{}/{}",
            pct_encode(&self.bucket),
            pct_encode_path(&clean)
        ))
    }
}

enum ChunkResult {
    More(u64),
    Final(Box<ObjectMeta>),
}

fn build_stream_http(connect_timeout: Duration, read_timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(connect_timeout)
        .read_timeout(read_timeout)
        .build()
        .expect("reqwest streaming client")
}

struct DownloadHeaders {
    content_type: Option<String>,
    content_length: Option<u64>,
    content_range: Option<ContentRange>,
    total_size: Option<u64>,
    generation: Option<String>,
    etag: Option<String>,
}

// Leave other error bodies to the caller. The buffered reader already has the bytes,
// while the streaming reader must bound the time it spends reading them.
fn download_headers(
    status: u16,
    headers: &reqwest::header::HeaderMap,
) -> Result<RangeRead<DownloadHeaders>, u16> {
    let content_range = parse_content_range_header(headers);
    let total_size = content_range.and_then(|cr| cr.total_size);
    if status == 416 {
        // Content-Length describes the error body, not the object.
        return Ok(RangeRead::NotSatisfiable {
            content_range,
            total_size,
        });
    }
    if status >= 300 {
        return Err(status);
    }

    let content_length = parse_content_length_header(headers);
    Ok(RangeRead::Partial(DownloadHeaders {
        content_type: header_string(headers, reqwest::header::CONTENT_TYPE),
        content_length,
        content_range,
        total_size: total_size.or(content_length),
        generation: header_string(
            headers,
            reqwest::header::HeaderName::from_static("x-goog-generation"),
        ),
        etag: header_string(headers, reqwest::header::ETAG),
    }))
}

fn header_string(
    headers: &reqwest::header::HeaderMap,
    name: reqwest::header::HeaderName,
) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

fn parse_content_range_header(headers: &reqwest::header::HeaderMap) -> Option<ContentRange> {
    headers
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(ContentRange::parse)
}

fn parse_resume_range_end(header: &str) -> Option<u64> {
    let trimmed = header.trim();
    let eq = trimmed.find('=')?;
    let unit = trimmed[..eq].trim();
    if !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (start_s, end_s) = trimmed[eq + 1..].trim().split_once('-')?;
    let start = start_s.trim().parse::<u64>().ok()?;
    let end = end_s.trim().parse::<u64>().ok()?;
    if start != 0 || end < start {
        return None;
    }
    Some(end)
}

fn resolve_location_url(base: &str, location: &str) -> Result<String, Error> {
    if location.chars().any(char::is_control) {
        return Err(Error::Unreached(
            "resumable upload Location header contains control characters".into(),
        ));
    }
    let base_url = reqwest::Url::parse(base)
        .map_err(|e| Error::Unreached(format!("invalid storage base URL {base:?}: {e}")))?;
    let resolved = base_url.join(location).map_err(|e| {
        Error::Unreached(format!(
            "invalid resumable upload Location {location:?}: {e}"
        ))
    })?;
    if !resolved.username().is_empty() || resolved.password().is_some() {
        return Err(Error::Unreached(
            "resumable upload Location must not include userinfo".into(),
        ));
    }
    if resolved.scheme() != base_url.scheme()
        || resolved.host_str() != base_url.host_str()
        || resolved.port_or_known_default() != base_url.port_or_known_default()
    {
        return Err(Error::Unreached(format!(
            "refusing resumable upload Location outside origin {}: {}",
            said_origin(&base_url),
            said_origin(&resolved),
        )));
    }
    Ok(resolved.into())
}

/// A URL's scheme, host and port, for an error. Not `Url::origin`, which before url 2.5.9 calls itself once for each
/// `blob:` a URL begins with, until the stack overflows and the process ends (RUSTSEC-2026-0592).
fn said_origin(url: &reqwest::Url) -> String {
    let port = url.port().map_or(String::new(), |port| format!(":{port}"));
    match url.host_str() {
        Some(host) => format!("{}://{host}{port}", url.scheme()),
        None => format!("{}:", url.scheme()),
    }
}

fn build_upload_metadata_json(object: &str, opts: &UploadOptions) -> Value {
    let mut meta_json = json!({
        "name": object,
        "contentType": opts.content_type,
    });
    if let Some(cc) = &opts.cache_control {
        meta_json["cacheControl"] = json!(cc);
    }
    if !opts.metadata.is_empty() {
        meta_json["metadata"] = json!(opts.metadata);
    }
    meta_json
}

fn content_addressed_object(prefix: &str, sha256: &str) -> String {
    let prefix = prefix.trim().trim_matches('/');
    if prefix.is_empty() {
        sha256.to_string()
    } else {
        format!("{prefix}/{sha256}")
    }
}

fn normalize_sha256(sha256: &str) -> Result<String, Error> {
    let trimmed = sha256.trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Unreached(format!(
            "invalid sha256 digest {sha256:?}"
        )));
    }
    Ok(trimmed.to_ascii_lowercase())
}

async fn hash_reader<R: AsyncRead + Unpin>(reader: &mut R) -> Result<(String, u64), Error> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader
            .read(&mut buf)
            .await
            .map_err(|e| Error::Unreached(format!("hash reader: {e}")))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((hex_lower(&hasher.finalize()), total))
}

/// Reads up to `chunk_size` bytes plus a 1-byte lookahead so callers know whether this chunk is
/// the final one without sending an extra empty finalization request.
async fn read_chunk_with_lookahead<R: AsyncRead + Unpin>(
    reader: &mut R,
    carry: &mut Vec<u8>,
    chunk_size: usize,
) -> std::io::Result<(Bytes, bool)> {
    let target = chunk_size + 1;
    let mut buf = Vec::with_capacity(target.min(64 * 1024).max(carry.len()));
    buf.append(carry);

    let mut scratch = vec![0u8; chunk_size.clamp(1, 64 * 1024)];
    while buf.len() < target {
        let want = (target - buf.len()).min(scratch.len());
        let n = reader.read(&mut scratch[..want]).await?;
        if n == 0 {
            return Ok((Bytes::from(buf), true));
        }
        buf.extend_from_slice(&scratch[..n]);
    }

    *carry = buf.split_off(chunk_size);
    Ok((Bytes::from(buf), false))
}

/// Refuses, rather than trims, an object name that is not as it stands (`crate::object_name_as_it_stands`), so
/// no step here renames an object after a caller judged it (`crux#657`).
fn clean_object(object: &str) -> Result<String, Error> {
    if !crate::object_name_as_it_stands(object) {
        return Err(Error::Unreached(format!("invalid object path {object:?}")));
    }
    Ok(object.to_string())
}

fn validate_content_type(content_type: &str) -> Result<&str, Error> {
    let trimmed = content_type.trim();
    if trimmed.is_empty()
        || trimmed.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0)
        || reqwest::header::HeaderValue::from_str(trimmed).is_err()
    {
        return Err(Error::Unreached(format!(
            "invalid content type {content_type:?}"
        )));
    }
    Ok(trimmed)
}

fn choose_boundary(parts: &[&[u8]]) -> String {
    for n in 0u64.. {
        let candidate = format!("crux-store-boundary-{n:08x}");
        let needle = format!("--{candidate}");
        let needle_bytes = needle.as_bytes();
        if !parts
            .iter()
            .any(|bytes| bytes.windows(needle_bytes.len()).any(|w| w == needle_bytes))
        {
            return candidate;
        }
    }
    unreachable!()
}
