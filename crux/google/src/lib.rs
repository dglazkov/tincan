//! Crux's shared outbound Google Cloud authentication and generic bounded HTTP retry, timeout,
//! and deadline primitives for Rust (`crux/google`).

use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};

pub mod auth;
pub mod cache;
mod clear_text;
pub mod guard;
#[cfg(feature = "replay")]
pub mod replay;

pub use crate::auth::{TokenProvider, TokenSource};
pub use crate::cache::{Fresh, TokenCache};
pub use crate::guard::{
    is_loopback_authority, normalize_host, redact_body_secrets, refuse_clear_text,
};

/// Default TCP/TLS connect timeout for outbound Google Cloud requests.
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Default per-attempt timeout for unary RPCs and response bodies.
pub const DEFAULT_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(60);

/// Default retry pause schedule (`250ms` before attempt 2, `1s` before attempt 3).
pub const DEFAULT_RETRY_PAUSES: [Duration; 2] =
    [Duration::from_millis(250), Duration::from_millis(1000)];

const RFC3986_UNRESERVED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

static JITTER_SEQ: AtomicU64 = AtomicU64::new(1);

/// Bounded retry policy for idempotent Google Cloud HTTP requests.
///
/// Retries transport/connect/timeout/truncated-body failures and HTTP `408`, `429`, and `5xx`
/// responses, and never a request that could not be built ([`Error::is_unbuilt`]). Defaults to two retry pauses
/// (`[250ms, 1s]`, 3 total attempts).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Total attempts per request (`1` disables retries).
    pub max_attempts: usize,
    /// Base delay before the first retry, doubled exponentially on subsequent retries.
    pub initial_backoff: Duration,
    /// Upper bound on backoff delay between attempts.
    pub max_backoff: Duration,
    /// Applies equal jitter (`[delay/2, delay]`) when `true`.
    pub jitter: bool,
    /// Optional explicit pause schedule overriding exponential backoff when `Some`.
    pub pauses: Option<Vec<Duration>>,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self::from_pauses(DEFAULT_RETRY_PAUSES.to_vec())
    }
}

impl RetryPolicy {
    pub fn new(max_attempts: usize, initial_backoff: Duration, max_backoff: Duration) -> Self {
        Self {
            max_attempts: max_attempts.max(1),
            initial_backoff,
            max_backoff: max_backoff.max(initial_backoff),
            jitter: true,
            pauses: None,
        }
    }

    pub fn from_pauses(pauses: impl Into<Vec<Duration>>) -> Self {
        let pauses = pauses.into();
        let max_backoff = pauses.iter().copied().max().unwrap_or(Duration::ZERO);
        Self {
            max_attempts: pauses.len() + 1,
            initial_backoff: pauses.first().copied().unwrap_or(Duration::ZERO),
            max_backoff,
            jitter: false,
            pauses: Some(pauses),
        }
    }

    pub fn none() -> Self {
        Self {
            max_attempts: 1,
            initial_backoff: Duration::ZERO,
            max_backoff: Duration::ZERO,
            jitter: false,
            pauses: Some(Vec::new()),
        }
    }

    pub fn with_jitter(mut self, jitter: bool) -> Self {
        self.jitter = jitter;
        self
    }

    /// Computes the pause before retry `retry_index` (0-based), respecting `Retry-After` up to
    /// `max_backoff`.
    pub fn delay_for(&self, retry_index: usize, retry_after: Option<Duration>) -> Duration {
        if let Some(pauses) = &self.pauses {
            let base = pauses.get(retry_index).copied().unwrap_or(Duration::ZERO);
            if self.max_backoff.is_zero() {
                return Duration::ZERO;
            }
            return match retry_after {
                Some(ra) => base.max(ra.min(self.max_backoff)),
                None => base,
            };
        }
        let shift = retry_index.min(20) as u32;
        let factor = 1u32 << shift;
        let base = self
            .initial_backoff
            .saturating_mul(factor)
            .min(self.max_backoff);
        let mut delay = if self.jitter {
            Duration::from_nanos(jitter_nanos(base.as_nanos()) as u64)
        } else {
            base
        };
        if let Some(ra) = retry_after {
            delay = delay.max(ra.min(self.max_backoff));
        }
        delay
    }
}

/// Why an outbound Google Cloud HTTP or authentication operation failed.
///
/// Projects match on both variants and on their words, so both stay as they are (crux#856). To tell one `Unreached`
/// from another, ask [`Error::is_timeout`], [`Error::is_network`] and [`Error::is_unbuilt`], not the words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The remote service answered with HTTP status >= 300 and body text.
    Said(u16, String),
    /// Network, configuration, serialization, deadline, or local validation failure.
    Unreached(String),
}

/// What kind of failure an [`Error::Unreached`] is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Timeout,
    Network,
    Unbuilt,
}

/// The words each kind is told by, the first that is found: `Unreached` holds its words alone. They are this crate's
/// own, `store`'s and `gcloud`'s run's, and `reqwest`'s, as [`format_reqwest_error`] writes them. A timeout comes
/// before the network, as `reqwest` says one inside "error sending request". Each holds a space, which no URL does.
/// tests/google/kinds.rs makes each failure for real, so words that change here or in `reqwest` fail it.
const KINDS: [(&str, Kind); 10] = [
    ("builder error", Kind::Unbuilt),
    (" is not a URL: ", Kind::Unbuilt),
    ("// only for 127.0.0.1, ", Kind::Unbuilt),
    ("timed out", Kind::Timeout),
    ("request deadline exceeded", Kind::Timeout),
    ("deadline has elapsed", Kind::Timeout),
    (" gave no token within ", Kind::Timeout),
    ("error sending request", Kind::Network),
    ("request or response body error", Kind::Network),
    ("truncated response body", Kind::Network),
];

impl Error {
    /// Returns the HTTP status code when the remote service answered with an error response.
    pub fn status(&self) -> Option<u16> {
        match self {
            Error::Said(status, _) => Some(*status),
            Error::Unreached(_) => None,
        }
    }

    pub fn is_not_found(&self) -> bool {
        matches!(self, Error::Said(404, _))
    }

    pub fn is_forbidden(&self) -> bool {
        matches!(self, Error::Said(403, _))
    }

    fn kind(&self) -> Option<Kind> {
        let Error::Unreached(why) = self else {
            return None;
        };
        let (_, kind) = KINDS.iter().find(|(words, _)| why.contains(words))?;
        Some(*kind)
    }

    /// Whether time ran out with no whole answer: the call's deadline, one attempt's timeout, or a connection's. The
    /// same may be answered if asked again. A `408` or `504` is an answer, and has a [`Error::status`] instead.
    ///
    /// An `Unreached` is one of this, [`Error::is_network`] and [`Error::is_unbuilt`], or none of them: a sign-in
    /// that failed for another reason, or an answer that is no JSON.
    pub fn is_timeout(&self) -> bool {
        self.kind() == Some(Kind::Timeout)
    }

    /// Whether the network failed before time ran out: no address or connection, or one lost before the whole answer
    /// came. The same may be answered if asked again.
    pub fn is_network(&self) -> bool {
        self.kind() == Some(Kind::Network)
    }

    /// Whether the request could not be built, so nothing was sent: what is no URL, a header no request can hold, or
    /// a credential refused in clear text ([`refuse_clear_text`]). The same fails however often it is asked.
    pub fn is_unbuilt(&self) -> bool {
        self.kind() == Some(Kind::Unbuilt)
    }

    /// Replaces any non-empty secrets (and their percent-encoded and JSON-escaped forms) with
    /// `<redacted>`.
    pub fn redact_secrets(self, secrets: &[&str]) -> Self {
        if secrets.is_empty() {
            return self;
        }
        match self {
            Self::Said(status, said) => Self::Said(status, redact_body_secrets(&said, secrets)),
            Self::Unreached(why) => Self::Unreached(redact_text_secrets(&why, secrets)),
        }
    }
}

/// Replaces any non-empty secrets (and their RFC 3986 percent-encoded forms) with `<redacted>`.
pub fn redact_text_secrets(raw: &str, secrets: &[&str]) -> String {
    let mut out = raw.to_string();
    for secret in secrets {
        let trimmed = secret.trim();
        if trimmed.is_empty() {
            continue;
        }
        out = out.replace(trimmed, "<redacted>");
        let encoded = pct_encode(trimmed);
        if encoded != trimmed {
            out = out.replace(&encoded, "<redacted>");
        }
    }
    out
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Said(status, said) => write!(f, "google returned {status}: {said}"),
            Error::Unreached(why) => write!(f, "google error: {why}"),
        }
    }
}

impl std::error::Error for Error {}

/// Percent-encodes a single URL path segment or query key/value per the RFC 3986 unreserved set.
pub fn pct_encode(input: &str) -> String {
    utf8_percent_encode(input, RFC3986_UNRESERVED).to_string()
}

/// Whole seconds since `UNIX_EPOCH` (returning `0` if `t` is before the epoch).
pub fn unix_seconds(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// Reads an environment variable trimmed of surrounding whitespace, returning `None` if unset or empty.
pub fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Builds a buffered `reqwest::Client` with redirects disabled and the given connect and request timeouts.
pub fn build_http(connect_timeout: Duration, timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(connect_timeout)
        .timeout(timeout)
        .build()
        .expect("reqwest buffered client")
}

fn is_safe_query_key(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().as_str(),
        "alt"
            | "currentdocument.exists"
            | "delimiter"
            | "documentid"
            | "fields"
            | "generation"
            | "ifgenerationmatch"
            | "ifgenerationnotmatch"
            | "ifmetagenerationmatch"
            | "ifmetagenerationnotmatch"
            | "mask.fieldpaths"
            | "maxresults"
            | "name"
            | "orderby"
            | "pagesize"
            | "pagetoken"
            | "prefix"
            | "prettyprint"
            | "showmissing"
            | "updatemask.fieldpaths"
            | "upload_protocol"
            | "uploadtype"
    )
}

fn redact_query(raw_query: &str) -> String {
    raw_query
        .split('&')
        .filter(|part| !part.is_empty())
        .map(|part| match part.split_once('=') {
            Some((k, _)) if is_safe_query_key(k) => part.to_string(),
            Some((k, _)) => format!("{k}=<redacted>"),
            None => "<redacted>".to_string(),
        })
        .collect::<Vec<_>>()
        .join("&")
}

/// Strips userinfo, fragments, and non-allowlisted query parameter values from `url` so
/// URL-carried credentials (`?key=`, `?upload_id=`, `?X-Goog-Signature=`, `?token=`, `user:pass@`)
/// never appear in error messages or logs while structural query parameters like `?pageSize=300`
/// remain readable.
pub(crate) fn redact_url(url: &reqwest::Url) -> String {
    let redacted_query = url.query().map(redact_query);
    if url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && redacted_query.as_deref() == url.query()
    {
        return url.as_str().to_string();
    }
    let mut clean = url.clone();
    let _ = clean.set_username("");
    let _ = clean.set_password(None);
    clean.set_query(None);
    clean.set_fragment(None);
    let mut out = clean.to_string();
    if let Some(q) = redacted_query.filter(|q| !q.is_empty()) {
        out.push('?');
        out.push_str(&q);
    }
    out
}

/// Redacts userinfo, fragments, and non-allowlisted query parameter values from a URL string.
pub(crate) fn redact_url_str(raw: &str) -> String {
    if let Ok(url) = reqwest::Url::parse(raw) {
        return redact_url(&url);
    }
    let without_frag = raw.split('#').next().unwrap_or(raw);
    let (base, query) = match without_frag.split_once('?') {
        Some((b, q)) => (b, Some(q)),
        None => (without_frag, None),
    };
    let clean_base = if let Some((scheme, rest)) = base.split_once("://") {
        let authority_end = rest.find('/').unwrap_or(rest.len());
        let (authority, path) = rest.split_at(authority_end);
        if let Some((_, host)) = authority.rsplit_once('@') {
            format!("{scheme}://{host}{path}")
        } else {
            base.to_string()
        }
    } else {
        base.to_string()
    };
    match query.map(redact_query) {
        Some(q) if !q.is_empty() => format!("{clean_base}?{q}"),
        _ => clean_base,
    }
}

/// Formats a `reqwest::Error` with its full `std::error::Error::source()` chain so transport
/// failures (connect timeouts, closed pooled connections, resets) keep their root cause while
/// redacting URL userinfo, query strings, and fragments.
pub fn format_reqwest_error(err: &reqwest::Error) -> String {
    use std::error::Error as StdError;
    use std::fmt::Write as _;

    let redact = |s: String| -> String {
        if let Some(url) = err.url() {
            let safe = redact_url(url);
            let raw = url.as_str();
            if safe != raw {
                return s.replace(raw, &safe);
            }
        }
        s
    };

    let mut out = redact(err.to_string());
    let mut prev = out.clone();
    let mut cur: Option<&(dyn StdError + 'static)> = err.source();
    while let Some(src) = cur {
        let part = redact(src.to_string());
        if !part.is_empty() && part != prev {
            let _ = write!(out, ": {part}");
            prev = part;
        }
        cur = src.source();
    }
    out
}

/// Returns whether a `reqwest::Error` or any cause in its source chain represents a timeout.
pub fn is_reqwest_timeout(err: &reqwest::Error) -> bool {
    if err.is_timeout() {
        return true;
    }
    let mut cur: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(err);
    while let Some(src) = cur {
        if let Some(io_err) = src.downcast_ref::<std::io::Error>() {
            if io_err.kind() == std::io::ErrorKind::TimedOut {
                return true;
            }
        }
        cur = src.source();
    }
    false
}

/// Returns whether an HTTP status code is transient and safe to retry (`408`, `429`, `500..=599`).
pub fn is_transient_status(status: u16) -> bool {
    matches!(status, 408 | 429 | 500..=599)
}

const ERROR_REASON_MAX_LEN: usize = 200;

/// Summarizes a Google HTTP error body for telemetry without echoing request payloads.
///
/// Extracts Google JSON `/error/status` and call-level `/error/message` only for status
/// `401 | 403 | 404 | 408 | 429 | 500..=599`, collapsed to a single line of at most 200
/// characters so `400` prompt/secret validation payloads never reach logs.
pub fn summarize_http_error_body(http_status: u16, body: &str) -> String {
    let of_the_call = matches!(http_status, 401 | 403 | 404 | 408 | 429 | 500..=599);
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(body) {
        let status_str = val
            .pointer("/error/status")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let msg_str = val
            .pointer("/error/message")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| of_the_call && !s.is_empty());
        let combined = match (status_str, msg_str) {
            (Some(s), Some(m)) => format!("{s}: {m}"),
            (None, Some(m)) => m.to_string(),
            (Some(s), None) => s.to_string(),
            (None, None) => "error body not said".to_string(),
        };
        return clip_single_line(&combined, ERROR_REASON_MAX_LEN);
    }
    if body.trim().is_empty() {
        "empty error body".to_string()
    } else {
        "error body not said".to_string()
    }
}

fn clip_single_line(input: &str, max_chars: usize) -> String {
    let normalized: String = input.split_whitespace().collect::<Vec<_>>().join(" ");
    let total = normalized.chars().count();
    if total <= max_chars {
        return normalized;
    }
    if max_chars <= 3 {
        return normalized.chars().take(max_chars).collect();
    }
    let mut out: String = normalized.chars().take(max_chars - 3).collect();
    out.push_str("...");
    out
}

/// Parses an integer-seconds `Retry-After` header value.
pub fn parse_retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let raw = headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim();
    raw.parse::<u64>().ok().map(Duration::from_secs)
}

/// Parses a `Content-Length` header value into a byte count.
pub fn parse_content_length_header(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
}

fn check_content_length(
    headers: &reqwest::header::HeaderMap,
    actual_len: u64,
) -> Result<(), Error> {
    let encoded = headers
        .get(reqwest::header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| !v.is_empty() && !v.eq_ignore_ascii_case("identity"));
    if !encoded {
        if let Some(expected_len) = parse_content_length_header(headers) {
            if actual_len != expected_len {
                return Err(Error::Unreached(format!(
                    "truncated response body: expected {expected_len} bytes, got {actual_len}"
                )));
            }
        }
    }
    Ok(())
}

/// Executes a single unary HTTP request bounded by `attempt_timeout`, returning status, headers,
/// and buffered body bytes, and verifying `Content-Length` on unencoded `< 300` responses.
pub async fn send_unary_bytes_once(
    attempt_timeout: Duration,
    service: &str,
    req: reqwest::RequestBuilder,
) -> Result<(u16, reqwest::header::HeaderMap, Bytes), Error> {
    let attempt_fut = async {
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
        if status < 300 {
            check_content_length(&headers, bytes.len() as u64)?;
        }
        Ok::<_, Error>((status, headers, bytes))
    };
    tokio::time::timeout(attempt_timeout, attempt_fut)
        .await
        .map_err(|_| {
            Error::Unreached(format!(
                "{service} request timed out after {}ms",
                attempt_timeout.as_millis()
            ))
        })?
}

/// Executes a unary HTTP request with bounded retries according to `retry` and `attempt_timeout`.
pub async fn send_unary_bytes_with_retry<F, Fut>(
    retry: &RetryPolicy,
    attempt_timeout: Duration,
    service: &str,
    make_req: F,
) -> Result<(u16, reqwest::header::HeaderMap, Bytes), Error>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<reqwest::RequestBuilder, Error>>,
{
    send_unary_bytes_inner(retry, attempt_timeout, None, service, make_req).await
}

/// Executes a unary HTTP request with bounded retries while enforcing a whole-call `deadline`
/// across request construction, attempts, and retry pauses. Skips any retry whose pause would
/// reach or pass `deadline`.
pub async fn send_unary_bytes_until<F, Fut>(
    retry: &RetryPolicy,
    attempt_timeout: Duration,
    deadline: tokio::time::Instant,
    service: &str,
    make_req: F,
) -> Result<(u16, reqwest::header::HeaderMap, Bytes), Error>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<reqwest::RequestBuilder, Error>>,
{
    send_unary_bytes_inner(retry, attempt_timeout, Some(deadline), service, make_req).await
}

async fn send_unary_bytes_inner<F, Fut>(
    retry: &RetryPolicy,
    attempt_timeout: Duration,
    deadline: Option<tokio::time::Instant>,
    service: &str,
    mut make_req: F,
) -> Result<(u16, reqwest::header::HeaderMap, Bytes), Error>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<reqwest::RequestBuilder, Error>>,
{
    let max_attempts = retry.max_attempts.max(1);
    let mut attempts = 0usize;

    loop {
        let req = match deadline {
            Some(dl) => {
                let remaining = dl.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    return Err(Error::Unreached(format!(
                        "{service} request deadline exceeded"
                    )));
                }
                tokio::time::timeout(remaining, make_req())
                    .await
                    .map_err(|_| {
                        Error::Unreached(format!("{service} request deadline exceeded"))
                    })??
            }
            None => make_req().await?,
        };
        let effective_timeout = match deadline {
            Some(dl) => {
                let remaining = dl.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    return Err(Error::Unreached(format!(
                        "{service} request deadline exceeded"
                    )));
                }
                attempt_timeout.min(remaining)
            }
            None => attempt_timeout,
        };
        let res = send_unary_bytes_once(effective_timeout, service, req).await;

        let (err, retry_after) = match res {
            Ok((status, headers, bytes)) => {
                if !is_transient_status(status) {
                    return Ok((status, headers, bytes));
                }
                let ra = parse_retry_after(&headers);
                let err = Error::Said(status, String::from_utf8_lossy(&bytes).trim().to_string());
                (err, ra)
            }
            Err(err) => (err, None),
        };

        attempts += 1;
        if attempts >= max_attempts || err.is_unbuilt() {
            return Err(err);
        }
        let delay = retry.delay_for(attempts - 1, retry_after);
        if let Some(dl) = deadline {
            let remaining = dl.saturating_duration_since(tokio::time::Instant::now());
            // Skip sleeping when the pause would leave no time before the deadline.
            if delay >= remaining {
                return Err(err);
            }
        }
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
    }
}

fn jitter_nanos(base_nanos: u128) -> u128 {
    if base_nanos == 0 {
        return 0;
    }
    let now_nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64;
    let seq = JITTER_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut x = now_nanos ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    let half = base_nanos / 2;
    let span = base_nanos - half;
    half + ((x as u128) % (span + 1))
}

#[cfg(test)]
mod tests;
