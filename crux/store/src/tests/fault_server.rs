//! Mock HTTP server (`FaultServer`) and held virtual clock (`HeldClock`) for store tests.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Map, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;

use crate::{to_firestore_value, Error, Firestore, RetryPolicy, Storage, TokenSource};

use super::fault_handlers::{handle_normal, parse_cr_start};

#[derive(Clone, Debug)]
pub(super) enum Fault {
    DropConnection,
    DropAfterPartialBody {
        total_len: usize,
        partial: Vec<u8>,
    },
    /// Answers nothing, and holds the connection until the client hangs up.
    Stall,
    Status {
        status: u16,
        retry_after: Option<u64>,
        body: String,
    },
    RangeNotSatisfiable {
        total: u64,
    },
    StreamChunks {
        content_type: String,
        total_len: usize,
        chunks: Vec<(Duration, Vec<u8>)>,
        stall_forever_after: bool,
    },
    PartialResumeCommit {
        accept_bytes: usize,
    },
    /// Simulates a concurrent writer creating the object right before this request runs.
    SeedObject {
        name: String,
        content_type: String,
        data: Vec<u8>,
    },
}

#[derive(Clone, Debug)]
pub(super) struct RecordedReq {
    pub(super) method: String,
    pub(super) path_and_query: String,
    pub(super) headers: HashMap<String, String>,
    pub(super) body: Vec<u8>,
}

#[derive(Clone)]
pub(super) struct StoredItem {
    pub(super) content_type: String,
    pub(super) data: Vec<u8>,
    pub(super) metadata: BTreeMap<String, String>,
    pub(super) generation: u64,
}

pub(super) struct ResumeSession {
    pub(super) object: String,
    pub(super) content_type: String,
    pub(super) metadata: BTreeMap<String, String>,
    pub(super) if_generation_match_zero: bool,
    pub(super) data: Vec<u8>,
    pub(super) cancelled: bool,
}

#[derive(Default)]
pub(super) struct ServerState {
    pub(super) faults: VecDeque<Fault>,
    pub(super) requests: Vec<RecordedReq>,
    pub(super) objects: BTreeMap<String, StoredItem>,
    pub(super) documents: BTreeMap<String, Value>,
    pub(super) sessions: HashMap<String, ResumeSession>,
    pub(super) next_session: u64,
    pub(super) next_gen: u64,
}

pub(super) struct FaultServer {
    addr: std::net::SocketAddr,
    pub(super) state: Arc<Mutex<ServerState>>,
    /// A permit for each time the server began to hold a client, as a stall or a chunk's delay does.
    holding: Arc<Semaphore>,
}

impl FaultServer {
    pub(super) async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(Mutex::new(ServerState::default()));
        let holding = Arc::new(Semaphore::new(0));
        let state_bg = state.clone();
        let holding_bg = holding.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let st = state_bg.clone();
                let holding = holding_bg.clone();
                tokio::spawn(async move {
                    handle_conn(stream, st, holding).await;
                });
            }
        });
        Self {
            addr,
            state,
            holding,
        }
    }

    pub(super) fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Waits until the server holds a client once more, its request read and what came before sent.
    pub(super) async fn holds(&self) {
        self.holding.acquire().await.unwrap().forget();
    }

    pub(super) fn push_faults(&self, faults: impl IntoIterator<Item = Fault>) {
        let mut st = self.state.lock().unwrap();
        for f in faults {
            st.faults.push_back(f);
        }
    }

    pub(super) fn request_count(&self) -> usize {
        self.state.lock().unwrap().requests.len()
    }

    pub(super) fn requests(&self) -> Vec<RecordedReq> {
        self.state.lock().unwrap().requests.clone()
    }

    pub(super) fn put_object(&self, name: &str, content_type: &str, data: Vec<u8>) -> u64 {
        let mut st = self.state.lock().unwrap();
        st.next_gen += 1;
        let gen = st.next_gen;
        st.objects.insert(
            name.to_string(),
            StoredItem {
                content_type: content_type.to_string(),
                data,
                metadata: BTreeMap::new(),
                generation: gen,
            },
        );
        gen
    }

    pub(super) fn get_object(&self, name: &str) -> Option<Vec<u8>> {
        self.state
            .lock()
            .unwrap()
            .objects
            .get(name)
            .map(|o| o.data.clone())
    }

    pub(super) fn put_doc(&self, path: &str, fields: Value) {
        let full_name = format!("projects/test-proj/databases/(default)/documents/{path}");
        let fs_fields = fields
            .as_object()
            .map(|m| {
                m.iter()
                    .map(|(k, v)| (k.clone(), to_firestore_value(v)))
                    .collect::<Map<String, Value>>()
            })
            .unwrap_or_default();
        self.state.lock().unwrap().documents.insert(
            path.to_string(),
            json!({
                "name": full_name,
                "fields": fs_fields,
                "createTime": "2026-11-27T00:00:00Z",
                "updateTime": "2026-11-27T00:00:00Z",
            }),
        );
    }
}

pub(super) async fn read_http_request(stream: &mut TcpStream) -> Option<RecordedReq> {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let header_end;
    loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
        match stream.read(&mut tmp).await {
            Ok(0) | Err(_) => return None,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
        }
    }

    let header_str = String::from_utf8_lossy(&buf[..header_end - 4]);
    let mut lines = header_str.split("\r\n");
    let req_line = lines.next()?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next()?.to_string();
    let path_and_query = parts.next()?.to_string();

    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let body = if headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    {
        let mut decoded = Vec::new();
        let mut cursor = header_end;
        loop {
            while !buf[cursor..].windows(2).any(|w| w == b"\r\n") {
                match stream.read(&mut tmp).await {
                    Ok(0) | Err(_) => return None,
                    Ok(n) => buf.extend_from_slice(&tmp[..n]),
                }
            }
            let line_rel = buf[cursor..].windows(2).position(|w| w == b"\r\n")?;
            let size_str = String::from_utf8_lossy(&buf[cursor..cursor + line_rel]);
            let size = usize::from_str_radix(size_str.split(';').next()?.trim(), 16).ok()?;
            cursor += line_rel + 2;
            if size == 0 {
                break;
            }
            while buf.len() < cursor + size + 2 {
                match stream.read(&mut tmp).await {
                    Ok(0) | Err(_) => return None,
                    Ok(n) => buf.extend_from_slice(&tmp[..n]),
                }
            }
            decoded.extend_from_slice(&buf[cursor..cursor + size]);
            cursor += size + 2;
        }
        decoded
    } else {
        let content_len = headers
            .get("content-length")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        while buf.len() < header_end + content_len {
            match stream.read(&mut tmp).await {
                Ok(0) | Err(_) => return None,
                Ok(n) => buf.extend_from_slice(&tmp[..n]),
            }
        }
        buf[header_end..header_end + content_len].to_vec()
    };
    Some(RecordedReq {
        method,
        path_and_query,
        headers,
        body,
    })
}

pub(super) async fn write_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    extra_headers: &[(&str, String)],
    body: &[u8],
) {
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes()).await;
    if !body.is_empty() {
        let _ = stream.write_all(body).await;
    }
    let _ = stream.flush().await;
}

/// Reads until the client hangs up.
async fn hung_up(stream: &mut TcpStream) {
    let mut tmp = [0u8; 256];
    while matches!(stream.read(&mut tmp).await, Ok(n) if n > 0) {}
}

async fn handle_conn(
    mut stream: TcpStream,
    state: Arc<Mutex<ServerState>>,
    holding: Arc<Semaphore>,
) {
    let Some(req) = read_http_request(&mut stream).await else {
        return;
    };

    let fault = {
        let mut st = state.lock().unwrap();
        st.requests.push(req.clone());
        let next = st.faults.pop_front();
        if let Some(Fault::SeedObject {
            name,
            content_type,
            data,
        }) = next
        {
            st.next_gen += 1;
            let gen = st.next_gen;
            st.objects.insert(
                name,
                StoredItem {
                    content_type,
                    data,
                    metadata: BTreeMap::new(),
                    generation: gen,
                },
            );
            None
        } else {
            next
        }
    };

    if let Some(fault) = fault {
        match fault {
            Fault::DropConnection => {
                drop(stream);
                return;
            }
            Fault::DropAfterPartialBody { total_len, partial } => {
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {total_len}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(&partial).await;
                let _ = stream.flush().await;
                drop(stream);
                return;
            }
            Fault::Stall => {
                holding.add_permits(1);
                hung_up(&mut stream).await;
                return;
            }
            Fault::Status {
                status,
                retry_after,
                body,
            } => {
                let mut hdrs = Vec::new();
                if let Some(ra) = retry_after {
                    hdrs.push(("Retry-After", ra.to_string()));
                }
                write_response(&mut stream, status, "FAULT", &hdrs, body.as_bytes()).await;
                return;
            }
            Fault::RangeNotSatisfiable { total } => {
                write_response(
                    &mut stream,
                    416,
                    "Range Not Satisfiable",
                    &[("Content-Range", format!("bytes */{total}"))],
                    b"",
                )
                .await;
                return;
            }
            Fault::StreamChunks {
                content_type,
                total_len,
                chunks,
                stall_forever_after,
            } => {
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {total_len}\r\nContent-Type: {content_type}\r\nETag: \"stream-etag\"\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.flush().await;
                for (delay, chunk) in chunks {
                    if !delay.is_zero() {
                        holding.add_permits(1);
                        tokio::time::sleep(delay).await;
                    }
                    if stream.write_all(&chunk).await.is_err() {
                        return;
                    }
                    let _ = stream.flush().await;
                }
                if stall_forever_after {
                    holding.add_permits(1);
                    hung_up(&mut stream).await;
                }
                return;
            }
            Fault::PartialResumeCommit { accept_bytes } => {
                if let Some(session_id) = req.path_and_query.strip_prefix("/upload/session/") {
                    let cr = req
                        .headers
                        .get("content-range")
                        .cloned()
                        .unwrap_or_default();
                    let resp_range = {
                        let mut st = state.lock().unwrap();
                        if let Some(sess) = st.sessions.get_mut(session_id) {
                            let start = parse_cr_start(&cr).unwrap_or(sess.data.len());
                            let take = accept_bytes.min(req.body.len());
                            if start == sess.data.len() && take > 0 {
                                sess.data.extend_from_slice(&req.body[..take]);
                            }
                            let len = sess.data.len();
                            if len > 0 {
                                Some(format!("bytes=0-{}", len - 1))
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    };
                    let mut hdrs = Vec::new();
                    if let Some(r) = resp_range {
                        hdrs.push(("Range", r));
                    }
                    write_response(&mut stream, 308, "Permanent Redirect", &hdrs, b"").await;
                    return;
                }
            }
            Fault::SeedObject { .. } => unreachable!(),
        }
    }

    handle_normal(&mut stream, &req, &state).await;
}

/// The runtime's clock, held still until the test moves it, so that no limit passes while the machine keeps a request
/// waiting (crux#375). Tokio's paused clock alone moves itself on whenever nothing is ready, as bytes on their way
/// through a socket are not; it holds still while a blocking task runs, which this one does until it is dropped.
pub(super) struct HeldClock {
    _runs: std::sync::mpsc::Sender<()>,
}

impl HeldClock {
    pub(super) fn hold() -> Self {
        tokio::time::pause();
        let (runs, dropped) = std::sync::mpsc::channel::<()>();
        tokio::task::spawn_blocking(move || dropped.recv());
        Self { _runs: runs }
    }

    /// Moves the clock on by `time`, and by the millisecond a timer may be rounded up to.
    pub(super) async fn pass(&self, time: Duration) {
        tokio::time::advance(time + Duration::from_millis(1)).await;
    }

    /// What `call` ends with as its limit passes, its server holding it: it is still going just before.
    pub(super) async fn at_limit<F: Future>(
        &self,
        srv: &FaultServer,
        limit: Duration,
        call: F,
    ) -> F::Output {
        let mut call = std::pin::pin!(call);
        tokio::select! {
            biased;
            _ = &mut call => panic!("ended before its server held it"),
            () = srv.holds() => {}
        }
        tokio::time::advance(limit - Duration::from_millis(2)).await;
        tokio::select! {
            biased;
            _ = &mut call => panic!("ended before its limit"),
            () = tokio::task::yield_now() => {}
        }
        self.pass(Duration::from_millis(2)).await;
        // What ends it now is a timer alone, which takes the runtime a turn or two and no bytes.
        for _ in 0..10 {
            tokio::select! {
                biased;
                ended = &mut call => return ended,
                () = tokio::task::yield_now() => {}
            }
        }
        panic!("still going past its limit")
    }

    /// What `call` ends with once each of `times` its server holds it has met its limit. `call` may retry without a pause.
    pub(super) async fn at_limits<T>(
        &self,
        srv: &FaultServer,
        limit: Duration,
        times: usize,
        call: impl Future<Output = Result<T, Error>>,
    ) -> Result<T, Error> {
        let passes = async {
            for _ in 0..times {
                srv.holds().await;
                self.pass(limit).await;
            }
            Ok(())
        };
        Ok(tokio::try_join!(call, passes)?.0)
    }
}

impl Drop for HeldClock {
    fn drop(&mut self) {
        tokio::time::resume();
    }
}

// The clients of most tests keep the default limit of 60 s, which none of them is to meet: a shorter one passes on a
// busy machine, and its fault is left to the next request. A test of a limit sets its own, and holds the clock.
pub(super) fn fast_client(srv: &FaultServer) -> Storage {
    Storage::emulator("127.0.0.1:1", "test-bucket")
        .with_base_url(srv.base_url())
        .with_auth(TokenSource::Owner)
        .with_retry_policy(
            RetryPolicy::new(5, Duration::from_millis(2), Duration::from_millis(10))
                .with_jitter(false),
        )
}

pub(super) fn fast_firestore(srv: &FaultServer) -> Firestore {
    Firestore::emulator("127.0.0.1:1", "test-proj")
        .with_base_url(format!("{}/v1/", srv.base_url()))
        .with_auth(TokenSource::Owner)
        .with_retry_policy(
            RetryPolicy::new(5, Duration::from_millis(2), Duration::from_millis(10))
                .with_jitter(false),
        )
}
