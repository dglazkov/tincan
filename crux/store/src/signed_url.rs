//! Google Cloud Storage V4 Signed URL minter.
//!
//! - Production (Cloud Run / ADC): mints short-lived `GOOG4-RSA-SHA256` V4 signed URLs via
//!   IAM Credentials `projects/-/serviceAccounts/{email}:signBlob` (no static JSON private keys).
//! - Local emulator (`FIREBASE_STORAGE_EMULATOR_HOST`): mints `GOOG4-HMAC-SHA256` V4 signed URLs
//!   automatically verified by `firestore-emulator` (`STORAGE_EMULATOR_SIGNING_KEY` or default key).
//! - Enforces short lifetimes: defaults to 15 minutes ([`DEFAULT_SIGNED_URL_TTL`]) and caps every
//!   signed URL at 60 minutes ([`MAX_SIGNED_URL_TTL`]).

// arch: client

use std::time::{Duration, SystemTime};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::google_auth::{TokenProvider, TokenSource, DEFAULT_IAM_BASE};
use crate::{
    build_http, env_nonempty, format_reqwest_error, hex_lower, pct_encode, pct_encode_path,
    rfc3339_utc, unix_seconds, utc_parts, Error, DEFAULT_CONNECT_TIMEOUT,
};

/// Default Cloud Storage V4 signed URL lifetime: 15 minutes.
pub const DEFAULT_SIGNED_URL_TTL: Duration = Duration::from_secs(15 * 60);

/// Hard upper bound for Cloud Storage V4 signed URL lifetimes: 60 minutes.
pub const MAX_SIGNED_URL_TTL: Duration = Duration::from_secs(60 * 60);

const DEFAULT_EMULATOR_SIGNING_KEY: &str = "firestore-emulator-local-signing-key";
const GCS_XML_HOST: &str = "storage.googleapis.com";

/// Minted signed URL paired with its RFC 3339 UTC expiration timestamp. Its `Debug` says the URL with
/// `X-Goog-Signature=<redacted>`: the signature makes the URL a working link until it expires.
#[derive(Clone, PartialEq, Eq)]
pub struct SignedUrl {
    pub url: String,
    pub expires_at: String,
    pub expires_at_unix: u64,
}

impl std::fmt::Debug for SignedUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignedUrl")
            .field("url", &UnsignedUrl(&self.url))
            .field("expires_at", &self.expires_at)
            .field("expires_at_unix", &self.expires_at_unix)
            .finish()
    }
}

/// A signed URL as `Debug` may say it: each `X-Goog-Signature` query value (its name in any case)
/// written `<redacted>`, the rest as it is, quoted as a string's `Debug` quotes it.
pub(crate) struct UnsignedUrl<'a>(pub(crate) &'a str);

impl std::fmt::Debug for UnsignedUrl<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (before, fragment) = match self.0.split_once('#') {
            Some((before, fragment)) => (before, Some(fragment)),
            None => (self.0, None),
        };
        let mut said = String::with_capacity(self.0.len());
        match before.split_once('?') {
            None => said.push_str(before),
            Some((base, query)) => {
                said.push_str(base);
                said.push('?');
                for (i, pair) in query.split('&').enumerate() {
                    if i > 0 {
                        said.push('&');
                    }
                    let name = pair.split_once('=').map_or(pair, |(name, _)| name);
                    if name.eq_ignore_ascii_case("X-Goog-Signature") {
                        said.push_str(name);
                        said.push_str("=<redacted>");
                    } else {
                        said.push_str(pair);
                    }
                }
            }
        }
        if let Some(fragment) = fragment {
            said.push('#');
            said.push_str(fragment);
        }
        std::fmt::Debug::fmt(&said, f)
    }
}

#[derive(Clone)]
enum SignerMode {
    Emulator {
        host: String,
        signing_key: String,
    },
    IamSignBlob {
        auth: Box<TokenProvider>,
        iam_base: String,
    },
}

/// Mints short-lived V4 Signed URLs for Cloud Storage objects.
#[derive(Clone)]
pub struct SignedUrlMinter {
    bucket: String,
    mode: SignerMode,
    http: reqwest::Client,
}

impl SignedUrlMinter {
    /// Creates a minter targeting `FIREBASE_STORAGE_EMULATOR_HOST` when set, else Cloud Run IAM `signBlob`.
    pub fn new(bucket: impl Into<String>) -> Self {
        let bucket = bucket.into();
        if let Some(host) = env_nonempty("FIREBASE_STORAGE_EMULATOR_HOST") {
            Self::emulator(host, bucket)
        } else {
            Self::iam(bucket, TokenProvider::new(TokenSource::Adc))
        }
    }

    /// Creates a minter that signs local V4 HMAC-SHA256 URLs for `host`.
    pub fn emulator(host: impl Into<String>, bucket: impl Into<String>) -> Self {
        let host = host
            .into()
            .trim()
            .trim_start_matches("http://")
            .trim_start_matches("https://")
            .trim_end_matches('/')
            .to_string();
        let signing_key = env_nonempty("STORAGE_EMULATOR_SIGNING_KEY")
            .unwrap_or_else(|| DEFAULT_EMULATOR_SIGNING_KEY.to_string());
        Self {
            bucket: bucket.into(),
            mode: SignerMode::Emulator { host, signing_key },
            http: default_http(),
        }
    }

    /// Creates a production minter using IAM Credentials `signBlob`.
    pub fn iam(bucket: impl Into<String>, auth: TokenProvider) -> Self {
        Self {
            bucket: bucket.into(),
            mode: SignerMode::IamSignBlob {
                auth: Box::new(auth),
                iam_base: DEFAULT_IAM_BASE.to_string(),
            },
            http: default_http(),
        }
    }

    pub fn with_signing_key(mut self, key: impl Into<String>) -> Self {
        if let SignerMode::Emulator { signing_key, .. } = &mut self.mode {
            *signing_key = key.into();
        }
        self
    }

    pub fn with_iam_base(mut self, base: impl Into<String>) -> Self {
        if let SignerMode::IamSignBlob { iam_base, .. } = &mut self.mode {
            *iam_base = base.into().trim_end_matches('/').to_string();
        }
        self
    }

    pub fn bucket(&self) -> &str {
        &self.bucket
    }

    /// Mints a short-lived `GET` signed URL (15m default, hard-capped at 60m).
    pub async fn sign_get(
        &self,
        object: &str,
        expires: Option<Duration>,
    ) -> Result<SignedUrl, Error> {
        self.sign("GET", object, expires, SystemTime::now()).await
    }

    /// Mints a signed URL for `method` and `object` at timestamp `now` (enforcing the 60m hard cap).
    pub async fn sign(
        &self,
        method: &str,
        object: &str,
        expires: Option<Duration>,
        now: SystemTime,
    ) -> Result<SignedUrl, Error> {
        let ttl = resolve_ttl(expires)?;
        let ttl_secs = ttl.as_secs();
        let now_secs = unix_seconds(now);
        let expires_at_unix = now_secs.saturating_add(ttl_secs);
        let expires_at = rfc3339_utc(expires_at_unix);

        let clean_obj = clean_object(object)?;
        let canonical_uri = format!(
            "/{}/{}",
            pct_encode(&self.bucket),
            pct_encode_path(&clean_obj)
        );
        let (year, month, day, hh, mm, ss) = utc_parts(now_secs);
        let date_stamp = format!("{year:04}{month:02}{day:02}");
        let amz_date = format!("{date_stamp}T{hh:02}{mm:02}{ss:02}Z");
        let scope = format!("{date_stamp}/auto/storage/goog4_request");
        let method = method.to_ascii_uppercase();

        let url = match &self.mode {
            SignerMode::Emulator { host, signing_key } => {
                let credential = format!("local-emulator/{scope}");
                let mut params = vec![
                    ("X-Goog-Algorithm".into(), "GOOG4-HMAC-SHA256".into()),
                    ("X-Goog-Credential".into(), credential),
                    ("X-Goog-Date".into(), amz_date.clone()),
                    ("X-Goog-Expires".into(), ttl_secs.to_string()),
                    ("X-Goog-SignedHeaders".into(), "host".into()),
                ];
                let canonical_query = canonical_query_string(&params);
                let canonical_request = format!(
                    "{method}\n{canonical_uri}\n{canonical_query}\nhost:{host}\n\nhost\nUNSIGNED-PAYLOAD"
                );
                let request_hash = hex_lower(&Sha256::digest(canonical_request.as_bytes()));
                let string_to_sign =
                    format!("GOOG4-HMAC-SHA256\n{amz_date}\n{scope}\n{request_hash}");
                let sig =
                    v4_hmac_signature(signing_key, &date_stamp, "auto", "storage", &string_to_sign);
                params.push(("X-Goog-Signature".into(), sig));
                let full_query = canonical_query_string(&params);
                format!("http://{host}{canonical_uri}?{full_query}")
            }
            SignerMode::IamSignBlob { auth, iam_base } => {
                google::refuse_clear_text(iam_base, "the IAM base URL")?;
                let email = auth.service_account_email().await?;
                let access_token = auth.cloud_access_token().await?;
                let credential = format!("{email}/{scope}");
                let mut params = vec![
                    ("X-Goog-Algorithm".into(), "GOOG4-RSA-SHA256".into()),
                    ("X-Goog-Credential".into(), credential),
                    ("X-Goog-Date".into(), amz_date.clone()),
                    ("X-Goog-Expires".into(), ttl_secs.to_string()),
                    ("X-Goog-SignedHeaders".into(), "host".into()),
                ];
                let canonical_query = canonical_query_string(&params);
                let canonical_request = format!(
                    "{method}\n{canonical_uri}\n{canonical_query}\nhost:{GCS_XML_HOST}\n\nhost\nUNSIGNED-PAYLOAD"
                );
                let request_hash = hex_lower(&Sha256::digest(canonical_request.as_bytes()));
                let string_to_sign =
                    format!("GOOG4-RSA-SHA256\n{amz_date}\n{scope}\n{request_hash}");
                let sig = self
                    .iam_sign_blob(iam_base, &email, &access_token, string_to_sign.as_bytes())
                    .await
                    .map_err(|e| e.redact_secrets(&[&access_token]))?;
                params.push(("X-Goog-Signature".into(), sig));
                let full_query = canonical_query_string(&params);
                format!("https://{GCS_XML_HOST}{canonical_uri}?{full_query}")
            }
        };

        Ok(SignedUrl {
            url,
            expires_at,
            expires_at_unix,
        })
    }

    async fn iam_sign_blob(
        &self,
        iam_base: &str,
        email: &str,
        access_token: &str,
        payload: &[u8],
    ) -> Result<String, Error> {
        let url = format!(
            "{iam_base}/v1/projects/-/serviceAccounts/{}:signBlob",
            pct_encode(email)
        );
        let resp = self
            .http
            .post(&url)
            .bearer_auth(access_token)
            .header("content-type", "application/json")
            .body(json!({ "payload": STANDARD.encode(payload) }).to_string())
            .send()
            .await
            .map_err(|e| Error::Unreached(format!("IAM signBlob: {}", format_reqwest_error(&e))))?;
        let status = resp.status().as_u16();
        let text = resp.text().await.map_err(|e| {
            Error::Unreached(format!("IAM signBlob body: {}", format_reqwest_error(&e)))
        })?;
        if status >= 300 {
            return Err(Error::Said(status, text.trim().to_string()));
        }
        let v: Value = serde_json::from_str(&text)
            .map_err(|e| Error::Unreached(format!("IAM signBlob JSON: {e}")))?;
        let b64 = v
            .get("signedBlob")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| Error::Unreached("IAM signBlob response missing signedBlob".into()))?;
        let raw_sig = STANDARD
            .decode(b64)
            .map_err(|e| Error::Unreached(format!("IAM signedBlob base64: {e}")))?;
        Ok(hex_lower(&raw_sig))
    }
}

/// Resolves signed URL lifetime, defaulting to 15 minutes and enforcing the 60-minute hard cap.
pub fn resolve_ttl(expires: Option<Duration>) -> Result<Duration, Error> {
    let d = expires.unwrap_or(DEFAULT_SIGNED_URL_TTL);
    if d.as_secs() == 0 {
        return Err(Error::Unreached(
            "signed URL expiry must be at least 1 second".into(),
        ));
    }
    Ok(d.min(MAX_SIGNED_URL_TTL))
}

fn default_http() -> reqwest::Client {
    build_http(DEFAULT_CONNECT_TIMEOUT, Duration::from_secs(15))
}

/// Refuses, rather than trims, an object name that is not as it stands (`crate::object_name_as_it_stands`), so
/// no step here renames an object after a caller judged it (`crux#657`).
fn clean_object(object: &str) -> Result<String, Error> {
    if !crate::object_name_as_it_stands(object) {
        return Err(Error::Unreached(format!("invalid object path {object:?}")));
    }
    Ok(object.to_string())
}

fn canonical_query_string(pairs: &[(String, String)]) -> String {
    let mut encoded: Vec<(String, String)> = pairs
        .iter()
        .map(|(k, v)| (pct_encode(k), pct_encode(v)))
        .collect();
    encoded.sort();
    encoded
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut block_key = [0u8; 64];
    if key.len() > 64 {
        let digest = Sha256::digest(key);
        block_key[..32].copy_from_slice(&digest);
    } else {
        block_key[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(64 + data.len());
    for b in block_key {
        inner.push(b ^ 0x36);
    }
    inner.extend_from_slice(data);
    let inner_hash = Sha256::digest(&inner);

    let mut outer = Vec::with_capacity(64 + 32);
    for b in block_key {
        outer.push(b ^ 0x5c);
    }
    outer.extend_from_slice(&inner_hash);
    Sha256::digest(&outer).into()
}

fn v4_hmac_signature(
    secret: &str,
    date_stamp: &str,
    region: &str,
    service: &str,
    string_to_sign: &str,
) -> String {
    let k_date = hmac_sha256(format!("GOOG4{secret}").as_bytes(), date_stamp.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, service.as_bytes());
    let k_signing = hmac_sha256(&k_service, b"goog4_request");
    hex_lower(&hmac_sha256(&k_signing, string_to_sign.as_bytes()))
}
