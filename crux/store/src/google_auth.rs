//! Firebase and emulator authentication layered over `google::TokenProvider`.
//!
//! Keeps only Firebase/emulator-specific auth (`TokenSource::Owner`, `TokenSource::EmulatorToken`,
//! `TokenSource::IamCustomToken`, `TokenSource::IamCustomTokenAs`, `emulator_id_token`,
//! `unsigned_jwt`, and IAM `signJwt` + Identity Toolkit `accounts:signInWithCustomToken`),
//! delegating all ADC, metadata server, OAuth token exchange, and CLI impersonation to
//! `crates/google`.

// arch: client

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::time::{Duration, SystemTime};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use google::{Fresh, TokenCache};
use serde_json::{json, Map, Value};

pub use google::auth::{DEFAULT_METADATA_BASE, DEFAULT_OAUTH_TOKEN_URL};

use crate::{env_nonempty, pct_encode, unix_seconds, Error};

pub const DEFAULT_IAM_BASE: &str = "https://iamcredentials.googleapis.com";
pub const DEFAULT_IDENTITY_TOOLKIT_BASE: &str = "https://identitytoolkit.googleapis.com";
const CUSTOM_AUDIENCE: &str =
    "https://identitytoolkit.googleapis.com/google.identity.identitytoolkit.v1.IdentityToolkit";

/// Encodes an unsigned (`alg: none`) JWT accepted by the Firestore/Storage/Auth emulators.
pub fn unsigned_jwt(claims: &Value) -> String {
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"none","typ":"JWT"}"#);
    let payload = URL_SAFE_NO_PAD.encode(claims.to_string().as_bytes());
    format!("{header}.{payload}.")
}

/// Builds an unsigned Firebase-shaped ID token for local emulator requests.
pub fn emulator_id_token(
    project: &str,
    uid: &str,
    extra_claims: Option<&Map<String, Value>>,
) -> String {
    let now = unix_seconds(SystemTime::now());
    let mut payload = json!({
        "iss": format!("https://securetoken.google.com/{project}"),
        "aud": project,
        "sub": uid,
        "user_id": uid,
        "auth_time": now,
        "iat": now,
        "exp": now + 3600,
        "firebase": { "sign_in_provider": "custom", "identities": {} },
    });
    if let Some(extra) = extra_claims {
        if let Some(obj) = payload.as_object_mut() {
            for (k, v) in extra {
                obj.insert(k.clone(), v.clone());
            }
        }
    }
    unsigned_jwt(&payload)
}

/// Credential strategy for upstream Google Cloud / emulator calls. Its `Debug` never says a given
/// token or an API key.
#[derive(Clone)]
pub enum TokenSource {
    /// Emulator admin bypass (`Authorization: Bearer owner`).
    Owner,
    /// Unsigned Firebase-style JWT for emulator Security Rules testing.
    EmulatorToken {
        project: String,
        uid: String,
        email: Option<String>,
        email_verified: bool,
        provider: String,
        claims: Map<String, Value>,
    },
    /// Caller-supplied static bearer token.
    Given(String),
    /// Google Application Default Credentials (delegated to `google::TokenProvider`).
    Adc,
    /// Access tokens obtained by impersonating a GCP service account (delegated to
    /// `google::TokenProvider`).
    Impersonate { account: String },
    /// Cloud Run IAM `signJwt` traded via Identity Toolkit `accounts:signInWithCustomToken` for a
    /// Firebase ID token (for server identities governed by `firestore.rules`).
    IamCustomToken {
        api_key: String,
        uid: String,
        claims: Map<String, Value>,
    },
    /// Like [`TokenSource::IamCustomToken`], with an optional target `service_account` to
    /// impersonate via caller credentials (for owner CLI tools outside Cloud Run). Kept separate
    /// from [`TokenSource::IamCustomToken`] while existing products match the 3-field variant.
    IamCustomTokenAs {
        api_key: String,
        uid: String,
        claims: Map<String, Value>,
        service_account: Option<String>,
    },
}

impl std::fmt::Debug for TokenSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let redacted = format_args!("<redacted>");
        match self {
            Self::Owner => f.write_str("Owner"),
            Self::EmulatorToken {
                project,
                uid,
                email,
                email_verified,
                provider,
                claims,
            } => f
                .debug_struct("EmulatorToken")
                .field("project", project)
                .field("uid", uid)
                .field("email", email)
                .field("email_verified", email_verified)
                .field("provider", provider)
                .field("claims", claims)
                .finish(),
            Self::Given(_) => f.write_str("Given(<redacted>)"),
            Self::Adc => f.write_str("Adc"),
            Self::Impersonate { account } => f
                .debug_struct("Impersonate")
                .field("account", account)
                .finish(),
            Self::IamCustomToken {
                api_key: _,
                uid,
                claims,
            } => f
                .debug_struct("IamCustomToken")
                .field("api_key", &redacted)
                .field("uid", uid)
                .field("claims", claims)
                .finish(),
            Self::IamCustomTokenAs {
                api_key: _,
                uid,
                claims,
                service_account,
            } => f
                .debug_struct("IamCustomTokenAs")
                .field("api_key", &redacted)
                .field("uid", uid)
                .field("claims", claims)
                .field("service_account", service_account)
                .finish(),
        }
    }
}

impl TokenSource {
    /// Convenience constructor for an unsigned emulator JWT with custom uid/claims.
    pub fn emulator_user(
        project: impl Into<String>,
        uid: impl Into<String>,
        claims: Map<String, Value>,
    ) -> Self {
        Self::EmulatorToken {
            project: project.into(),
            uid: uid.into(),
            email: None,
            email_verified: false,
            provider: "custom".to_string(),
            claims,
        }
    }

    /// Convenience constructor for [`TokenSource::IamCustomToken`] / [`TokenSource::IamCustomTokenAs`]
    /// with an optional impersonated `service_account`.
    pub fn iam_custom_token(
        api_key: impl Into<String>,
        uid: impl Into<String>,
        claims: Map<String, Value>,
        service_account: Option<String>,
    ) -> Self {
        match service_account {
            Some(sa) => Self::IamCustomTokenAs {
                api_key: api_key.into(),
                uid: uid.into(),
                claims,
                service_account: Some(sa),
            },
            None => Self::IamCustomToken {
                api_key: api_key.into(),
                uid: uid.into(),
                claims,
            },
        }
    }
}

fn inner_google_source(source: &TokenSource) -> google::TokenSource {
    match source {
        TokenSource::Given(tok) => google::TokenSource::Given(tok.clone()),
        TokenSource::Impersonate { account } => google::TokenSource::Impersonate {
            account: account.clone(),
        },
        TokenSource::Owner
        | TokenSource::EmulatorToken { .. }
        | TokenSource::Adc
        | TokenSource::IamCustomToken { .. }
        | TokenSource::IamCustomTokenAs { .. } => google::TokenSource::Adc,
    }
}

/// Cached, cloneable bearer-token provider composing [`google::TokenProvider`] with Firebase
/// emulator and IAM custom-token strategies.
#[derive(Clone)]
pub struct TokenProvider {
    source: TokenSource,
    inner: google::TokenProvider,
    cached: TokenCache,
    iam_base: String,
    identity_toolkit_base: String,
    service_account_email_override: Option<String>,
}

impl std::fmt::Debug for TokenProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenProvider")
            .field("source", &self.source)
            .finish()
    }
}

impl TokenProvider {
    pub fn new(source: TokenSource) -> Self {
        Self {
            inner: google::TokenProvider::new(inner_google_source(&source)),
            source,
            cached: TokenCache::new(),
            iam_base: DEFAULT_IAM_BASE.to_string(),
            identity_toolkit_base: DEFAULT_IDENTITY_TOOLKIT_BASE.to_string(),
            service_account_email_override: None,
        }
    }

    pub fn with_metadata_base(mut self, base: impl Into<String>) -> Self {
        self.inner = self.inner.with_metadata_base(base);
        self.fresh_cache()
    }

    pub fn with_iam_base(mut self, base: impl Into<String>) -> Self {
        self.iam_base = base.into().trim_end_matches('/').to_string();
        self.fresh_cache()
    }

    pub fn with_identity_toolkit_base(mut self, base: impl Into<String>) -> Self {
        self.identity_toolkit_base = base.into().trim_end_matches('/').to_string();
        self.fresh_cache()
    }

    pub fn with_oauth_token_url(mut self, url: impl Into<String>) -> Self {
        self.inner = self.inner.with_oauth_token_url(url);
        self.fresh_cache()
    }

    pub fn with_adc_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.inner = self.inner.with_adc_path(path);
        self.fresh_cache()
    }

    pub fn with_service_account_email(mut self, email: impl Into<String>) -> Self {
        let email = email.into();
        self.service_account_email_override = Some(email.clone());
        self.inner = self.inner.with_service_account_email(email);
        self.fresh_cache()
    }

    pub fn with_adc_files(mut self, allow: bool) -> Self {
        self.inner = self.inner.with_adc_files(allow);
        self.fresh_cache()
    }

    pub fn with_gcloud_cli(mut self, allow: bool) -> Self {
        self.inner = self.inner.with_gcloud_cli(allow);
        self.fresh_cache()
    }

    pub fn with_gcloud_bin(mut self, bin: impl Into<PathBuf>) -> Self {
        self.inner = self.inner.with_gcloud_bin(bin);
        self.fresh_cache()
    }

    pub fn with_gcloud_config_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.inner = self.inner.with_gcloud_config_dir(dir);
        self.fresh_cache()
    }

    /// Overrides `CLOUDSDK_ACTIVE_CONFIG_NAME` / `CLOUDSDK_CORE_ACCOUNT` detection for this
    /// provider (`Some(None)` simulates neither env var being set).
    pub fn with_gcloud_active_config(mut self, name: Option<String>) -> Self {
        self.inner = self.inner.with_gcloud_active_config(name);
        self.fresh_cache()
    }

    /// Gives this provider a cache of its own, empty: each builder changes where a token comes
    /// from (and `google::TokenProvider`'s builders empty `inner`'s), so a clone given another
    /// identity never serves the token of the provider it was cloned from (crux#629).
    fn fresh_cache(mut self) -> Self {
        self.cached = TokenCache::new();
        self
    }

    pub fn source(&self) -> &TokenSource {
        &self.source
    }

    /// Returns a valid bearer token (caching dynamic tokens until 5 minutes before expiry).
    pub async fn bearer_token(&self) -> Result<String, Error> {
        match &self.source {
            TokenSource::Owner => Ok("owner".to_string()),
            TokenSource::Given(tok) => Ok(tok.clone()),
            TokenSource::EmulatorToken {
                project,
                uid,
                email,
                email_verified,
                provider,
                claims,
            } => {
                let now = unix_seconds(SystemTime::now());
                let mut payload = json!({
                    "iss": format!("https://securetoken.google.com/{project}"),
                    "aud": project,
                    "sub": uid,
                    "user_id": uid,
                    "auth_time": now,
                    "iat": now,
                    "exp": now + 3600,
                    "firebase": { "sign_in_provider": provider, "identities": {} },
                });
                if let Some(obj) = payload.as_object_mut() {
                    if let Some(email) = email {
                        obj.insert("email".into(), json!(email));
                        obj.insert("email_verified".into(), json!(email_verified));
                    }
                    for (k, v) in claims {
                        obj.insert(k.clone(), v.clone());
                    }
                }
                Ok(unsigned_jwt(&payload))
            }
            TokenSource::Adc | TokenSource::Impersonate { .. } => {
                Ok(self.inner.bearer_token().await?)
            }
            TokenSource::IamCustomToken {
                api_key,
                uid,
                claims,
            } => {
                self.cached_token(|| self.fetch_iam_custom_token(api_key, uid, claims, None))
                    .await
            }
            TokenSource::IamCustomTokenAs {
                api_key,
                uid,
                claims,
                service_account,
            } => {
                self.cached_token(|| {
                    self.fetch_iam_custom_token(api_key, uid, claims, service_account.as_deref())
                })
                .await
            }
        }
    }

    /// The bearer token for a request to `url`. A real token (all but `Owner` and
    /// `EmulatorToken`, which only an emulator takes) is refused, and not fetched, where it would
    /// go in clear text to another machine (crux#733). `Firestore` and `Storage` ask for every
    /// token here, so no request goes round the check.
    ///
    /// Boxed, so the fetch below adds nothing to the depth of a caller's own future: with one more
    /// plain `async` layer, blog's build overflowed the compiler's query depth limit.
    pub(crate) fn bearer_for<'a>(
        &'a self,
        url: &str,
    ) -> Pin<Box<dyn Future<Output = Result<String, Error>> + Send + 'a>> {
        let allowed = self.refuse_clear_text(url);
        Box::pin(async move {
            allowed?;
            self.bearer_token().await
        })
    }

    pub(crate) fn refuse_clear_text(&self, url: &str) -> Result<(), Error> {
        match &self.source {
            TokenSource::Owner | TokenSource::EmulatorToken { .. } => Ok(()),
            _ => Ok(google::refuse_clear_text(url, "a store host with a token")?),
        }
    }

    /// `err` without the tokens this provider gave out, which an answer may repeat (crux#733).
    /// The emulator's `owner` is a word, not a secret, and its unsigned JWT opens nothing.
    pub(crate) fn redact(&self, err: Error) -> Error {
        let secrets = match &self.source {
            TokenSource::Owner | TokenSource::EmulatorToken { .. } => return err,
            TokenSource::IamCustomToken { .. } | TokenSource::IamCustomTokenAs { .. } => {
                self.cached.secrets()
            }
            TokenSource::Given(_) | TokenSource::Adc | TokenSource::Impersonate { .. } => {
                self.inner.secrets()
            }
        };
        err.redact_secrets(&secrets.iter().map(String::as_str).collect::<Vec<_>>())
    }

    /// Resolves the active service account email (explicit override, source account, SA JSON, or Cloud Run metadata).
    pub async fn service_account_email(&self) -> Result<String, Error> {
        if let Some(email) = &self.service_account_email_override {
            return Ok(email.clone());
        }
        if let TokenSource::IamCustomTokenAs {
            service_account: Some(sa),
            ..
        } = &self.source
        {
            return Ok(sa.clone());
        }
        Ok(self.inner.service_account_email().await?)
    }

    /// Fetches a raw Google Cloud OAuth access token (for IAM Credentials `signBlob`, etc.).
    pub async fn cloud_access_token(&self) -> Result<String, Error> {
        match &self.source {
            TokenSource::Given(tok) => Ok(tok.clone()),
            TokenSource::Adc | TokenSource::Impersonate { .. } => {
                Ok(self.inner.bearer_token().await?)
            }
            _ => Ok(self.inner.adc_token().await.map(|(t, _)| t)?),
        }
    }

    /// The IAM custom token held, or one fetch shared by every caller that asks while it goes,
    /// through `google`'s one cache (crux#638, crux#650): held until 5 minutes before the end
    /// Identity Toolkit states, and served while it is fetched again as long as half those
    /// 5 minutes is left, as `google`'s tokens are (crux#639).
    async fn cached_token<F, Fut>(&self, fetch: F) -> Result<String, Error>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<(String, Duration), Error>>,
    {
        let fetch = || async {
            fetch()
                .await
                .map(|(token, life)| Fresh::stated(token, life))
                .map_err(Error::into_google)
        };
        Ok(self.cached.token(fetch).await?)
    }

    async fn fetch_iam_custom_token(
        &self,
        api_key: &str,
        uid: &str,
        claims: &Map<String, Value>,
        service_account: Option<&str>,
    ) -> Result<(String, Duration), Error> {
        google::refuse_clear_text(&self.iam_base, "the IAM base URL")?;
        google::refuse_clear_text(&self.identity_toolkit_base, "the Identity Toolkit base URL")?;
        let email = match service_account {
            Some(sa) => {
                let trimmed = sa.trim();
                if trimmed.is_empty() {
                    return Err(Error::Unreached(
                        "IamCustomToken service_account cannot be empty".into(),
                    ));
                }
                trimmed.to_string()
            }
            None => self.service_account_email().await?,
        };
        let (access_token, _) = if service_account.is_some() {
            let prefer_gcloud = self.inner.allow_gcloud_cli()
                && !self.inner.has_adc_path_override()
                && env_nonempty("GOOGLE_APPLICATION_CREDENTIALS").is_none()
                && (env_nonempty("CLOUDSDK_ACTIVE_CONFIG_NAME").is_some()
                    || env_nonempty("CLOUDSDK_CORE_ACCOUNT").is_some());
            if prefer_gcloud {
                match self.inner.gcloud_token().await {
                    Ok(tok) => tok,
                    Err(_) => self.inner.adc_token().await?,
                }
            } else {
                self.inner.adc_token().await?
            }
        } else {
            self.inner.metadata_token().await?
        };
        let now = unix_seconds(SystemTime::now());
        let mut payload = json!({
            "iss": email,
            "sub": email,
            "aud": CUSTOM_AUDIENCE,
            "uid": uid,
            "iat": now,
            "exp": now + 3600,
        });
        if !claims.is_empty() {
            payload["claims"] = Value::Object(claims.clone());
        }
        let sign_url = format!(
            "{}/v1/projects/-/serviceAccounts/{}:signJwt",
            self.iam_base,
            pct_encode(&email)
        );
        let signed = self
            .inner
            .post_json(
                &sign_url,
                Some(&access_token),
                &json!({ "payload": payload.to_string() }),
            )
            .await
            .map_err(|e| e.redact_secrets(&[&access_token]))?;
        let signed_jwt = signed
            .get("signedJwt")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::Unreached("IAM signJwt response missing signedJwt".into()))?;
        let signin_url = format!(
            "{}/v1/accounts:signInWithCustomToken?key={}",
            self.identity_toolkit_base,
            pct_encode(api_key)
        );
        let signed_in = self
            .inner
            .post_json(
                &signin_url,
                None,
                &json!({ "token": signed_jwt, "returnSecureToken": true }),
            )
            .await
            .map_err(|e| e.redact_secrets(&[api_key, signed_jwt]))?;
        let id_token = signed_in
            .get("idToken")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                Error::Unreached(format!("signInWithCustomToken for {uid} gave no idToken"))
            })?;
        let expires_in = signed_in
            .get("expiresIn")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(3600);
        Ok((id_token.to_string(), Duration::from_secs(expires_in)))
    }
}
