//! Crux's Rust store client (`crux/store`) for reactive Firestore + Cloud Storage apps.
//!
//! Provides:
//! - [`Firestore`]: Firestore REST client with typed get/list/query/set/patch/delete and optimistic
//!   transactions (`updateTime` preconditions with bounded retry on `ABORTED`,
//!   `FAILED_PRECONDITION`, and `ALREADY_EXISTS`).
//! - [`Storage`]: Cloud Storage client with SHA-256 content-addressed write-once uploads
//!   (`blobs/{sha256}` or caller prefix), authenticated download/metadata/list/delete, and
//!   [`Storage::prune_unreferenced`] orphan garbage collection respecting a grace window.
//! - [`SignedUrlMinter`]: GCS V4 Signed URL minter (15-minute default, 60-minute hard cap) using
//!   IAM Credentials `signBlob` on Cloud Run or local HMAC-SHA256 when
//!   `FIREBASE_STORAGE_EMULATOR_HOST` is set.
//! - Axum route helpers: [`media_url_router`] / [`handle_media_url`] for Firebase-authenticated
//!   private media signed URLs and [`sandbox_router`] for `Host`-verified `/v/{pass}/{*file}`
//!   HTML sandboxes.

// arch: client

use std::future::Future;
use std::time::Duration;

use bytes::Bytes;

pub mod firestore;
pub mod google_auth;
pub mod routes;
pub mod signed_url;
pub mod storage;

pub use crate::firestore::{
    from_firestore_value, to_firestore_timestamp, to_firestore_value, CommitResult, Doc, Document,
    Firestore, ListOptions, ListPage, Precondition, Query, Tx, WriteOp, WriteOptions, WriteResult,
    DEFAULT_TX_ATTEMPTS,
};
pub use crate::google_auth::{emulator_id_token, unsigned_jwt, TokenProvider, TokenSource};
pub use crate::routes::{
    handle_media_url, media_url_router, new_sandbox_pass_name, sandbox_router, ForwardedHostTrust,
    MediaAccess, MediaAccessError, MediaAccessRequest, SandboxConfig, SignedMediaResponse,
    MAX_SANDBOX_PASS_TTL,
};
pub use crate::signed_url::{
    SignedUrl, SignedUrlMinter, DEFAULT_SIGNED_URL_TTL, MAX_SIGNED_URL_TTL,
};
pub use crate::storage::{
    ByteRange, ByteStream, ContentRange, DownloadStream, DownloadedBytes, Expect, ObjectMeta,
    PruneReport, RangeRead, Storage, UploadOptions, UploadedBlob, DEFAULT_BLOB_PREFIX,
    DEFAULT_UPLOAD_CHUNK_SIZE, GCS_API_BASE,
};
pub use google::{
    RetryPolicy, DEFAULT_ATTEMPT_TIMEOUT, DEFAULT_CONNECT_TIMEOUT, DEFAULT_RETRY_PAUSES,
};

pub(crate) use google::{
    build_http, env_nonempty, format_reqwest_error, is_reqwest_timeout, is_transient_status,
    parse_content_length_header, parse_retry_after, pct_encode, unix_seconds,
};

/// Why a store, storage, or signing operation failed.
#[derive(Debug)]
pub enum Error {
    /// The remote service answered with HTTP status >= 300 and body text.
    Said(u16, String),
    /// Network, configuration, serialization, or local validation failure.
    Unreached(String),
}

impl Error {
    /// Whether an optimistic transaction failed due to a concurrent write conflict
    /// (`ABORTED`, `FAILED_PRECONDITION`, or `ALREADY_EXISTS`) and may be retried.
    pub fn lost(&self) -> bool {
        matches!(
            self,
            Error::Said(400 | 409 | 412, said)
                if said.contains("ABORTED")
                    || said.contains("FAILED_PRECONDITION")
                    || said.contains("ALREADY_EXISTS")
        )
    }

    pub fn is_not_found(&self) -> bool {
        matches!(self, Error::Said(404, _))
    }

    pub fn is_forbidden(&self) -> bool {
        matches!(self, Error::Said(403, _))
    }

    pub fn is_range_not_satisfiable(&self) -> bool {
        matches!(self, Error::Said(416, _))
    }

    /// Without `secrets`, by `google`'s one redactor (crux#733).
    pub(crate) fn redact_secrets(self, secrets: &[&str]) -> Self {
        self.into_google().redact_secrets(secrets).into()
    }

    /// As `google`'s shared code and its token cache tell it: the same two shapes, so the trip
    /// there and back keeps every error whole.
    pub(crate) fn into_google(self) -> google::Error {
        match self {
            Error::Said(status, said) => google::Error::Said(status, said),
            Error::Unreached(why) => google::Error::Unreached(why),
        }
    }
}

impl From<google::Error> for Error {
    fn from(err: google::Error) -> Self {
        match err {
            google::Error::Said(status, said) => Error::Said(status, said),
            google::Error::Unreached(why) => Error::Unreached(why),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Said(status, said) => write!(f, "store returned {status}: {said}"),
            Error::Unreached(why) => write!(f, "store error: {why}"),
        }
    }
}

impl std::error::Error for Error {}

/// Whether `name` is an object name as it stands: non-empty, no leading `/`, no `\` or NUL, and every
/// `/`-separated segment non-empty, not `.` or `..`, and not beginning or ending with whitespace as
/// `char::is_whitespace` has it. Inner spaces (`a b/c d.png`) are kept. Nothing here trims: a name a later
/// step would have changed is refused, so the name judged is the name used (`crux#657`).
pub(crate) fn object_name_as_it_stands(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('/')
        && !name.contains('\\')
        && !name.contains('\0')
        && name.split('/').all(|seg| {
            !seg.is_empty()
                && seg != "."
                && seg != ".."
                && !seg.starts_with(char::is_whitespace)
                && !seg.ends_with(char::is_whitespace)
        })
}

/// Percent-encodes an object path while preserving `/` separators.
pub(crate) fn pct_encode_path(path: &str) -> String {
    path.trim_start_matches('/')
        .split('/')
        .map(pct_encode)
        .collect::<Vec<_>>()
        .join("/")
}

pub(crate) fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Splits Unix seconds into `(year, month, day, hour, minute, second)` in UTC.
pub(crate) fn utc_parts(secs: u64) -> (i64, i64, i64, u64, u64, u64) {
    let (days, rest) = ((secs / 86400) as i64, secs % 86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day, rest / 3600, rest % 3600 / 60, rest % 60)
}

/// Formats Unix seconds as `YYYY-MM-DDTHH:MM:SSZ`.
pub(crate) fn rfc3339_utc(secs: u64) -> String {
    let (y, m, d, hh, mm, ss) = utc_parts(secs);
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

fn parse_fixed_digits(s: &str, len: usize) -> Option<i64> {
    (s.len() == len && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

fn days_in_month(year: i64, month: i64) -> Option<i64> {
    let is_leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
    Some(match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap {
                29
            } else {
                28
            }
        }
        _ => return None,
    })
}

/// Parses an RFC 3339 UTC timestamp (`YYYY-MM-DDTHH:MM:SS[.fff]Z` or `+00:00`) into Unix seconds.
pub(crate) fn parse_rfc3339_unix(s: &str) -> Option<u64> {
    let s = s.trim();
    let base = s
        .strip_suffix('Z')
        .or_else(|| s.strip_suffix('z'))
        .or_else(|| s.strip_suffix("+00:00"))
        .or_else(|| s.strip_suffix("-00:00"))?;
    let (date_part, time_part) = base.split_once('T')?;
    let time_main = match time_part.split_once('.') {
        Some((main, frac)) => {
            if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            main
        }
        None => time_part,
    };
    let mut d_parts = date_part.split('-');
    let year = parse_fixed_digits(d_parts.next()?, 4)?;
    let month = parse_fixed_digits(d_parts.next()?, 2)?;
    let day = parse_fixed_digits(d_parts.next()?, 2)?;
    if d_parts.next().is_some() {
        return None;
    }
    let mut t_parts = time_main.split(':');
    let hh = parse_fixed_digits(t_parts.next()?, 2)?;
    let mm = parse_fixed_digits(t_parts.next()?, 2)?;
    let ss = parse_fixed_digits(t_parts.next()?, 2)?;
    if t_parts.next().is_some() {
        return None;
    }
    let max_day = days_in_month(year, month)?;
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
    let days = era
        .checked_mul(146097)?
        .checked_add(doe)?
        .checked_sub(719468)?;
    let secs = days
        .checked_mul(86400)?
        .checked_add(hh * 3600 + mm * 60 + ss)?;
    u64::try_from(secs).ok()
}

pub(crate) async fn send_unary_bytes_once(
    attempt_timeout: Duration,
    service: &str,
    req: reqwest::RequestBuilder,
) -> Result<(u16, reqwest::header::HeaderMap, Bytes), Error> {
    Ok(google::send_unary_bytes_once(attempt_timeout, service, req).await?)
}

pub(crate) async fn send_unary_bytes_with_retry<F, Fut>(
    retry: &RetryPolicy,
    attempt_timeout: Duration,
    service: &str,
    mut make_req: F,
) -> Result<(u16, reqwest::header::HeaderMap, Bytes), Error>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<reqwest::RequestBuilder, Error>>,
{
    Ok(
        google::send_unary_bytes_with_retry(retry, attempt_timeout, service, || {
            let fut = make_req();
            async move { fut.await.map_err(Error::into_google) }
        })
        .await?,
    )
}

#[cfg(test)]
mod tests;
