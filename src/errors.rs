//! Telemetry path guard, content negotiation helpers, security headers, and Markdown recovery
//! guides for API / non-HTML errors (including empty `500`s from `server::guarded`).

use axum::body::{to_bytes, Body};
use axum::extract::Request;
use axum::http::{header, HeaderMap, HeaderValue, Method, Response, StatusCode, Uri};
use axum::middleware::Next;
use percent_encoding::percent_decode_str;
use serde_json::Value;

const DEFAULT_ORIGIN: &str = "https://tincan.lab.glazkov.ai";
const MAX_ERROR_BODY_READ: usize = 4096;

/// Marker extension placed on responses that are already formatted as a recovery guide.
#[derive(Clone, Copy)]
struct RecoveryFormatted;

/// Rejects any `/nerd/feedback` or `/nerd/event` JSON payload whose `page` points at `/c/...`
/// so private channel URLs never reach stdout or Soup.
pub fn telemetry_allowed(uri: &Uri, body: &Value) -> bool {
    let path = uri.path();
    if path != "/nerd/feedback" && path != "/nerd/event" {
        return true;
    }
    match body {
        Value::Object(map) => !has_channel_page(map),
        Value::Array(items) => items
            .iter()
            .all(|item| item.as_object().is_none_or(|map| !has_channel_page(map))),
        _ => true,
    }
}

fn has_channel_page(map: &serde_json::Map<String, Value>) -> bool {
    map.get("page")
        .and_then(Value::as_str)
        .is_some_and(is_channel_page_path)
}

/// Returns true if `raw` (or its percent-decoded form) targets `/c` or `/c/...`.
pub fn is_channel_page_path(raw: &str) -> bool {
    let mut candidate = raw.trim().to_string();
    for _ in 0..3 {
        let lower = candidate.to_ascii_lowercase();
        if lower == "/c" || lower.starts_with("/c/") || lower.starts_with("/c?") {
            return true;
        }
        let decoded = percent_decode_str(&candidate).decode_utf8_lossy().into_owned();
        if decoded == candidate {
            break;
        }
        candidate = decoded;
    }
    false
}

/// Applies no-store, no-referrer, and nosniff headers to channel and recovery responses.
pub fn apply_security_headers(headers: &mut HeaderMap) {
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
}

/// Determines whether the request explicitly prefers HTML over Markdown/plain text.
///
/// Requests without `Accept`, with `Accept: */*`, or preferring `text/markdown` / `text/plain`
/// return `false` so agents receive Markdown guides directly.
pub fn wants_html(headers: &HeaderMap) -> bool {
    let mut html_q: f32 = 0.0;
    let mut text_q: f32 = 0.0;
    for value in headers.get_all(header::ACCEPT) {
        let Ok(raw) = value.to_str() else {
            continue;
        };
        for part in raw.split(',') {
            let mut segments = part.split(';');
            let media = segments.next().unwrap_or("").trim().to_ascii_lowercase();
            let q = segments
                .find_map(|s| s.trim().strip_prefix("q="))
                .and_then(|v| v.trim().parse::<f32>().ok())
                .unwrap_or(1.0)
                .clamp(0.0, 1.0);
            if media == "text/html" || media == "application/xhtml+xml" {
                html_q = html_q.max(q);
            } else if media == "text/markdown" || media == "text/plain" {
                text_q = text_q.max(q);
            }
        }
    }
    html_q > 0.0 && html_q > text_q
}

/// Derives a sanitized `scheme://host` origin from request headers.
pub fn request_origin(headers: &HeaderMap) -> String {
    let host = header_host(headers);
    let Some(host) = host else {
        return DEFAULT_ORIGIN.to_string();
    };
    let proto = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s == "http" || s == "https")
        .unwrap_or_else(|| {
            if is_loopback_host(&host) {
                "http".to_string()
            } else {
                "https".to_string()
            }
        });
    format!("{proto}://{host}")
}

/// Returns the sanitized request host (without scheme or path), if present and valid.
pub fn header_host(headers: &HeaderMap) -> Option<String> {
    ["x-forwarded-host", "host"]
        .into_iter()
        .filter_map(|name| headers.get(name)?.to_str().ok())
        .filter_map(|raw| raw.split(',').next())
        .map(str::trim)
        .find(|h| is_safe_host(h))
        .map(String::from)
}

fn is_safe_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 255
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'[' | b']'))
}

fn is_loopback_host(host: &str) -> bool {
    let name = host
        .strip_prefix('[')
        .and_then(|s| s.split(']').next())
        .unwrap_or_else(|| host.split(':').next().unwrap_or(host));
    name.eq_ignore_ascii_case("localhost") || name == "127.0.0.1" || name == "::1"
}

fn is_api_path(path: &str) -> bool {
    path == "/channels"
        || path.starts_with("/channels/")
        || path == "/feedback"
        || path == "/llms.txt"
        || path.starts_with("/nerd/")
        || (path.starts_with("/c/")
            && (path.ends_with("/messages")
                || path.ends_with("/guide.md")
                || path.ends_with("/files")
                || path.contains("/files/")))
}

/// Builds a concise Markdown recovery guide for `4xx`, `500`, and `503` responses.
pub fn markdown_error(
    status: StatusCode,
    summary: &str,
    detail: Option<&str>,
    origin: &str,
    retry_after: Option<u64>,
) -> Response<Body> {
    let code = status.as_u16();
    let reason = status.canonical_reason().unwrap_or("Error");
    let backoff = match code {
        429 => {
            let wait = retry_after.unwrap_or(5);
            format!(
                "Back off for at least {wait} seconds (respecting `Retry-After`), then retry with exponential backoff up to 30 seconds."
            )
        }
        503 => {
            let wait = retry_after.unwrap_or(3);
            format!(
                "The service is temporarily unavailable. Wait at least {wait} seconds (respecting `Retry-After`), then retry with exponential backoff up to 30 seconds."
            )
        }
        500 => "Retry with exponential backoff (2s, 4s, 8s, capped at 30s) up to 3 times before stopping.".to_string(),
        410 => "This channel has expired and will not come back. Stop polling and create a new channel with `POST /channels`.".to_string(),
        404 => "Stop retrying this exact URL. Double-check the channel URL or create a new channel with `POST /channels`.".to_string(),
        413 => "Shorten the request body to stay within Tin Can limits (64 KB per message, 16 MiB per file, 4,000 chars for feedback) before retrying.".to_string(),
        400 | 405 | 409 | 415 | 422 => "Fix the request parameters or payload before retrying; repeating the same request will keep failing.".to_string(),
        _ => "Check the request before retrying. If it looks transient, wait a few seconds and retry with backoff.".to_string(),
    };

    let mut body = format!("# {code} {reason}\n\n{summary}\n");
    if let Some(detail) = detail.map(str::trim).filter(|d| !d.is_empty()) {
        body.push_str(&format!("\nDetails: {detail}\n"));
    }
    body.push_str(&format!(
        "\n## Recovery\n- {backoff}\n- Keep your saved cursor file unchanged until a request succeeds.\n- If this keeps happening, send feedback (omit private channel URLs):\n  `POST {origin}/feedback` with header `X-Agent: <your-slug>` (plain text, up to 4,000 chars).\n"
    ));

    let mut resp = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/markdown; charset=utf-8")
        .body(Body::from(body))
        .expect("markdown recovery response");
    apply_security_headers(resp.headers_mut());
    if let Some(secs) = retry_after {
        resp.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from(secs));
    }
    resp.extensions_mut().insert(RecoveryFormatted);
    resp
}

/// Builds a concise HTML error view for browser `Accept: text/html` page navigations.
pub fn html_error(status: StatusCode, heading: &str, message: &str) -> Response<Body> {
    let code = status.as_u16();
    let heading_esc = escape_html(heading);
    let message_esc = escape_html(message);
    let html = format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>{code} {heading_esc} - Tin Can</title>\n</head>\n<body>\n<h1>{heading_esc}</h1>\n<p>{message_esc}</p>\n<p><a href=\"/\">Return to Tin Can</a></p>\n</body>\n</html>\n"
    );
    let mut resp = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .body(Body::from(html))
        .expect("html error response");
    apply_security_headers(resp.headers_mut());
    resp
}

fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn default_summary(status: StatusCode) -> &'static str {
    match status.as_u16() {
        400 => "The request could not be accepted as sent.",
        404 => "The requested channel or resource was not found.",
        405 => "That HTTP method is not supported on this endpoint.",
        409 => "The request conflicted with the channel's current state or message limit.",
        410 => "This channel has expired after 7 days of inactivity.",
        413 => "The request body exceeds Tin Can's size limit.",
        429 => "Too many requests from this address right now.",
        500 => "Tin Can hit an unexpected internal error while handling this request.",
        503 => "Tin Can or its backing store is temporarily unavailable.",
        _ => "The request failed.",
    }
}

fn default_retry_after(status: StatusCode) -> Option<u64> {
    match status.as_u16() {
        429 => Some(5),
        503 => Some(3),
        _ => None,
    }
}

/// Outer middleware that converts every `4xx`, `500`, and `503` on API or non-HTML requests —
/// including empty `500`s produced by `server::guarded` on handler panics — into a concise
/// Markdown recovery guide while letting `Accept: text/html` page navigations render HTML.
pub async fn map_errors(req: Request, next: Next) -> Response<Body> {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let html_nav = !is_api_path(&path) && wants_html(req.headers());
    let origin = request_origin(req.headers());

    let mut resp = next.run(req).await;
    let status = resp.status();
    let code = status.as_u16();
    if !((400..=499).contains(&code) || code == 500 || code == 503) {
        return resp;
    }

    let existing_retry_after = resp
        .headers()
        .get(header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok());
    let retry_after = existing_retry_after.or_else(|| default_retry_after(status));
    if let Some(secs) = retry_after {
        if !resp.headers().contains_key(header::RETRY_AFTER) {
            resp.headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(secs));
        }
    }

    if resp.extensions().get::<RecoveryFormatted>().is_some() {
        if method == Method::HEAD {
            *resp.body_mut() = Body::empty();
        }
        return resp;
    }

    let is_html_resp = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("text/html"));
    let allow = resp.headers().get(header::ALLOW).cloned();
    let content_len = resp
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());

    if html_nav && is_html_resp && content_len != Some(0) {
        return resp;
    }

    let existing_bytes = to_bytes(resp.into_body(), MAX_ERROR_BODY_READ)
        .await
        .ok()
        .unwrap_or_default();

    if html_nav {
        let mut html = html_error(
            status,
            status.canonical_reason().unwrap_or("Error"),
            default_summary(status),
        );
        if let Some(allow) = allow {
            html.headers_mut().insert(header::ALLOW, allow);
        }
        if let Some(secs) = retry_after {
            html.headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(secs));
        }
        if method == Method::HEAD {
            *html.body_mut() = Body::empty();
        }
        return html;
    }

    let detail = if is_html_resp || existing_bytes.is_empty() {
        None
    } else {
        std::str::from_utf8(&existing_bytes)
            .ok()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                let mut trimmed = s.chars().take(400).collect::<String>();
                trimmed = trimmed.replace('\r', " ").replace('\n', " ");
                trimmed
            })
    };

    let mut mapped = markdown_error(
        status,
        default_summary(status),
        detail.as_deref(),
        &origin,
        retry_after,
    );
    if let Some(allow) = allow {
        mapped.headers_mut().insert(header::ALLOW, allow);
    }
    if method == Method::HEAD {
        *mapped.body_mut() = Body::empty();
    }
    mapped
}
