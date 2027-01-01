//! Feature-gated deterministic loopback HTTP replay server (`replay`) for offline fixture
//! and retry/error/deadline testing.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// Captured HTTP request observed by [`ReplayServer`].
#[derive(Clone, Debug)]
pub struct RecordedRequest {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub raw_body: Vec<u8>,
    pub json_body: Option<Value>,
}

impl RecordedRequest {
    /// Returns the first header matching `name` case-insensitively.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Queued HTTP response served by [`ReplayServer`].
#[derive(Clone, Debug)]
pub struct ReplayResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub delay: Duration,
}

impl ReplayResponse {
    /// Builds a JSON response with the given HTTP status code.
    pub fn json(status: u16, value: &Value) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: serde_json::to_vec(value).expect("serialize replay JSON"),
            delay: Duration::ZERO,
        }
    }

    /// Builds an HTTP 200 OK JSON response.
    pub fn ok_json(value: &Value) -> Self {
        Self::json(200, value)
    }

    /// Builds a response from raw JSON bytes.
    pub fn raw_json(status: u16, json: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: json.into(),
            delay: Duration::ZERO,
        }
    }

    /// Reads a raw JSON fixture file as an HTTP 200 OK response.
    pub fn from_fixture_file(path: impl AsRef<Path>) -> Result<Self, std::io::Error> {
        let bytes = std::fs::read(path)?;
        Ok(Self::raw_json(200, bytes))
    }

    /// Builds an HTTP 429 Too Many Requests response with a `Retry-After` header.
    pub fn rate_limited(retry_after_secs: u64, message: impl AsRef<str>) -> Self {
        Self::error(429, message.as_ref()).with_header("Retry-After", retry_after_secs.to_string())
    }

    /// Builds a Google-style JSON error response (`{"error": {"code", "message", "status"}}`).
    pub fn error(status: u16, message: impl AsRef<str>) -> Self {
        let grpc_status = match status {
            400 => "INVALID_ARGUMENT",
            401 => "UNAUTHENTICATED",
            403 => "PERMISSION_DENIED",
            404 => "NOT_FOUND",
            408 => "DEADLINE_EXCEEDED",
            429 => "RESOURCE_EXHAUSTED",
            503 => "UNAVAILABLE",
            504 => "DEADLINE_EXCEEDED",
            _ => "INTERNAL",
        };
        let payload = serde_json::json!({
            "error": {
                "code": status,
                "message": message.as_ref(),
                "status": grpc_status,
            }
        });
        Self::json(status, &payload)
    }

    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub fn with_delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }
}

/// Deterministic in-process loopback HTTP server for replaying queued or fixture-file responses
/// and recording requests offline.
pub struct ReplayServer {
    base_url: String,
    queue: Arc<Mutex<VecDeque<ReplayResponse>>>,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for ReplayServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl ReplayServer {
    /// Starts an empty replay server bound to `127.0.0.1:0`.
    pub async fn start() -> Result<Self, std::io::Error> {
        Self::from_responses(Vec::new()).await
    }

    /// Starts a replay server preloaded with `responses` served in FIFO order.
    pub async fn from_responses(
        responses: impl IntoIterator<Item = ReplayResponse>,
    ) -> Result<Self, std::io::Error> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let queue = Arc::new(Mutex::new(responses.into_iter().collect::<VecDeque<_>>()));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let queue_bg = queue.clone();
        let requests_bg = requests.clone();

        let task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let queue_c = queue_bg.clone();
                let requests_c = requests_bg.clone();
                tokio::spawn(async move {
                    let Some(req) = read_request(&mut stream).await else {
                        return;
                    };
                    lock_unpoison(&requests_c).push(req);
                    let reply = lock_unpoison(&queue_c).pop_front().unwrap_or_else(|| {
                        ReplayResponse::error(500, "replay server queue exhausted")
                    });
                    write_response(&mut stream, reply).await;
                });
            }
        });

        Ok(Self {
            base_url: format!("http://{addr}"),
            queue,
            requests,
            task,
        })
    }

    /// Starts a replay server preloaded with every `.json` file in `dir`, sorted by filename.
    pub async fn from_dir(dir: impl AsRef<Path>) -> Result<Self, std::io::Error> {
        let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)?
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|p| p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("json"))
            .collect();
        paths.sort();
        let mut responses = Vec::with_capacity(paths.len());
        for path in paths {
            responses.push(ReplayResponse::from_fixture_file(path)?);
        }
        Self::from_responses(responses).await
    }

    pub fn url(&self) -> &str {
        &self.base_url
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn enqueue(&self, response: ReplayResponse) {
        lock_unpoison(&self.queue).push_back(response);
    }

    pub fn enqueue_file(&self, path: impl AsRef<Path>) -> Result<(), std::io::Error> {
        self.enqueue(ReplayResponse::from_fixture_file(path)?);
        Ok(())
    }

    pub fn requests(&self) -> Vec<RecordedRequest> {
        lock_unpoison(&self.requests).clone()
    }

    pub fn take_requests(&self) -> Vec<RecordedRequest> {
        let mut guard = lock_unpoison(&self.requests);
        std::mem::take(&mut *guard)
    }
}

fn lock_unpoison<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

async fn read_request(stream: &mut TcpStream) -> Option<RecordedRequest> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut tmp).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
    };

    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head.split("\r\n");
    let first = lines.next()?;
    let mut parts = first.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();

    let mut headers = Vec::new();
    let mut content_len = None;
    let mut chunked = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_string();
            let val = v.trim().to_string();
            if key.eq_ignore_ascii_case("content-length") {
                content_len = val.parse::<usize>().ok();
            } else if key.eq_ignore_ascii_case("transfer-encoding")
                && val.to_ascii_lowercase().contains("chunked")
            {
                chunked = true;
            }
            headers.push((key, val));
        }
    }

    let mut body = buf[header_end + 4..].to_vec();
    if let Some(expected) = content_len {
        while body.len() < expected {
            let n = stream.read(&mut tmp).await.ok()?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&tmp[..n]);
        }
        body.truncate(expected);
    } else if chunked {
        loop {
            if let Some(decoded) = try_decode_chunked(&body) {
                body = decoded;
                break;
            }
            let n = stream.read(&mut tmp).await.ok()?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&tmp[..n]);
        }
    }

    let json_body = serde_json::from_slice::<Value>(&body).ok();
    Some(RecordedRequest {
        method,
        path,
        headers,
        raw_body: body,
        json_body,
    })
}

fn try_decode_chunked(raw: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    loop {
        let rel_end = raw[pos..].windows(2).position(|w| w == b"\r\n")?;
        let line = std::str::from_utf8(&raw[pos..pos + rel_end]).ok()?;
        let hex = line.split(';').next()?.trim();
        let size = usize::from_str_radix(hex, 16).ok()?;
        pos += rel_end + 2;
        if size == 0 {
            if raw.len() >= pos + 2 {
                return Some(out);
            }
            return None;
        }
        if raw.len() < pos + size + 2 {
            return None;
        }
        out.extend_from_slice(&raw[pos..pos + size]);
        pos += size + 2;
    }
}

async fn write_response(stream: &mut TcpStream, reply: ReplayResponse) {
    if !reply.delay.is_zero() {
        tokio::time::sleep(reply.delay).await;
    }
    let reason = reason_phrase(reply.status);
    let has_content_type = reply
        .headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
    let mut head = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n",
        reply.status,
        reply.body.len()
    );
    if !has_content_type {
        head.push_str("Content-Type: application/json\r\n");
    }
    for (k, v) in reply.headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");

    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(&reply.body).await;
    let _ = stream.shutdown().await;
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        408 => "Request Timeout",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Status",
    }
}
