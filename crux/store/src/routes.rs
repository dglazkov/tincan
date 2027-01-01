//! Axum route helpers for authenticated private media signed URLs and `Host`-verified
//! sandboxed HTML artifact serving (`/v/{pass}/{*file}`).

// arch: client

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, Response, StatusCode, Uri};
use axum::routing::get;
use axum::Router;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::firestore::{Document, Firestore};
use crate::signed_url::SignedUrlMinter;
use crate::storage::{ByteRange, RangeRead, Storage, DEFAULT_BLOB_PREFIX};
use crate::{parse_rfc3339_unix, unix_seconds, Error};

/// Hard maximum lifetime for `sandbox_passes/{pass}` documents: 12 hours.
pub const MAX_SANDBOX_PASS_TTL: Duration = Duration::from_secs(12 * 3600);

/// Bytes of system randomness in a name from [`new_sandbox_pass_name`]: 128 bits.
const SANDBOX_PASS_NAME_BYTES: usize = 16;

/// Makes the name of a new sandbox pass, `{pass}` of `/v/{pass}/{*file}`: 128 bits of the system's randomness in
/// base64url, 22 letters, digits, dashes and underscores.
///
/// The name is the only key to the pass's page, so a server makes every one here and takes none from its caller.
pub fn new_sandbox_pass_name() -> Result<String, Error> {
    let mut bytes = [0u8; SANDBOX_PASS_NAME_BYTES];
    getrandom::getrandom(&mut bytes)
        .map_err(|err| Error::Unreached(format!("no system randomness: {err}")))?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
}

/// Default Firestore collection holding short-lived sandbox artifact passes.
pub const DEFAULT_PASSES_COLLECTION: &str = "sandbox_passes";

/// JSON response returned by the private media signed-URL route, with the whole signed URL. Its `Debug`
/// says the URL with `X-Goog-Signature=<redacted>`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedMediaResponse {
    pub url: String,
    pub expires_at: String,
}

impl std::fmt::Debug for SignedMediaResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignedMediaResponse")
            .field("url", &crate::signed_url::UnsignedUrl(&self.url))
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// Verified caller context passed to the application's async ACL check. Its `Debug` never says the
/// caller's ID token.
#[derive(Clone)]
pub struct MediaAccessRequest {
    pub token: ::auth::Token,
    pub id_token: String,
    pub path: String,
}

impl std::fmt::Debug for MediaAccessRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaAccessRequest")
            .field("token", &self.token)
            .field("id_token", &format_args!("<redacted>"))
            .field("path", &self.path)
            .finish()
    }
}

/// Decision returned by a caller-supplied async ACL / Firestore check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MediaAccess {
    /// Allow signing `req.path` directly.
    Allow,
    /// Allow signing a specific resolved storage object path.
    AllowObject(String),
    /// Deny access (`403 Forbidden`).
    Deny,
    /// Asset does not exist (`404 Not Found`).
    NotFound,
}

/// Error returned by a caller-supplied async ACL / Firestore check.
#[derive(Clone, Debug)]
pub enum MediaAccessError {
    BadRequest(String),
    Forbidden(String),
    NotFound(String),
    Unavailable(String),
}

/// Async ACL / Firestore authorization callback for private media signed-URL minting.
pub trait MediaAuthorizer: Send + Sync + 'static {
    fn authorize(
        &self,
        req: MediaAccessRequest,
    ) -> impl Future<Output = Result<MediaAccess, MediaAccessError>> + Send;
}

impl<F, Fut> MediaAuthorizer for F
where
    F: Fn(MediaAccessRequest) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<MediaAccess, MediaAccessError>> + Send,
{
    fn authorize(
        &self,
        req: MediaAccessRequest,
    ) -> impl Future<Output = Result<MediaAccess, MediaAccessError>> + Send {
        (self)(req)
    }
}

struct MediaRouteState<A> {
    auth: Arc<::auth::Auth>,
    signer: Arc<SignedUrlMinter>,
    ttl: Option<Duration>,
    authorizer: Arc<A>,
}

impl<A> Clone for MediaRouteState<A> {
    fn clone(&self) -> Self {
        Self {
            auth: self.auth.clone(),
            signer: self.signer.clone(),
            ttl: self.ttl,
            authorizer: self.authorizer.clone(),
        }
    }
}

/// Builds an Axum router for minting private media signed URLs (`GET /?path=...` and
/// `GET /{*path}`), verifying Firebase ID tokens via `auth::Auth::verify`, invoking `authorizer`,
/// and returning JSON `{ url, expiresAt }`.
pub fn media_url_router<A: MediaAuthorizer>(
    auth: Arc<::auth::Auth>,
    signer: Arc<SignedUrlMinter>,
    ttl: Option<Duration>,
    authorizer: A,
) -> Router {
    let state = MediaRouteState {
        auth,
        signer,
        ttl,
        authorizer: Arc::new(authorizer),
    };
    Router::new()
        .route("/", get(media_query_handler::<A>))
        .route("/{*path}", get(media_path_handler::<A>))
        .with_state(state)
}

async fn media_query_handler<A: MediaAuthorizer>(
    State(state): State<MediaRouteState<A>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response<Body> {
    let path = uri
        .query()
        .and_then(|q| {
            form_urlencoded::parse(q.as_bytes())
                .find(|(k, _)| k == "path")
                .map(|(_, v)| v.into_owned())
        })
        .unwrap_or_default();
    handle_media_url(
        &state.auth,
        &state.signer,
        &headers,
        &path,
        state.ttl,
        |req| state.authorizer.authorize(req),
    )
    .await
}

async fn media_path_handler<A: MediaAuthorizer>(
    State(state): State<MediaRouteState<A>>,
    headers: HeaderMap,
    Path(path): Path<String>,
) -> Response<Body> {
    handle_media_url(
        &state.auth,
        &state.signer,
        &headers,
        &path,
        state.ttl,
        |req| state.authorizer.authorize(req),
    )
    .await
}

/// Standalone handler helper for routes that verify `Authorization: Bearer <idToken>`, run an
/// async ACL check, and return JSON `{ "url": ..., "expiresAt": ... }`.
pub async fn handle_media_url<F, Fut>(
    auth: &::auth::Auth,
    signer: &SignedUrlMinter,
    headers: &HeaderMap,
    raw_path: &str,
    ttl: Option<Duration>,
    acl_check: F,
) -> Response<Body>
where
    F: FnOnce(MediaAccessRequest) -> Fut,
    Fut: Future<Output = Result<MediaAccess, MediaAccessError>>,
{
    let Some(id_token) = bearer_token(headers) else {
        return json_error(StatusCode::UNAUTHORIZED, "Missing Bearer ID token.");
    };
    let token = match auth.verify(id_token).await {
        Ok(t) => t,
        Err(::auth::Refused::Invalid(_)) => {
            return json_error(StatusCode::UNAUTHORIZED, "Invalid sign-in token.");
        }
        Err(::auth::Refused::NotLetIn) => {
            return json_error(StatusCode::FORBIDDEN, "Access denied.");
        }
        Err(::auth::Refused::Unready(why)) => {
            // The verifier's words name its keys URL, an HTTP status or the body it could not read:
            // they go to the log on one line (`Debug` escapes them), never to an unsigned caller.
            eprintln!("store: Auth verifier unavailable. {why:?}");
            return json_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Auth verifier unavailable.",
            );
        }
    };
    let Some(path) = safe_relative_path(raw_path) else {
        return json_error(StatusCode::BAD_REQUEST, "Invalid media path.");
    };
    let access = match acl_check(MediaAccessRequest {
        token,
        id_token: id_token.to_string(),
        path: path.clone(),
    })
    .await
    {
        Ok(a) => a,
        Err(MediaAccessError::BadRequest(msg)) => return json_error(StatusCode::BAD_REQUEST, &msg),
        Err(MediaAccessError::Forbidden(msg)) => return json_error(StatusCode::FORBIDDEN, &msg),
        Err(MediaAccessError::NotFound(msg)) => return json_error(StatusCode::NOT_FOUND, &msg),
        Err(MediaAccessError::Unavailable(msg)) => {
            return json_error(StatusCode::SERVICE_UNAVAILABLE, &msg);
        }
    };
    let object = match access {
        MediaAccess::Allow => path,
        MediaAccess::AllowObject(obj) => match safe_relative_path(&obj) {
            Some(clean) => clean,
            None => return json_error(StatusCode::BAD_REQUEST, "Invalid resolved object path."),
        },
        MediaAccess::Deny => return json_error(StatusCode::FORBIDDEN, "Access denied."),
        MediaAccess::NotFound => return json_error(StatusCode::NOT_FOUND, "Media not found."),
    };
    let signed = match signer.sign_get(&object, ttl).await {
        Ok(s) => s,
        Err(err) => {
            return upstream_failed("Failed to sign media URL.", &err);
        }
    };
    let body = serde_json::to_string(&SignedMediaResponse {
        url: signed.url,
        expires_at: signed.expires_at,
    })
    .expect("SignedMediaResponse serializes");
    json_response(StatusCode::OK, body)
}

/// Policy controlling when [`sandbox_router`] trusts `X-Forwarded-Host` ahead of `Host`. Its `Debug`
/// never says the proxy's secret.
#[derive(Clone, Default, PartialEq, Eq)]
pub enum ForwardedHostTrust {
    /// Ignore `X-Forwarded-Host` and require `Host` itself to match `sandbox_host` (default).
    #[default]
    None,
    /// Trust `X-Forwarded-Host` only when the request carries a matching single proxy secret
    /// header (verified in constant time) and, when `upstream_hosts` is non-empty, `Host`
    /// matches one of those expected backend hosts.
    ProxySecret {
        /// Header name carrying the shared proxy secret (for example, `"x-sandbox-proxy-secret"`).
        header: String,
        /// Expected secret value verified in constant time (empty secrets always fail).
        secret: String,
        /// Optional allowlist of upstream `Host` values expected from the trusted proxy. When
        /// empty, any valid single `Host` is accepted alongside the matching secret header.
        upstream_hosts: Vec<String>,
    },
    /// Trust `X-Forwarded-Host` only when `Host` matches one of the configured private-ingress
    /// backend hosts (empty lists always fail).
    ///
    /// Use only when direct internet access to those backend hosts is blocked (for example,
    /// behind internal ingress or a private reverse proxy); public Cloud Run `*.run.app` hosts
    /// allow direct callers to spoof `X-Forwarded-Host` unless guarded by a secret or private
    /// ingress.
    TrustedUpstreamHosts(Vec<String>),
}

impl std::fmt::Debug for ForwardedHostTrust {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::ProxySecret {
                header,
                secret: _,
                upstream_hosts,
            } => f
                .debug_struct("ProxySecret")
                .field("header", header)
                .field("secret", &format_args!("<redacted>"))
                .field("upstream_hosts", upstream_hosts)
                .finish(),
            Self::TrustedUpstreamHosts(hosts) => {
                f.debug_tuple("TrustedUpstreamHosts").field(hosts).finish()
            }
        }
    }
}

/// Configuration for the `Host`-checked `/v/{pass}/{*file}` sandboxed HTML artifact router.
#[derive(Clone)]
pub struct SandboxConfig {
    /// Expected sandbox hostname (e.g. `{project}-content.web.app` or explicit test host).
    pub sandbox_host: String,
    /// Allowed `frame-ancestors` origins (e.g. `["https://myproj.web.app"]`).
    pub app_origins: Vec<String>,
    pub firestore: Arc<Firestore>,
    pub storage: Arc<Storage>,
    /// Firestore collection holding pass documents (defaults to `"sandbox_passes"`).
    pub passes_collection: String,
    /// Prefix prepended when a pass references a bare SHA-256 hex digest (defaults to `"blobs"`).
    pub blob_prefix: String,
    /// Keeps the sandboxed document in an opaque origin (`sandbox allow-scripts`) when `false`
    /// (the default).
    pub allow_same_origin: bool,
    /// Controls when `X-Forwarded-Host` is trusted ahead of `Host` (defaults to
    /// [`ForwardedHostTrust::None`]).
    pub forwarded_host_trust: ForwardedHostTrust,
}

impl SandboxConfig {
    pub fn new(
        sandbox_host: impl Into<String>,
        app_origins: Vec<String>,
        firestore: Arc<Firestore>,
        storage: Arc<Storage>,
    ) -> Self {
        Self {
            sandbox_host: sandbox_host.into(),
            app_origins,
            firestore,
            storage,
            passes_collection: DEFAULT_PASSES_COLLECTION.to_string(),
            blob_prefix: DEFAULT_BLOB_PREFIX.to_string(),
            allow_same_origin: false,
            forwarded_host_trust: ForwardedHostTrust::None,
        }
    }

    /// Configures `sandbox_host` as `{project}-content.web.app`.
    pub fn for_project(
        project: &str,
        app_origins: Vec<String>,
        firestore: Arc<Firestore>,
        storage: Arc<Storage>,
    ) -> Self {
        Self::new(
            format!("{project}-content.web.app"),
            app_origins,
            firestore,
            storage,
        )
    }

    /// Configures how `X-Forwarded-Host` is trusted for proxied or rewritten requests.
    pub fn with_forwarded_host_trust(mut self, trust: ForwardedHostTrust) -> Self {
        self.forwarded_host_trust = trust;
        self
    }
}

/// Mounts the `/v/{pass}/{*file}` (and `/v/{pass}`, `/v/{pass}/`) sandboxed artifact router.
pub fn sandbox_router(config: SandboxConfig) -> Router {
    let state = Arc::new(config);
    Router::new()
        .route("/v/{pass}", get(sandbox_index).head(sandbox_index))
        .route("/v/{pass}/", get(sandbox_index).head(sandbox_index))
        .route("/v/{pass}/{*file}", get(sandbox_file).head(sandbox_file))
        .fallback(sandbox_method_or_not_found)
        .with_state(state)
}

async fn sandbox_method_or_not_found(method: Method) -> Response<Body> {
    if method != Method::GET && method != Method::HEAD {
        let mut resp = json_error(StatusCode::METHOD_NOT_ALLOWED, "GET or HEAD only.");
        resp.headers_mut()
            .insert(header::ALLOW, "GET, HEAD".parse().unwrap());
        return resp;
    }
    json_error(StatusCode::NOT_FOUND, "Not found.")
}

async fn sandbox_index(
    State(cfg): State<Arc<SandboxConfig>>,
    method: Method,
    headers: HeaderMap,
    Path(pass): Path<String>,
) -> Response<Body> {
    serve_sandbox(&cfg, &method, &headers, &pass, "index.html").await
}

async fn sandbox_file(
    State(cfg): State<Arc<SandboxConfig>>,
    method: Method,
    headers: HeaderMap,
    Path((pass, file)): Path<(String, String)>,
) -> Response<Body> {
    let file = if file.is_empty() {
        "index.html".to_string()
    } else {
        file
    };
    serve_sandbox(&cfg, &method, &headers, &pass, &file).await
}

async fn serve_sandbox(
    cfg: &SandboxConfig,
    method: &Method,
    headers: &HeaderMap,
    pass: &str,
    raw_file: &str,
) -> Response<Body> {
    if !host_matches_with_trust(headers, &cfg.sandbox_host, &cfg.forwarded_host_trust) {
        return json_error(
            StatusCode::FORBIDDEN,
            "Sandboxed artifacts must be requested on sandboxHost.",
        );
    }
    if !valid_pass_id(pass) {
        return json_error(StatusCode::FORBIDDEN, "Invalid sandbox pass.");
    }
    let Some(file) = safe_relative_path(raw_file) else {
        return json_error(StatusCode::BAD_REQUEST, "Invalid artifact file path.");
    };

    let pass_path = format!("{}/{pass}", cfg.passes_collection.trim_matches('/'));
    let doc = match cfg.firestore.get_raw(&pass_path).await {
        Ok(Some(doc)) => doc,
        Ok(None) => return json_error(StatusCode::FORBIDDEN, "Sandbox pass not found."),
        Err(err) => {
            return upstream_failed("Failed to verify sandbox pass.", &err);
        }
    };

    if let Err(reason) = validate_pass_expiry(&doc, SystemTime::now()) {
        return json_error(StatusCode::FORBIDDEN, reason);
    }

    let Some(resolved) = resolve_pass_object(&doc, &file, &cfg.blob_prefix) else {
        return json_error(StatusCode::NOT_FOUND, "Artifact file not in sandbox pass.");
    };
    let Some(object) = safe_relative_path(&resolved.object) else {
        return json_error(StatusCode::FORBIDDEN, "Invalid artifact storage reference.");
    };

    let is_head = *method == Method::HEAD;
    let range_hdr = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let csp = sandbox_csp(cfg);

    if is_head || !range_hdr.is_empty() {
        let meta = match cfg.storage.metadata(&object).await {
            Ok(Some(meta)) => meta,
            Ok(None) => return json_error(StatusCode::NOT_FOUND, "Artifact object not found."),
            Err(err) => return upstream_failed("Failed to load artifact.", &err),
        };
        let total = meta.size;
        let meta_ct = meta.content_type;
        let content_type = resolve_sandbox_content_type(
            resolved.content_type.as_deref(),
            resolved.pinned_name,
            &file,
            Some(meta_ct.as_str()),
        );
        match server::ranged(range_hdr, total) {
            server::Ranged::Whole if is_head => {
                return build_sandbox_response(
                    StatusCode::OK,
                    &content_type,
                    &csp,
                    None,
                    total,
                    Bytes::new(),
                    true,
                );
            }
            server::Ranged::Whole => {}
            server::Ranged::Part(first, last) if is_head => {
                let part_len = last - first + 1;
                return build_sandbox_response(
                    StatusCode::PARTIAL_CONTENT,
                    &content_type,
                    &csp,
                    Some(format!("bytes {first}-{last}/{total}")),
                    part_len,
                    Bytes::new(),
                    true,
                );
            }
            server::Ranged::Part(first, last) => {
                return match cfg
                    .storage
                    .download_range(&object, ByteRange::inclusive(first, last))
                    .await
                {
                    Ok(RangeRead::Partial(dl)) => {
                        let part_ct = resolve_sandbox_content_type(
                            resolved.content_type.as_deref(),
                            resolved.pinned_name,
                            &file,
                            dl.content_type.as_deref().or(Some(meta_ct.as_str())),
                        );
                        if let Some(cr) = dl.content_range {
                            let actual_last = cr.end.unwrap_or(last);
                            let actual_total = cr.total_size.unwrap_or(total);
                            let len = dl.bytes.len() as u64;
                            build_sandbox_response(
                                StatusCode::PARTIAL_CONTENT,
                                &part_ct,
                                &csp,
                                Some(format!("bytes {first}-{actual_last}/{actual_total}")),
                                len,
                                dl.bytes,
                                false,
                            )
                        } else {
                            let actual_total = dl.bytes.len() as u64;
                            if first >= actual_total {
                                return range_not_satisfiable(actual_total);
                            }
                            let actual_last = last.min(actual_total - 1);
                            let slice = dl.bytes.slice(first as usize..=actual_last as usize);
                            let len = slice.len() as u64;
                            build_sandbox_response(
                                StatusCode::PARTIAL_CONTENT,
                                &part_ct,
                                &csp,
                                Some(format!("bytes {first}-{actual_last}/{actual_total}")),
                                len,
                                slice,
                                false,
                            )
                        }
                    }
                    Ok(RangeRead::NotSatisfiable { total_size, .. }) => {
                        range_not_satisfiable(total_size.unwrap_or(total))
                    }
                    Err(err) if err.is_not_found() => {
                        json_error(StatusCode::NOT_FOUND, "Artifact object not found.")
                    }
                    Err(err) => upstream_failed("Failed to load artifact.", &err),
                };
            }
            server::Ranged::Outside => {
                return range_not_satisfiable(total);
            }
        }
    }

    let (bytes, storage_ct) = match cfg.storage.download_with_content_type(&object).await {
        Ok(res) => res,
        Err(err) if err.is_not_found() => {
            return json_error(StatusCode::NOT_FOUND, "Artifact object not found.");
        }
        Err(err) => {
            return upstream_failed("Failed to load artifact.", &err);
        }
    };

    let content_type = resolve_sandbox_content_type(
        resolved.content_type.as_deref(),
        resolved.pinned_name,
        &file,
        storage_ct.as_deref(),
    );
    let total = bytes.len() as u64;
    build_sandbox_response(
        StatusCode::OK,
        &content_type,
        &csp,
        None,
        total,
        bytes,
        false,
    )
}

fn resolve_sandbox_content_type(
    resolved_ct: Option<&str>,
    pinned_name: bool,
    file: &str,
    storage_ct: Option<&str>,
) -> String {
    valid_header_ct(resolved_ct.map(str::to_string))
        .or_else(|| {
            if !pinned_name {
                return None;
            }
            let inferred = server::content_type(file);
            (inferred != "application/octet-stream").then(|| inferred.to_string())
        })
        .or_else(|| valid_header_ct(storage_ct.map(str::to_string)))
        .unwrap_or_else(|| "application/octet-stream".to_string())
}

fn range_not_satisfiable(total: u64) -> Response<Body> {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_RANGE,
        format!("bytes */{total}").parse().unwrap(),
    );
    h.insert(header::ACCEPT_RANGES, "bytes".parse().unwrap());
    h.insert(header::CONTENT_LENGTH, "0".parse().unwrap());
    h.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    resp
}

fn build_sandbox_response(
    status: StatusCode,
    content_type: &str,
    csp: &str,
    content_range: Option<String>,
    content_len: u64,
    bytes: Bytes,
    is_head: bool,
) -> Response<Body> {
    let mut resp = Response::new(if is_head {
        Body::empty()
    } else {
        Body::from(bytes)
    });
    *resp.status_mut() = status;
    let ct_header = HeaderValue::from_str(content_type)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
    let csp_header = HeaderValue::from_str(csp).unwrap_or_else(|_| {
        HeaderValue::from_static("sandbox allow-scripts; frame-ancestors 'none'")
    });
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, ct_header);
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let Ok(len_header) = HeaderValue::from_str(&content_len.to_string()) {
        h.insert(header::CONTENT_LENGTH, len_header);
    }
    if let Some(cr) = content_range {
        if let Ok(cr_header) = HeaderValue::from_str(&cr) {
            h.insert(header::CONTENT_RANGE, cr_header);
        }
    }
    h.insert(header::CONTENT_SECURITY_POLICY, csp_header);
    h.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    h.insert(header::CACHE_CONTROL, "private, no-store".parse().unwrap());
    h.insert("x-robots-tag", "noindex".parse().unwrap());
    h.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    resp
}

fn sandbox_csp(cfg: &SandboxConfig) -> String {
    let ancestors = if cfg.app_origins.is_empty() {
        "'none'".to_string()
    } else {
        cfg.app_origins.join(" ")
    };
    let sandbox_directive = if cfg.allow_same_origin {
        "sandbox allow-scripts allow-same-origin"
    } else {
        "sandbox allow-scripts"
    };
    format!(
        "default-src 'self' data: blob: 'unsafe-inline'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors {ancestors}; {sandbox_directive}"
    )
}

struct ResolvedObject {
    object: String,
    content_type: Option<String>,
    /// True only when the URL path matched a server-controlled filename (`files` key or `fileName`/`file`).
    pinned_name: bool,
}

fn resolve_pass_object(doc: &Document, file: &str, blob_prefix: &str) -> Option<ResolvedObject> {
    if let Some(files) = doc.fields.get("files").and_then(Value::as_object) {
        let entry = files.get(file)?;
        return resolve_entry(entry, blob_prefix);
    }
    let pinned_name = if let Some(expected) = doc
        .fields
        .get("fileName")
        .or_else(|| doc.fields.get("file"))
        .and_then(Value::as_str)
    {
        if expected != file {
            return None;
        }
        true
    } else {
        false
    };
    let content_type = doc
        .fields
        .get("contentType")
        .and_then(Value::as_str)
        .map(String::from);
    let object = resolve_object_or_sha256(&doc.fields, blob_prefix)?;
    Some(ResolvedObject {
        object,
        content_type,
        pinned_name,
    })
}

fn resolve_entry(entry: &Value, blob_prefix: &str) -> Option<ResolvedObject> {
    match entry {
        Value::String(s) => Some(ResolvedObject {
            object: normalize_blob_ref(s, blob_prefix),
            content_type: None,
            pinned_name: true,
        }),
        Value::Object(map) => {
            let content_type = map
                .get("contentType")
                .and_then(Value::as_str)
                .map(String::from);
            let object = resolve_object_or_sha256(map, blob_prefix)?;
            Some(ResolvedObject {
                object,
                content_type,
                pinned_name: true,
            })
        }
        _ => None,
    }
}

fn resolve_object_or_sha256(
    fields: &serde_json::Map<String, Value>,
    blob_prefix: &str,
) -> Option<String> {
    if let Some(obj) = fields
        .get("object")
        .or_else(|| fields.get("path"))
        .or_else(|| fields.get("blob"))
        .and_then(Value::as_str)
    {
        return Some(normalize_blob_ref(obj, blob_prefix));
    }
    if let Some(sha) = fields.get("sha256").and_then(Value::as_str) {
        return join_sha256_blob(sha, blob_prefix);
    }
    None
}

fn join_sha256_blob(sha: &str, blob_prefix: &str) -> Option<String> {
    if sha.len() != 64 || !sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let prefix = blob_prefix.trim_matches('/');
    if prefix.is_empty() {
        Some(sha.to_string())
    } else {
        Some(format!("{prefix}/{sha}"))
    }
}

fn normalize_blob_ref(raw: &str, blob_prefix: &str) -> String {
    let trimmed = raw.trim().trim_start_matches('/');
    if trimmed.contains('/') {
        trimmed.to_string()
    } else {
        let prefix = blob_prefix.trim_matches('/');
        if prefix.is_empty() {
            trimmed.to_string()
        } else {
            format!("{prefix}/{trimmed}")
        }
    }
}

fn validate_pass_expiry(doc: &Document, now: SystemTime) -> Result<(), &'static str> {
    let Some(expires_val) = doc.fields.get("expiresAt") else {
        return Err("Sandbox pass missing expiresAt.");
    };
    let Some(expires_unix) = parse_timestamp_value(expires_val) else {
        return Err("Sandbox pass has invalid expiresAt.");
    };
    let now_unix = unix_seconds(now);
    if now_unix >= expires_unix {
        return Err("Sandbox pass expired.");
    }
    let max_secs = MAX_SANDBOX_PASS_TTL.as_secs();
    if expires_unix.saturating_sub(now_unix) > max_secs {
        return Err("Sandbox pass exceeds 12-hour maximum lifetime.");
    }
    let issued_unix = doc
        .fields
        .get("createdAt")
        .or_else(|| doc.fields.get("issuedAt"))
        .and_then(parse_timestamp_value)
        .or_else(|| doc.create_time.as_deref().and_then(parse_rfc3339_unix));
    if let Some(issued) = issued_unix {
        if expires_unix.saturating_sub(issued) > max_secs {
            return Err("Sandbox pass lifetime exceeds 12-hour cap.");
        }
    }
    Ok(())
}

fn parse_timestamp_value(v: &Value) -> Option<u64> {
    match v {
        Value::String(s) => parse_rfc3339_unix(s),
        Value::Number(n) => n.as_u64(),
        _ => None,
    }
}

fn valid_header_ct(ct: Option<String>) -> Option<String> {
    let ct = ct?;
    let trimmed = ct.trim();
    (!trimmed.is_empty() && HeaderValue::from_str(trimmed).is_ok()).then(|| trimmed.to_string())
}

fn single_host_header(headers: &HeaderMap, name: header::HeaderName) -> Result<Option<String>, ()> {
    let values: Vec<_> = headers.get_all(name).iter().collect();
    if values.is_empty() {
        return Ok(None);
    }
    if values.len() > 1 {
        // Refuse repeated Host / X-Forwarded-Host lines to prevent proxy/app desync.
        return Err(());
    }
    let Ok(s) = values[0].to_str() else {
        return Err(());
    };
    if s.contains(',') {
        // Refuse ambiguous multi-host forwarding or Host headers.
        return Err(());
    }
    Ok(Some(s.trim().to_ascii_lowercase()))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= usize::from(x ^ y);
    }
    diff == 0
}

fn host_value_matches(incoming_raw: &str, expected_raw: &str) -> bool {
    let expected = expected_raw.trim().to_ascii_lowercase();
    if expected.is_empty()
        || incoming_raw.is_empty()
        || incoming_raw.contains('/')
        || incoming_raw.contains('@')
        || incoming_raw.chars().any(|c| c.is_whitespace())
    {
        return false;
    }

    if expected.contains(':') {
        incoming_raw == expected
    } else if incoming_raw == expected {
        true
    } else if let Some((h, port)) = incoming_raw.split_once(':') {
        h == expected && !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())
    } else {
        false
    }
}

fn any_host_matches(incoming: Option<&str>, allowed: &[String]) -> bool {
    let Some(incoming) = incoming else {
        return false;
    };
    allowed.iter().any(|pat| host_value_matches(incoming, pat))
}

fn single_secret_matches(headers: &HeaderMap, header_name: &str, expected_secret: &str) -> bool {
    if expected_secret.is_empty() {
        return false;
    }
    let Ok(name) = header::HeaderName::from_bytes(header_name.trim().as_bytes()) else {
        return false;
    };
    let mut values = headers.get_all(name).iter();
    let Some(first) = values.next() else {
        return false;
    };
    if values.next().is_some() {
        return false;
    }
    constant_time_eq(first.as_bytes(), expected_secret.as_bytes())
}

/// Checks `Host` against `expected_host`, ignoring untrusted `X-Forwarded-Host` headers.
pub fn host_matches(headers: &HeaderMap, expected_host: &str) -> bool {
    host_matches_with_trust(headers, expected_host, &ForwardedHostTrust::None)
}

/// Checks `Host` (and `X-Forwarded-Host` when explicitly authorized by `trust`) against
/// `expected_host`.
pub fn host_matches_with_trust(
    headers: &HeaderMap,
    expected_host: &str,
    trust: &ForwardedHostTrust,
) -> bool {
    if expected_host.trim().is_empty() {
        return false;
    }
    let Ok(host) = single_host_header(headers, header::HOST) else {
        return false;
    };

    if matches!(trust, ForwardedHostTrust::None) {
        return host
            .as_deref()
            .is_some_and(|h| host_value_matches(h, expected_host));
    }

    let Ok(xfh) = single_host_header(headers, header::HeaderName::from_static("x-forwarded-host"))
    else {
        return false;
    };
    let Some(xfh) = xfh else {
        return host
            .as_deref()
            .is_some_and(|h| host_value_matches(h, expected_host));
    };

    let trusted = match trust {
        ForwardedHostTrust::None => unreachable!(),
        ForwardedHostTrust::ProxySecret {
            header,
            secret,
            upstream_hosts,
        } => {
            single_secret_matches(headers, header, secret)
                && host.as_deref().is_some_and(|h| {
                    !h.is_empty()
                        && (upstream_hosts.is_empty() || any_host_matches(Some(h), upstream_hosts))
                })
        }
        ForwardedHostTrust::TrustedUpstreamHosts(upstream_hosts) => {
            !upstream_hosts.is_empty() && any_host_matches(host.as_deref(), upstream_hosts)
        }
    };

    trusted && host_value_matches(&xfh, expected_host)
}

/// A pass made before [`new_sandbox_pass_name`] may have a shorter name, and is served until it expires: the starter's
/// rules refuse a short name where one is written (crux#381).
fn valid_pass_id(pass: &str) -> bool {
    !pass.is_empty()
        && pass.len() <= 128
        && pass
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A media path as the route takes it: leading `/`s dropped, then an object name as it stands
/// (`crate::object_name_as_it_stands`). A segment beginning or ending with whitespace is refused, not trimmed, so the
/// path the authorizer judges is byte for byte the object signed or served (`crux#657`).
fn safe_relative_path(raw: &str) -> Option<String> {
    let path = raw.trim_start_matches('/');
    crate::object_name_as_it_stands(path).then(|| path.to_string())
}

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    let (scheme, tok) = raw.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("Bearer") {
        return None;
    }
    let tok = tok.trim();
    (!tok.is_empty()).then_some(tok)
}

fn json_response(status: StatusCode, body: String) -> Response<Body> {
    let mut resp = Response::new(Body::from(body));
    *resp.status_mut() = status;
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        "application/json; charset=utf-8".parse().unwrap(),
    );
    h.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    h.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    resp
}

/// Answers `503` with `what` alone: Google's words, which name projects, accounts and permissions, go
/// to the server's log (on one line, as `Debug` escapes them) and never to whoever asked.
fn upstream_failed(what: &str, err: &crate::Error) -> Response<Body> {
    eprintln!("store: {what} {err:?}");
    json_error(StatusCode::SERVICE_UNAVAILABLE, what)
}

fn json_error(status: StatusCode, why: &str) -> Response<Body> {
    json_response(status, json!({ "error": why }).to_string())
}

#[cfg(test)]
#[path = "tests/route_helpers.rs"]
mod tests;
