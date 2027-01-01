//! Outbound Google Cloud authentication (`TokenSource` / `TokenProvider`).
//!
//! Supports:
//! - Application Default Credentials (`GOOGLE_APPLICATION_CREDENTIALS` service account or
//!   authorized user JSON, `$CLOUDSDK_CONFIG/application_default_credentials.json`,
//!   `~/.config/gcloud/application_default_credentials.json`, Cloud Run metadata server, or
//!   `gcloud auth print-access-token` with `config_agent` fallback)
//! - Service-account impersonation via `gcloud auth print-access-token --impersonate-service-account`
//! - Static caller-supplied bearer tokens (`TokenSource::Given`) and unauthenticated calls
//!   (`TokenSource::None`)
//! - Token caching with 5-minute refresh headroom before the end Google states (`expires_in`),
//!   one fetch shared by every caller that asks while it goes (crux#626)
//! - A token printed by plain `gcloud auth print-access-token` held only 4 minutes: `gcloud`
//!   prints its own cached token, refreshed only once it has 5 minutes or less left, so 5 minutes
//!   is all it promises (crux#629)
//! - A fresh, empty cache for each builder that changes where a token comes from, so a clone with
//!   another identity never serves the first one's token (crux#629)
//! - Each `gcloud` run has a deadline of its own (30 seconds unless `with_gcloud_deadline` says
//!   otherwise), past which it is killed and its callers told; while a token is fetched again,
//!   callers that wait are served the one cached while half its headroom is left (crux#639)
//! - The cache itself is `crate::cache::TokenCache`, which `store` shares (crux#650)

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

use crate::cache::{Fresh, TokenCache};
use crate::{format_reqwest_error, unix_seconds, Error};

pub const DEFAULT_METADATA_BASE: &str = "http://metadata.google.internal/computeMetadata/v1/";
pub const DEFAULT_OAUTH_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const CLOUD_PLATFORM_SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform";
/// The least life a token from plain `gcloud auth print-access-token` has: `gcloud` prints the
/// token in its own cache and refreshes it only once it ends within this window
/// (`_CREDENTIALS_EXPIRY_WINDOW = '300s'` in `googlecloudsdk/core/credentials/store.py`).
const GCLOUD_PRINTED_LIFE: Duration = Duration::from_secs(300);
/// How long before `GCLOUD_PRINTED_LIFE` ends a printed token is fetched again, so a call that
/// starts with it still has a minute to reach Google: the token is held 240 seconds.
const GCLOUD_PRINTED_HEADROOM: Duration = Duration::from_secs(60);
/// The life taken for a token from `gcloud auth print-access-token --impersonate-service-account`,
/// which `gcloud` mints afresh on every call (an hour, less a margin).
const GCLOUD_IMPERSONATED_LIFE: Duration = Duration::from_secs(3000);
/// How long one `gcloud` run may take before it is killed (crux#639). `gcloud auth
/// print-access-token` answers in a few seconds; one that waits on a stalled network or a reauth
/// prompt would otherwise hold every caller that waits on the provider's one fetch.
pub const DEFAULT_GCLOUD_DEADLINE: Duration = Duration::from_secs(30);

/// Credential strategy for outbound Google Cloud calls. Its `Debug` never says a given token.
#[derive(Clone, PartialEq, Eq)]
pub enum TokenSource {
    /// Google Application Default Credentials (`GOOGLE_APPLICATION_CREDENTIALS`, gcloud ADC
    /// file, Cloud Run metadata server, or `gcloud auth print-access-token`).
    Adc,
    /// Access tokens obtained by impersonating a GCP service account via `gcloud`.
    Impersonate { account: String },
    /// Caller-supplied static bearer token.
    Given(String),
    /// No authorization header (for local test servers or unauthenticated endpoints).
    None,
}

impl std::fmt::Debug for TokenSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Adc => f.write_str("Adc"),
            Self::Impersonate { account } => f
                .debug_struct("Impersonate")
                .field("account", account)
                .finish(),
            Self::Given(_) => f.write_str("Given(<redacted>)"),
            Self::None => f.write_str("None"),
        }
    }
}

/// Cached, cloneable Google Cloud bearer-token provider.
#[derive(Clone)]
pub struct TokenProvider {
    source: TokenSource,
    http: reqwest::Client,
    cached: TokenCache,
    metadata_base: String,
    oauth_token_url: String,
    adc_path_override: Option<PathBuf>,
    service_account_email_override: Option<String>,
    allow_adc_files: bool,
    allow_gcloud_cli: bool,
    gcloud_bin: PathBuf,
    gcloud_config_dir_override: Option<PathBuf>,
    gcloud_active_config_override: Option<Option<String>>,
    gcloud_deadline: Duration,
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
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .build()
            .expect("reqwest client");
        Self {
            source,
            http,
            cached: TokenCache::new(),
            metadata_base: DEFAULT_METADATA_BASE.to_string(),
            oauth_token_url: DEFAULT_OAUTH_TOKEN_URL.to_string(),
            adc_path_override: None,
            service_account_email_override: None,
            allow_adc_files: true,
            allow_gcloud_cli: true,
            gcloud_bin: PathBuf::from("gcloud"),
            gcloud_config_dir_override: None,
            gcloud_active_config_override: None,
            gcloud_deadline: DEFAULT_GCLOUD_DEADLINE,
        }
    }

    pub fn with_http(mut self, http: reqwest::Client) -> Self {
        self.http = http;
        self
    }

    pub fn with_metadata_base(mut self, base: impl Into<String>) -> Self {
        let mut s = base.into();
        if !s.ends_with('/') {
            s.push('/');
        }
        self.metadata_base = s;
        self.fresh_cache()
    }

    pub fn with_oauth_token_url(mut self, url: impl Into<String>) -> Self {
        self.oauth_token_url = url.into();
        self.fresh_cache()
    }

    pub fn with_adc_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.adc_path_override = Some(path.into());
        self.fresh_cache()
    }

    pub fn with_service_account_email(mut self, email: impl Into<String>) -> Self {
        self.service_account_email_override = Some(email.into());
        self
    }

    pub fn with_adc_files(mut self, allow: bool) -> Self {
        self.allow_adc_files = allow;
        self.fresh_cache()
    }

    pub fn with_gcloud_cli(mut self, allow: bool) -> Self {
        self.allow_gcloud_cli = allow;
        self.fresh_cache()
    }

    pub fn with_gcloud_bin(mut self, bin: impl Into<PathBuf>) -> Self {
        self.gcloud_bin = bin.into();
        self.fresh_cache()
    }

    pub fn with_gcloud_config_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.gcloud_config_dir_override = Some(dir.into());
        self.fresh_cache()
    }

    /// Overrides `CLOUDSDK_ACTIVE_CONFIG_NAME` / `CLOUDSDK_CORE_ACCOUNT` detection for this
    /// provider (`Some(None)` simulates neither env var being set).
    pub fn with_gcloud_active_config(mut self, name: Option<String>) -> Self {
        self.gcloud_active_config_override = Some(name);
        self.fresh_cache()
    }

    /// How long one `gcloud` run may take before it is killed and the fetch fails (crux#639);
    /// [`DEFAULT_GCLOUD_DEADLINE`] unless set. The cache stays shared: the source is the same.
    pub fn with_gcloud_deadline(mut self, deadline: Duration) -> Self {
        self.gcloud_deadline = deadline;
        self
    }

    /// Gives this provider a cache of its own, empty: a builder that changes where a token comes
    /// from calls it, so a clone given another identity never serves the token of the provider
    /// it was cloned from, nor shares its fetches (crux#629).
    fn fresh_cache(mut self) -> Self {
        self.cached = TokenCache::new();
        self
    }

    pub fn source(&self) -> &TokenSource {
        &self.source
    }

    pub fn allow_gcloud_cli(&self) -> bool {
        self.allow_gcloud_cli
    }

    pub fn has_adc_path_override(&self) -> bool {
        self.adc_path_override.is_some()
    }

    /// Returns a valid bearer token (caching dynamic tokens until 5 minutes before expiry).
    /// Returns an error when [`TokenSource::None`] is configured; use
    /// [`TokenProvider::optional_bearer_token`] when no-auth mode is allowed.
    pub async fn bearer_token(&self) -> Result<String, Error> {
        match &self.source {
            TokenSource::None => Err(Error::Unreached(
                "no bearer token configured for TokenSource::None".into(),
            )),
            TokenSource::Given(tok) => Ok(tok.clone()),
            TokenSource::Adc => self.cached_token(|| self.adc_fresh()).await,
            TokenSource::Impersonate { account } => {
                self.cached_token(|| async {
                    let token = self.fetch_impersonated_token(account).await?.0;
                    Ok(Fresh::stated(token, GCLOUD_IMPERSONATED_LIFE))
                })
                .await
            }
        }
    }

    /// Returns `Ok(None)` for [`TokenSource::None`] and `Ok(Some(token))` for all authenticated
    /// sources.
    pub async fn optional_bearer_token(&self) -> Result<Option<String>, Error> {
        if matches!(self.source, TokenSource::None) {
            return Ok(None);
        }
        self.bearer_token().await.map(Some)
    }

    /// The tokens this provider gave out: the one given, or those its cache holds. A client
    /// redacts them from an error before its caller or its telemetry has it (crux#733).
    pub fn secrets(&self) -> Vec<String> {
        match &self.source {
            TokenSource::Given(tok) => vec![tok.clone()],
            _ => self.cached.secrets(),
        }
    }

    /// Resolves the active service account email (explicit override, impersonated account, ADC
    /// service-account JSON, or Cloud Run metadata server).
    pub async fn service_account_email(&self) -> Result<String, Error> {
        if let Some(email) = &self.service_account_email_override {
            return Ok(email.clone());
        }
        if let TokenSource::Impersonate { account } = &self.source {
            return Ok(account.clone());
        }
        if let Some(path) = self.find_adc_file() {
            if let Ok(bytes) = std::fs::read(&path) {
                if let Ok(val) = serde_json::from_slice::<Value>(&bytes) {
                    if let Some(email) = val.get("client_email").and_then(Value::as_str) {
                        if !email.is_empty() {
                            return Ok(email.to_string());
                        }
                    }
                }
            }
        }
        self.metadata_text("instance/service-accounts/default/email")
            .await
    }

    /// Fetches a text value from the GCE / Cloud Run metadata server with `Metadata-Flavor: Google`.
    pub async fn metadata_text(&self, path: &str) -> Result<String, Error> {
        let url = format!("{}{}", self.metadata_base, path.trim_start_matches('/'));
        let resp = self
            .http
            .get(url)
            .header("Metadata-Flavor", "Google")
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .map_err(|e| {
                Error::Unreached(format!("metadata {path}: {}", format_reqwest_error(&e)))
            })?;
        let status = resp.status().as_u16();
        let text = resp.text().await.map_err(|e| {
            Error::Unreached(format!("metadata {path}: {}", format_reqwest_error(&e)))
        })?;
        if status >= 300 {
            return Err(Error::Said(status, text.trim().to_string()));
        }
        Ok(text.trim().to_string())
    }

    /// Fetches an access token and TTL directly from the Cloud Run / GCE metadata server.
    pub async fn metadata_token(&self) -> Result<(String, Duration), Error> {
        self.metadata_fresh().await.map(Fresh::with_life)
    }

    async fn metadata_fresh(&self) -> Result<Fresh, Error> {
        let text = self
            .metadata_text("instance/service-accounts/default/token")
            .await?;
        let parsed: Value = serde_json::from_str(&text)
            .map_err(|e| Error::Unreached(format!("metadata token JSON: {e}")))?;
        parse_oauth_token_value(&parsed, "metadata token").map(|(t, life)| Fresh::stated(t, life))
    }

    /// Resolves an uncached ADC access token and TTL from credentials files, the metadata server,
    /// or `gcloud auth print-access-token` (whose TTL is the least `gcloud` promises, 300 s).
    pub async fn adc_token(&self) -> Result<(String, Duration), Error> {
        self.adc_fresh().await.map(Fresh::with_life)
    }

    async fn adc_fresh(&self) -> Result<Fresh, Error> {
        if let Some(path) = self.find_adc_file() {
            let (token, life) = self.token_from_adc_file(&path).await?;
            return Ok(Fresh::stated(token, life));
        }
        if let Ok(fresh) = self.metadata_fresh().await {
            return Ok(fresh);
        }
        if self.allow_gcloud_cli {
            if let Ok(fresh) = self.gcloud_fresh().await {
                return Ok(fresh);
            }
        }
        Err(Error::Unreached(
            "could not obtain Google ADC token from credentials file, metadata server, or gcloud"
                .into(),
        ))
    }

    /// Fetches an access token and TTL via `gcloud auth print-access-token --quiet`, falling back
    /// to `--configuration agent` when `config_agent` exists and no explicit config is active.
    /// The TTL is the least `gcloud` promises for the token it prints, 300 s (crux#629).
    pub async fn gcloud_token(&self) -> Result<(String, Duration), Error> {
        self.gcloud_fresh().await.map(Fresh::with_life)
    }

    /// A token printed by plain `gcloud`, held `GCLOUD_PRINTED_LIFE` less
    /// `GCLOUD_PRINTED_HEADROOM`: `gcloud` may print one with only 5 minutes left (crux#629).
    async fn gcloud_fresh(&self) -> Result<Fresh, Error> {
        if !self.allow_gcloud_cli {
            return Err(Error::Unreached(
                "gcloud CLI disabled for token provider".into(),
            ));
        }
        let args = vec![
            "auth".to_string(),
            "print-access-token".to_string(),
            "--quiet".to_string(),
        ];
        let token = self.run_gcloud_token_cmd(&args).await?;
        Ok(Fresh::new(
            token,
            GCLOUD_PRINTED_LIFE,
            GCLOUD_PRINTED_HEADROOM,
        ))
    }

    /// Posts a JSON request body with an optional bearer token and parses the JSON response. With a token, a `url` in
    /// clear text off this machine is refused before anything is sent (crux#738).
    pub async fn post_json(
        &self,
        url: &str,
        bearer: Option<&str>,
        body: &Value,
    ) -> Result<Value, Error> {
        if bearer.is_some() {
            crate::refuse_clear_text(url, "a URL sent a bearer token")?;
        }
        let safe_url = crate::redact_url_str(url);
        let mut req = self
            .http
            .post(url)
            .header("content-type", "application/json")
            .body(body.to_string());
        if let Some(tok) = bearer {
            req = req.bearer_auth(tok);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| Error::Unreached(format!("{safe_url}: {}", format_reqwest_error(&e))))?;
        let status = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| Error::Unreached(format!("{safe_url}: {}", format_reqwest_error(&e))))?;
        if status >= 300 {
            return Err(Error::Said(status, text.trim().to_string()));
        }
        serde_json::from_str(&text)
            .map_err(|e| Error::Unreached(format!("{safe_url} invalid JSON: {e}")))
    }

    /// The cached token, or one fetch shared by every caller that asks while it goes, through
    /// the one cache `store` shares (crux#626, crux#639, crux#650).
    async fn cached_token<F, Fut>(&self, fetch: F) -> Result<String, Error>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<Fresh, Error>>,
    {
        self.cached.token(fetch).await
    }

    fn find_adc_file(&self) -> Option<PathBuf> {
        if !self.allow_adc_files {
            return None;
        }
        if let Some(p) = &self.adc_path_override {
            return Some(p.clone());
        }
        if let Some(p) = crate::env_nonempty("GOOGLE_APPLICATION_CREDENTIALS") {
            return Some(PathBuf::from(p));
        }
        if let Some(cfg) = crate::env_nonempty("CLOUDSDK_CONFIG") {
            let p = PathBuf::from(cfg).join("application_default_credentials.json");
            if p.is_file() {
                return Some(p);
            }
        }
        if let Some(home) = crate::env_nonempty("HOME") {
            let p = PathBuf::from(home)
                .join(".config")
                .join("gcloud")
                .join("application_default_credentials.json");
            if p.is_file() {
                return Some(p);
            }
        }
        None
    }

    async fn token_from_adc_file(&self, path: &Path) -> Result<(String, Duration), Error> {
        let bytes = std::fs::read(path)
            .map_err(|e| Error::Unreached(format!("read {}: {e}", path.display())))?;
        let val: Value = serde_json::from_slice(&bytes)
            .map_err(|e| Error::Unreached(format!("parse {}: {e}", path.display())))?;
        match val.get("type").and_then(Value::as_str) {
            Some("service_account") => self.exchange_service_account(&val).await,
            Some("authorized_user") => self.exchange_authorized_user(&val).await,
            other => Err(Error::Unreached(format!(
                "unsupported ADC credential type {:?} in {}",
                other,
                path.display()
            ))),
        }
    }

    async fn exchange_service_account(&self, val: &Value) -> Result<(String, Duration), Error> {
        let field = |name: &str| required_str(val, name, "service account JSON");
        let email = field("client_email")?;
        let pem = field("private_key")?;
        let token_uri = val
            .get("token_uri")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.oauth_token_url);
        let key = jsonwebtoken::EncodingKey::from_rsa_pem(pem.as_bytes())
            .map_err(|e| Error::Unreached(format!("invalid service account RSA key: {e}")))?;
        let now = unix_seconds(SystemTime::now());
        let claims = json!({
            "iss": email,
            "scope": CLOUD_PLATFORM_SCOPE,
            "aud": token_uri,
            "iat": now,
            "exp": now + 3600,
        });
        let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256);
        if let Some(kid) = val.get("private_key_id").and_then(Value::as_str) {
            header.kid = Some(kid.to_string());
        }
        let assertion = jsonwebtoken::encode(&header, &claims, &key)
            .map_err(|e| Error::Unreached(format!("sign JWT assertion: {e}")))?;
        let body = form_urlencoded::Serializer::new(String::new())
            .append_pair("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer")
            .append_pair("assertion", &assertion)
            .finish();
        self.post_oauth_form(token_uri, body)
            .await
            .map_err(|e| e.redact_secrets(&[&assertion]))
    }

    async fn exchange_authorized_user(&self, val: &Value) -> Result<(String, Duration), Error> {
        let field = |name: &str| required_str(val, name, "authorized_user JSON");
        let client_id = field("client_id")?;
        let client_secret = field("client_secret")?;
        let refresh_token = field("refresh_token")?;
        let body = form_urlencoded::Serializer::new(String::new())
            .append_pair("grant_type", "refresh_token")
            .append_pair("client_id", client_id)
            .append_pair("client_secret", client_secret)
            .append_pair("refresh_token", refresh_token)
            .finish();
        self.post_oauth_form(&self.oauth_token_url, body)
            .await
            .map_err(|e| e.redact_secrets(&[client_secret, refresh_token]))
    }

    /// Posts `body`, which holds a refresh token and client secret or a signed assertion, to `url`, refused before
    /// anything is sent where it is in clear text off this machine (crux#738).
    async fn post_oauth_form(&self, url: &str, body: String) -> Result<(String, Duration), Error> {
        crate::refuse_clear_text(url, "the OAuth token URL")?;
        let resp = self
            .http
            .post(url)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await
            .map_err(|e| {
                Error::Unreached(format!("oauth token request: {}", format_reqwest_error(&e)))
            })?;
        let status = resp.status().as_u16();
        let bytes = resp.bytes().await.map_err(|e| {
            Error::Unreached(format!("oauth token body: {}", format_reqwest_error(&e)))
        })?;
        if status >= 300 {
            return Err(Error::Said(
                status,
                String::from_utf8_lossy(&bytes).trim().to_string(),
            ));
        }
        let parsed: Value = serde_json::from_slice(&bytes)
            .map_err(|e| Error::Unreached(format!("oauth token JSON: {e}")))?;
        parse_oauth_token_value(&parsed, "oauth response")
    }

    fn gcloud_config_dir(&self) -> Option<PathBuf> {
        if let Some(dir) = &self.gcloud_config_dir_override {
            return Some(dir.clone());
        }
        if let Some(cfg) = crate::env_nonempty("CLOUDSDK_CONFIG") {
            return Some(PathBuf::from(cfg));
        }
        crate::env_nonempty("HOME").map(|home| PathBuf::from(home).join(".config").join("gcloud"))
    }

    fn has_agent_gcloud_config(&self) -> bool {
        self.gcloud_config_dir()
            .map(|dir| dir.join("configurations").join("config_agent").is_file())
            .unwrap_or(false)
    }

    /// Runs `gcloud` with `args` and returns the token it prints, which says nothing of its life.
    async fn run_gcloud_token_cmd(&self, args: &[String]) -> Result<String, Error> {
        let has_explicit_config = match &self.gcloud_active_config_override {
            Some(Some(name)) => !name.trim().is_empty(),
            Some(None) => false,
            None => {
                crate::env_nonempty("CLOUDSDK_ACTIVE_CONFIG_NAME").is_some()
                    || crate::env_nonempty("CLOUDSDK_CORE_ACCOUNT").is_some()
            }
        };
        let can_agent_fallback = !has_explicit_config && self.has_agent_gcloud_config();
        let ovr = &self.gcloud_active_config_override;
        let out = self.run_gcloud_once(args, ovr).await?;
        let out = if !out.status.success() && can_agent_fallback {
            let mut agent_args = vec!["--configuration".to_string(), "agent".to_string()];
            agent_args.extend(args.iter().cloned());
            self.run_gcloud_once(&agent_args, ovr).await?
        } else {
            out
        };

        if !out.status.success() {
            return Err(Error::Unreached(format!(
                "gcloud {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if token.is_empty() {
            return Err(Error::Unreached(format!(
                "gcloud {} returned empty output",
                args.join(" ")
            )));
        }
        Ok(token)
    }

    /// Runs `gcloud` once, with a deadline of its own (crux#639): past it the child is killed
    /// (`kill_on_drop`) and the run fails, with no fallback tried, so a stall costs one deadline.
    async fn run_gcloud_once(
        &self,
        args: &[String],
        ovr: &Option<Option<String>>,
    ) -> Result<std::process::Output, Error> {
        let mut cmd = tokio::process::Command::new(&self.gcloud_bin);
        cmd.args(args)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        match ovr {
            Some(None) => {
                cmd.env_remove("CLOUDSDK_ACTIVE_CONFIG_NAME")
                    .env_remove("CLOUDSDK_CORE_ACCOUNT");
            }
            Some(Some(name)) => {
                cmd.env("CLOUDSDK_ACTIVE_CONFIG_NAME", name)
                    .env_remove("CLOUDSDK_CORE_ACCOUNT");
            }
            None => {}
        }
        match tokio::time::timeout(self.gcloud_deadline, cmd.output()).await {
            Ok(out) => out.map_err(|e| Error::Unreached(format!("gcloud {}: {e}", args.join(" ")))),
            Err(_) => Err(Error::Unreached(format!(
                "gcloud {} gave no token within {} s, so it was stopped",
                args.join(" "),
                self.gcloud_deadline.as_secs_f64()
            ))),
        }
    }

    async fn fetch_impersonated_token(&self, account: &str) -> Result<(String, Duration), Error> {
        let account = account.trim();
        if account.is_empty() {
            return Err(Error::Unreached(
                "impersonate account cannot be empty".into(),
            ));
        }
        if !self.allow_gcloud_cli {
            return Err(Error::Unreached(
                "gcloud CLI disabled for impersonated token source".into(),
            ));
        }
        let args = vec![
            "auth".to_string(),
            "print-access-token".to_string(),
            format!("--impersonate-service-account={account}"),
            "--quiet".to_string(),
        ];
        let token = self.run_gcloud_token_cmd(&args).await?;
        Ok((token, GCLOUD_IMPERSONATED_LIFE))
    }
}

fn required_str<'a>(val: &'a Value, name: &str, kind: &str) -> Result<&'a str, Error> {
    val.get(name)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::Unreached(format!("{kind} missing {name}")))
}

fn parse_oauth_token_value(parsed: &Value, label: &str) -> Result<(String, Duration), Error> {
    let token = parsed
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::Unreached(format!("{label} missing access_token")))?;
    let expires_in = parsed
        .get("expires_in")
        .and_then(Value::as_u64)
        .unwrap_or(3600);
    Ok((token.to_string(), Duration::from_secs(expires_in)))
}
