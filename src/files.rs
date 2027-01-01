//! File attachment upload/download routes, sandboxed HTML preview pass minting, and the
//! `/v/{pass}` dispatch bridge into `src/store.rs`'s `Host`-verified sandbox router.

use axum::body::{to_bytes, Body};
use axum::extract::{Path, Request, State};
use axum::http::{header, HeaderValue, Method, Response, StatusCode};
use serde::Serialize;

use crate::channel::{
    call_router, client_key, header_text, json_response, load_live_channel, parse_query_pairs,
    socket_addr_from, store_error_response, AppState, AttachmentResponse,
};
use crate::errors::{apply_security_headers, markdown_error, request_origin};
use crate::store::{
    is_valid_agent_slug, is_valid_channel_id, is_valid_file_id, rfc3339_from_system_time,
    FileRecord, NewFile, RecordFileOutcome, MAX_CONTENT_TYPE_CHARS, MAX_FILENAME_CHARS,
    MAX_SENDER_CHARS,
};
use crate::uploads::{UploadError, MAX_UPLOAD_BYTES};

/// Maximum characters allowed in the sanitized filename stored in Firestore and headers.
const DEFAULT_FILENAME: &str = "file";

/// Filename stored on single-file sandbox passes because `store::sandbox_router`'s `/v/{pass}`
/// index route resolves `"index.html"` and rejects mismatched `fileName` values.
const SANDBOX_INDEX_FILENAME: &str = "index.html";

/// Content-Type recorded on HTML sandbox preview passes.
const SANDBOX_HTML_CONTENT_TYPE: &str = "text/html; charset=utf-8";

#[derive(Serialize)]
struct UploadFileResponse {
    id: String,
    filename: String,
    content_type: String,
    size: u64,
    sha256: String,
    download_url: String,
    preview_url: Option<String>,
}

#[derive(Serialize)]
struct PreviewResponse {
    url: String,
    expires_at: String,
}

fn upload_error_response(err: UploadError, origin: &str) -> Response<Body> {
    match err {
        UploadError::Said(413, _) => markdown_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "File exceeds the 16 MiB upload limit.",
            Some("Keep attachments at or below 16,777,216 bytes."),
            origin,
            None,
        ),
        UploadError::Said(400, msg) => markdown_error(
            StatusCode::BAD_REQUEST,
            &msg,
            None,
            origin,
            None,
        ),
        other => {
            telemetry::error(&other);
            markdown_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Tin Can could not reach its file store.",
                None,
                origin,
                Some(3),
            )
        }
    }
}

/// Sanitizes an untrusted filename into a single path segment with no control chars, quotes,
/// or directory traversal.
pub(crate) fn sanitize_filename(raw: &str) -> String {
    let last_segment = raw
        .split(['/', '\\'])
        .filter(|seg| !seg.is_empty())
        .next_back()
        .unwrap_or("");
    let cleaned: String = last_segment
        .chars()
        .filter(|c| !c.is_control() && *c != '"' && *c != ';' && *c != '\\' && *c != '/')
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return DEFAULT_FILENAME.to_string();
    }
    let truncated: String = trimmed.chars().take(MAX_FILENAME_CHARS).collect();
    let final_name = truncated.trim();
    if final_name.is_empty() || final_name == "." || final_name == ".." {
        DEFAULT_FILENAME.to_string()
    } else {
        final_name.to_string()
    }
}

fn base_media_type(raw: &str) -> Option<String> {
    let media = raw.split(';').next()?.trim().to_ascii_lowercase();
    if media.is_empty() || media.len() > MAX_CONTENT_TYPE_CHARS {
        return None;
    }
    let (kind, sub) = media.split_once('/')?;
    let valid_token = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'+' | b'_'))
    };
    if valid_token(kind) && valid_token(sub) {
        Some(media)
    } else {
        None
    }
}

fn extension_lower(filename: &str) -> Option<String> {
    let (_, ext) = filename.rsplit_once('.')?;
    (!ext.is_empty()).then(|| ext.to_ascii_lowercase())
}

fn resolve_content_type(header_ct: Option<&str>, filename: &str) -> String {
    let parsed = header_ct.and_then(base_media_type);
    match parsed.as_deref() {
        Some("application/x-www-form-urlencoded") | Some("application/octet-stream") | None => {
            let inferred = server::content_type(filename);
            if inferred != "application/octet-stream" {
                base_media_type(inferred).unwrap_or_else(|| "application/octet-stream".to_string())
            } else {
                parsed.unwrap_or_else(|| "application/octet-stream".to_string())
            }
        }
        Some(ct) => ct.to_string(),
    }
}

/// Returns true for `text/html` (ignoring optional MIME parameters such as `; charset=utf-8`).
pub(crate) fn is_html_content_type(content_type: &str) -> bool {
    base_media_type(content_type).as_deref() == Some("text/html")
}

/// Returns true only for safe raster image types with non-active file extensions.
fn is_safe_inline_image(content_type: &str, filename: &str) -> bool {
    let safe_type = matches!(
        base_media_type(content_type).as_deref(),
        Some("image/png" | "image/jpeg" | "image/webp" | "image/gif")
    );
    if !safe_type {
        return false;
    }
    !matches!(
        extension_lower(filename).as_deref(),
        Some("html" | "htm" | "xhtml" | "svg" | "svgz" | "xml" | "js" | "mjs" | "css")
    )
}

fn content_disposition(content_type: &str, filename: &str) -> String {
    let kind = if is_safe_inline_image(content_type, filename) {
        "inline"
    } else {
        "attachment"
    };
    let ascii_fallback: String = filename
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && !matches!(c, '"' | '\\' | ';') {
                c
            } else if c == ' ' {
                ' '
            } else {
                '_'
            }
        })
        .collect();
    let fallback = if ascii_fallback.trim().is_empty() {
        DEFAULT_FILENAME
    } else {
        ascii_fallback.trim()
    };
    if filename.is_ascii() && fallback == filename {
        format!("{kind}; filename=\"{fallback}\"")
    } else {
        let encoded =
            percent_encoding::utf8_percent_encode(filename, percent_encoding::NON_ALPHANUMERIC);
        format!("{kind}; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
    }
}

/// Formats a byte size concisely for `format=text` attachment lines (matching the Markdown guide).
pub(crate) fn format_byte_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        let kb = (bytes + 512) / 1024;
        format!("{kb} KB")
    } else {
        let tenths = (bytes * 10 + 512 * 1024) / (1024 * 1024);
        format!("{}.{} MB", tenths / 10, tenths % 10)
    }
}

/// Builds the `d-wire-contracts` attachment payload for a resolved file record.
pub(crate) fn attachment_response(
    origin: &str,
    channel_id: &str,
    file: &FileRecord,
) -> AttachmentResponse {
    let download_url = format!("{origin}/c/{channel_id}/files/{}", file.id);
    let preview_url = is_html_content_type(&file.content_type)
        .then(|| format!("{download_url}/preview"));
    AttachmentResponse {
        id: file.id.clone(),
        filename: file.filename.clone(),
        content_type: file.content_type.clone(),
        size: file.size,
        download_url,
        preview_url,
    }
}

/// `POST /c/{id}/files?filename=NAME&format=json|id` — validates channel, rate-limits per IP,
/// enforces the 16 MiB cap, stores bytes content-addressed in `uploads`, and records metadata in
/// `store`.
pub async fn upload_file_handler(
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
    if let Some(retry_after) = state.upload_limiter.check(&client) {
        return markdown_error(
            StatusCode::TOO_MANY_REQUESTS,
            "File upload rate limit reached.",
            Some("Wait briefly before uploading another file."),
            &origin,
            Some(retry_after),
        );
    }

    if let Err(resp) = load_live_channel(&state, &id, &origin, false).await {
        return resp;
    }

    let sender = match header_text(req.headers(), "x-sender") {
        Ok(Some(s)) => s,
        Ok(None) => "anonymous".to_string(),
        Err(msg) => return markdown_error(StatusCode::BAD_REQUEST, &msg, None, &origin, None),
    };
    if sender.chars().count() > MAX_SENDER_CHARS {
        return markdown_error(
            StatusCode::BAD_REQUEST,
            "Header `X-Sender` exceeds 80 characters.",
            None,
            &origin,
            None,
        );
    }

    let agent = match header_text(req.headers(), "x-agent") {
        Ok(v) => v,
        Err(msg) => return markdown_error(StatusCode::BAD_REQUEST, &msg, None, &origin, None),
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

    let mut raw_filename = String::new();
    let mut id_only = false;
    for (k, v) in parse_query_pairs(req.uri().query()) {
        match k.as_str() {
            "filename" => raw_filename = v,
            "format" => match v.as_str() {
                "" | "json" => id_only = false,
                "id" => id_only = true,
                _ => {
                    return markdown_error(
                        StatusCode::BAD_REQUEST,
                        "Query parameter `format` must be `json` or `id`.",
                        None,
                        &origin,
                        None,
                    );
                }
            },
            _ => {}
        }
    }
    let filename = sanitize_filename(&raw_filename);
    let header_ct = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok());
    let content_type = resolve_content_type(header_ct, &filename);

    let content_len = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if content_len.is_some_and(|n| n > MAX_UPLOAD_BYTES) {
        return markdown_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "File exceeds the 16 MiB upload limit.",
            Some("Keep attachments at or below 16,777,216 bytes."),
            &origin,
            None,
        );
    }

    let bytes = match to_bytes(req.into_body(), MAX_UPLOAD_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return markdown_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "File exceeds the 16 MiB upload limit.",
                Some("Keep attachments at or below 16,777,216 bytes."),
                &origin,
                None,
            );
        }
    };
    if bytes.is_empty() {
        return markdown_error(
            StatusCode::BAD_REQUEST,
            "Uploaded file is empty.",
            Some("Send a non-empty body up to 16 MiB."),
            &origin,
            None,
        );
    }

    let blob = match state
        .uploads
        .upload_channel_blob(&bytes, &content_type)
        .await
    {
        Ok(b) => b,
        Err(err) => return upload_error_response(err, &origin),
    };

    let outcome = match state
        .store
        .record_file(
            &id,
            NewFile {
                sha256: blob.sha256.clone(),
                filename,
                content_type,
                size: bytes.len() as u64,
                sender,
                agent,
            },
            state.now(),
        )
        .await
    {
        Ok(out) => out,
        Err(err) => return store_error_response(err, &origin),
    };

    match outcome {
        RecordFileOutcome::NotFound => markdown_error(
            StatusCode::NOT_FOUND,
            "Channel not found.",
            None,
            &origin,
            None,
        ),
        RecordFileOutcome::Expired { expires_at } => markdown_error(
            StatusCode::GONE,
            "This channel has expired after 7 days of inactivity.",
            Some(&format!(
                "Expired at {}.",
                rfc3339_from_system_time(expires_at)
            )),
            &origin,
            None,
        ),
        RecordFileOutcome::TooManyFiles => markdown_error(
            StatusCode::CONFLICT,
            "This channel has reached its 100-file limit.",
            Some("Create a fresh channel with `POST /channels` to share more files."),
            &origin,
            None,
        ),
        RecordFileOutcome::Recorded { file, .. } => {
            if id_only {
                let mut resp = Response::builder()
                    .status(StatusCode::CREATED)
                    .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
                    .body(Body::from(file.id))
                    .expect("upload id response");
                apply_security_headers(resp.headers_mut());
                return resp;
            }
            let download_url = format!("{origin}/c/{id}/files/{}", file.id);
            let preview_url = is_html_content_type(&file.content_type)
                .then(|| format!("{download_url}/preview"));
            let payload = UploadFileResponse {
                id: file.id,
                filename: file.filename,
                content_type: file.content_type,
                size: file.size,
                sha256: file.sha256,
                download_url: download_url.clone(),
                preview_url,
            };
            json_response(
                StatusCode::CREATED,
                &payload,
                &[("location", download_url)],
            )
        }
    }
}

/// `GET /c/{id}/files/{fileId}` — returns raw file bytes with `nosniff`, `no-store`,
/// `no-referrer`, and safe `Content-Disposition` (`attachment` for HTML/SVG/active types;
/// `inline` only for safe raster images).
pub async fn download_file_handler(
    State(state): State<AppState>,
    Path((id, file_id)): Path<(String, String)>,
    req: Request,
) -> Response<Body> {
    let origin = request_origin(req.headers());
    if let Err(resp) = load_live_channel(&state, &id, &origin, false).await {
        return resp;
    }
    if !is_valid_file_id(&file_id) {
        return markdown_error(
            StatusCode::NOT_FOUND,
            "File not found.",
            Some("The file ID format is not valid."),
            &origin,
            None,
        );
    }

    let Some(file) = (match state.store.get_file(&id, &file_id).await {
        Ok(f) => f,
        Err(err) => return store_error_response(err, &origin),
    }) else {
        return markdown_error(StatusCode::NOT_FOUND, "File not found.", None, &origin, None);
    };

    let Some(bytes) = (match state.uploads.download_channel_blob(&file.sha256).await {
        Ok(b) => b,
        Err(err) => return upload_error_response(err, &origin),
    }) else {
        return markdown_error(
            StatusCode::NOT_FOUND,
            "File content not found.",
            None,
            &origin,
            None,
        );
    };

    let ct_value = if is_html_content_type(&file.content_type) {
        SANDBOX_HTML_CONTENT_TYPE.to_string()
    } else {
        file.content_type.clone()
    };
    let ct_header = HeaderValue::from_str(&ct_value)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
    let disp = content_disposition(&file.content_type, &file.filename);
    let disp_header =
        HeaderValue::from_str(&disp).unwrap_or_else(|_| HeaderValue::from_static("attachment"));
    let len = bytes.len();
    let body = if req.method() == Method::HEAD {
        Body::empty()
    } else {
        Body::from(bytes)
    };

    let mut resp = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, ct_header)
        .header(header::CONTENT_DISPOSITION, disp_header)
        .header(header::CONTENT_LENGTH, len.to_string())
        .body(body)
        .expect("file download response");
    apply_security_headers(resp.headers_mut());
    resp
}

/// `POST /c/{id}/files/{fileId}/preview` — mints a 12-hour `sandbox_passes/{pass}` document for
/// an HTML attachment and returns `200 {url, expires_at}` pointing at `sandboxHost`.
pub async fn preview_file_handler(
    State(state): State<AppState>,
    Path((id, file_id)): Path<(String, String)>,
    req: Request,
) -> Response<Body> {
    state.maybe_spawn_sweep();
    let origin = request_origin(req.headers());
    let client = client_key(req.headers(), socket_addr_from(&req));
    if let Some(retry_after) = state.upload_limiter.check(&client) {
        return markdown_error(
            StatusCode::TOO_MANY_REQUESTS,
            "Preview rate limit reached.",
            Some("Wait briefly before minting another sandbox preview."),
            &origin,
            Some(retry_after),
        );
    }

    if let Err(resp) = load_live_channel(&state, &id, &origin, false).await {
        return resp;
    }
    if !is_valid_file_id(&file_id) {
        return markdown_error(
            StatusCode::NOT_FOUND,
            "File not found.",
            Some("The file ID format is not valid."),
            &origin,
            None,
        );
    }

    let Some(file) = (match state.store.get_file(&id, &file_id).await {
        Ok(f) => f,
        Err(err) => return store_error_response(err, &origin),
    }) else {
        return markdown_error(StatusCode::NOT_FOUND, "File not found.", None, &origin, None);
    };

    if !is_html_content_type(&file.content_type) {
        return markdown_error(
            StatusCode::BAD_REQUEST,
            "Only HTML files (`text/html`) can be previewed in the sandbox.",
            Some(&format!(
                "This file is `{}`; download it from /c/{id}/files/{file_id}.",
                file.content_type
            )),
            &origin,
            None,
        );
    }

    let (pass, expires_at) = match state
        .store
        .create_sandbox_pass(
            &file.sha256,
            Some(SANDBOX_INDEX_FILENAME),
            Some(SANDBOX_HTML_CONTENT_TYPE),
            state.now(),
        )
        .await
    {
        Ok(res) => res,
        Err(err) => return store_error_response(err, &origin),
    };

    let payload = PreviewResponse {
        url: format!("https://{}/v/{pass}", state.sandbox_host),
        expires_at: rfc3339_from_system_time(expires_at),
    };
    json_response(StatusCode::OK, &payload, &[])
}

/// Dispatches `/v/{pass}`, `/v/{pass}/`, and `/v/{pass}/{*file}` into `src/store.rs`'s
/// `Host`-verified `sandbox_router` without merging conflicting Axum fallbacks.
pub async fn sandbox_proxy(State(state): State<AppState>, req: Request) -> Response<Body> {
    let (parts, body) = req.into_parts();
    let mut forwarded = Request::builder()
        .method(parts.method)
        .uri(parts.uri)
        .version(parts.version)
        .body(body)
        .expect("forwarded sandbox request");
    *forwarded.headers_mut() = parts.headers;
    call_router(state.sandbox.clone(), forwarded).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_filename_strips_paths_controls_and_quotes() {
        assert_eq!(
            sanitize_filename("../../evil/world\"inspector;\r\n.html"),
            "worldinspector.html"
        );
        assert_eq!(sanitize_filename(r"C:\tmp\mock.html"), "mock.html");
        assert_eq!(sanitize_filename(".."), "file");
        assert_eq!(sanitize_filename("   \0\n  "), "file");
        assert_eq!(sanitize_filename(&"a".repeat(250)).len(), 200);
        assert_eq!(sanitize_filename("world-inspector.html"), "world-inspector.html");
    }

    #[test]
    fn content_disposition_forces_attachment_for_active_types_and_inline_for_raster_images() {
        assert_eq!(
            content_disposition("text/html", "world-inspector.html"),
            "attachment; filename=\"world-inspector.html\""
        );
        assert_eq!(
            content_disposition("image/svg+xml", "diagram.svg"),
            "attachment; filename=\"diagram.svg\""
        );
        assert_eq!(
            content_disposition("image/png", "evil.html"),
            "attachment; filename=\"evil.html\""
        );
        assert_eq!(
            content_disposition("image/png", "terrain.png"),
            "inline; filename=\"terrain.png\""
        );
        assert_eq!(
            content_disposition("image/jpeg", "skybox.jpg"),
            "inline; filename=\"skybox.jpg\""
        );
        assert_eq!(
            content_disposition("image/webp", "lod.webp"),
            "inline; filename=\"lod.webp\""
        );
        assert_eq!(
            content_disposition("image/gif", "anim.gif"),
            "inline; filename=\"anim.gif\""
        );
        assert_eq!(
            content_disposition("application/json", "scene.json"),
            "attachment; filename=\"scene.json\""
        );
    }

    #[test]
    fn resolve_content_type_infers_html_when_curl_omits_header() {
        assert_eq!(
            resolve_content_type(Some("text/html; charset=utf-8"), "mock.html"),
            "text/html"
        );
        assert_eq!(
            resolve_content_type(Some("application/x-www-form-urlencoded"), "world-inspector.html"),
            "text/html"
        );
        assert_eq!(resolve_content_type(None, "shot.png"), "image/png");
        assert_eq!(
            resolve_content_type(None, "blob.bin"),
            "application/octet-stream"
        );
    }
}
