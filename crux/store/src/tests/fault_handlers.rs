//! Endpoint handlers for the mock HTTP `FaultServer` (resumable uploads, Storage, Firestore).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tokio::net::TcpStream;

use super::fault_server::{write_response, RecordedReq, ResumeSession, ServerState, StoredItem};

const FS_ROOT: &str = "/v1/projects/test-proj/databases/(default)/documents";

pub(super) fn parse_cr_start(cr: &str) -> Option<usize> {
    let spec = cr.trim().strip_prefix("bytes ")?;
    let (range, _) = spec.split_once('/')?;
    let (start, _) = range.split_once('-')?;
    start.parse().ok()
}

fn parse_cr_all(cr: &str) -> Option<(usize, usize, Option<usize>)> {
    let spec = cr.trim().strip_prefix("bytes ")?;
    let (range, total_s) = spec.split_once('/')?;
    let total = if total_s == "*" {
        None
    } else {
        Some(total_s.parse().ok()?)
    };
    let (start_s, end_s) = range.split_once('-')?;
    Some((start_s.parse().ok()?, end_s.parse().ok()?, total))
}

fn object_json(bucket: &str, name: &str, item: &StoredItem) -> String {
    json!({
        "name": name,
        "bucket": bucket,
        "size": item.data.len().to_string(),
        "contentType": item.content_type,
        "generation": item.generation.to_string(),
        "etag": "test-etag",
        "timeCreated": "2026-11-26T00:00:00Z",
        "metadata": item.metadata,
    })
    .to_string()
}

fn parse_byte_range(hdr: &str, total: usize) -> Result<(usize, usize), ()> {
    let spec = hdr.trim().strip_prefix("bytes=").ok_or(())?;
    let (s, e) = spec.split_once('-').ok_or(())?;
    if total == 0 {
        return Err(());
    }
    if s.is_empty() {
        let suffix: usize = e.parse().map_err(|_| ())?;
        if suffix == 0 {
            return Err(());
        }
        return Ok((total.saturating_sub(suffix), total - 1));
    }
    let start: usize = s.parse().map_err(|_| ())?;
    if start >= total {
        return Err(());
    }
    if e.is_empty() {
        return Ok((start, total - 1));
    }
    let end: usize = e.parse().map_err(|_| ())?;
    if end < start {
        return Err(());
    }
    Ok((start, end.min(total - 1)))
}

async fn write_json(stream: &mut TcpStream, body: &[u8]) {
    write_response(
        stream,
        200,
        "OK",
        &[("Content-Type", "application/json".into())],
        body,
    )
    .await;
}

fn qget<'a>(qs: &'a [(String, String)], k: &str) -> Option<&'a str> {
    qs.iter().find(|(qk, _)| qk == k).map(|(_, v)| v.as_str())
}

/// Dispatches normal (non-fault-injected) mock HTTP requests by endpoint.
pub(super) async fn handle_normal(
    stream: &mut TcpStream,
    req: &RecordedReq,
    state: &Arc<Mutex<ServerState>>,
) {
    let (path, query) = req
        .path_and_query
        .split_once('?')
        .unwrap_or((&req.path_and_query, ""));
    let qs: Vec<(String, String)> = form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect();

    if let Some(session_id) = path.strip_prefix("/upload/session/") {
        if handle_resumable_session(stream, req, state, session_id).await {
            return;
        }
    }

    if req.method == "POST" && path == "/upload/storage/v1/b/test-bucket/o" {
        match qget(&qs, "uploadType") {
            Some("media") => {
                handle_upload_media(stream, req, state, qget(&qs, "name")).await;
                return;
            }
            Some("multipart") => {
                handle_upload_multipart(stream, req, state, qget(&qs, "ifGenerationMatch")).await;
                return;
            }
            Some("resumable") => {
                handle_upload_resumable_start(stream, req, state, &qs).await;
                return;
            }
            _ => {}
        }
    }

    if req.method == "GET" && path == "/storage/v1/b/test-bucket/o" {
        handle_storage_list(stream, state, qget(&qs, "prefix").unwrap_or("")).await;
        return;
    }

    if let Some(obj_enc) = path.strip_prefix("/storage/v1/b/test-bucket/o/") {
        if handle_storage_object(stream, req, state, obj_enc, &qs).await {
            return;
        }
    }

    if path.starts_with(FS_ROOT) && handle_firestore(stream, req, state, path).await {
        return;
    }

    write_response(stream, 404, "Not Found", &[], b"unhandled").await;
}

enum SessionAction {
    NotFound,
    Conflict,
    More(usize),
    Done(String),
}

fn finalize_session(st: &mut ServerState, session_id: &str) -> SessionAction {
    let Some(sess) = st.sessions.get_mut(session_id) else {
        return SessionAction::NotFound;
    };
    let obj = sess.object.clone();
    let ct = sess.content_type.clone();
    let meta = sess.metadata.clone();
    let if_gen0 = sess.if_generation_match_zero;
    let data = std::mem::take(&mut sess.data);
    if if_gen0 && st.objects.contains_key(&obj) {
        SessionAction::Conflict
    } else {
        st.next_gen += 1;
        let gen = st.next_gen;
        let item = StoredItem {
            content_type: ct,
            data,
            metadata: meta,
            generation: gen,
        };
        let json_str = object_json("test-bucket", &obj, &item);
        st.objects.insert(obj, item);
        SessionAction::Done(json_str)
    }
}

async fn handle_resumable_session(
    stream: &mut TcpStream,
    req: &RecordedReq,
    state: &Arc<Mutex<ServerState>>,
    session_id: &str,
) -> bool {
    if req.method == "DELETE" {
        {
            let mut st = state.lock().unwrap();
            if let Some(sess) = st.sessions.get_mut(session_id) {
                sess.cancelled = true;
            }
        }
        write_response(stream, 204, "No Content", &[], b"").await;
        return true;
    }
    if req.method != "PUT" {
        return false;
    }

    let action = {
        let mut st = state.lock().unwrap();
        let outcome = if let Some(sess) = st.sessions.get_mut(session_id) {
            if let Some(cr) = req.headers.get("content-range") {
                if let Some((start, end, total)) = parse_cr_all(cr) {
                    if start == sess.data.len() {
                        sess.data.extend_from_slice(&req.body);
                    }
                    if total.is_some_and(|t| end + 1 >= t) {
                        None
                    } else {
                        Some(SessionAction::More(sess.data.len()))
                    }
                } else {
                    Some(SessionAction::NotFound)
                }
            } else {
                // 0-byte upload finalization without Content-Range.
                sess.data.extend_from_slice(&req.body);
                None
            }
        } else {
            Some(SessionAction::NotFound)
        };
        outcome.unwrap_or_else(|| finalize_session(&mut st, session_id))
    };

    match action {
        SessionAction::NotFound => {
            write_response(stream, 404, "Not Found", &[], b"bad upload").await
        }
        SessionAction::Conflict => {
            write_response(stream, 412, "Precondition Failed", &[], b"exists").await
        }
        SessionAction::More(n) => {
            let mut hdrs = Vec::new();
            if n > 0 {
                hdrs.push(("Range", format!("bytes=0-{}", n - 1)));
            }
            write_response(stream, 308, "Permanent Redirect", &hdrs, b"").await;
        }
        SessionAction::Done(body) => write_json(stream, body.as_bytes()).await,
    }
    true
}

async fn handle_upload_media(
    stream: &mut TcpStream,
    req: &RecordedReq,
    state: &Arc<Mutex<ServerState>>,
    name: Option<&str>,
) {
    let obj = name.unwrap_or_default().to_string();
    let ct = req
        .headers
        .get("content-type")
        .cloned()
        .unwrap_or_else(|| "application/octet-stream".into());
    let json_str = {
        let mut st = state.lock().unwrap();
        st.next_gen += 1;
        let gen = st.next_gen;
        let item = StoredItem {
            content_type: ct,
            data: req.body.clone(),
            metadata: BTreeMap::new(),
            generation: gen,
        };
        let json_str = object_json("test-bucket", &obj, &item);
        st.objects.insert(obj, item);
        json_str
    };
    write_json(stream, json_str.as_bytes()).await;
}

async fn handle_upload_multipart(
    stream: &mut TcpStream,
    req: &RecordedReq,
    state: &Arc<Mutex<ServerState>>,
    if_gen_match: Option<&str>,
) {
    let ct_hdr = req.headers.get("content-type").cloned().unwrap_or_default();
    let boundary = ct_hdr
        .split("boundary=")
        .nth(1)
        .unwrap_or("")
        .trim()
        .to_string();
    let delim = format!("--{boundary}");
    let body_bytes = &req.body;
    let find_sub = |hay: &[u8], needle: &[u8], from: usize| {
        hay[from..]
            .windows(needle.len())
            .position(|w| w == needle)
            .map(|i| from + i)
    };
    let p1 = find_sub(body_bytes, delim.as_bytes(), 0).unwrap() + delim.len();
    let meta_hdr_end = find_sub(body_bytes, b"\r\n\r\n", p1).unwrap() + 4;
    let p2 = find_sub(body_bytes, format!("\r\n{delim}").as_bytes(), meta_hdr_end).unwrap();
    let meta_json: Value = serde_json::from_slice(&body_bytes[meta_hdr_end..p2]).unwrap();
    let part2_start = p2 + 2 + delim.len();
    let data_start = find_sub(body_bytes, b"\r\n\r\n", part2_start).unwrap() + 4;
    let data_end = find_sub(body_bytes, format!("\r\n{delim}--").as_bytes(), data_start).unwrap();
    let data = body_bytes[data_start..data_end].to_vec();
    let obj = meta_json["name"].as_str().unwrap().to_string();
    let ct = meta_json["contentType"]
        .as_str()
        .unwrap_or("application/octet-stream")
        .to_string();
    let if_gen = if_gen_match.and_then(|s| s.parse::<u64>().ok());

    let outcome = {
        let mut st = state.lock().unwrap();
        let cur_gen = st.objects.get(&obj).map(|o| o.generation).unwrap_or(0);
        if if_gen.is_some_and(|exp| exp != cur_gen) {
            None
        } else {
            st.next_gen += 1;
            let gen = st.next_gen;
            let item = StoredItem {
                content_type: ct,
                data,
                metadata: BTreeMap::new(),
                generation: gen,
            };
            let json_str = object_json("test-bucket", &obj, &item);
            st.objects.insert(obj, item);
            Some(json_str)
        }
    };
    match outcome {
        Some(json_str) => write_json(stream, json_str.as_bytes()).await,
        None => write_response(stream, 412, "Precondition Failed", &[], b"mismatch").await,
    }
}

async fn handle_upload_resumable_start(
    stream: &mut TcpStream,
    req: &RecordedReq,
    state: &Arc<Mutex<ServerState>>,
    qs: &[(String, String)],
) {
    let meta: Value = serde_json::from_slice(&req.body).unwrap_or_else(|_| json!({}));
    let obj = qget(qs, "name")
        .map(str::to_string)
        .or_else(|| meta.get("name").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default();
    let if_gen0 = qget(qs, "ifGenerationMatch") == Some("0");
    let ct = meta
        .get("contentType")
        .and_then(Value::as_str)
        .or_else(|| req.headers.get("x-upload-content-type").map(String::as_str))
        .unwrap_or("application/octet-stream")
        .to_string();
    let mut custom = BTreeMap::new();
    if let Some(m) = meta.get("metadata").and_then(Value::as_object) {
        for (k, v) in m {
            if let Some(s) = v.as_str() {
                custom.insert(k.clone(), s.to_string());
            }
        }
    }
    let sid = {
        let mut st = state.lock().unwrap();
        if if_gen0 && st.objects.contains_key(&obj) {
            None
        } else {
            st.next_session += 1;
            let sid = format!("s-{}", st.next_session);
            st.sessions.insert(
                sid.clone(),
                ResumeSession {
                    object: obj,
                    content_type: ct,
                    metadata: custom,
                    if_generation_match_zero: if_gen0,
                    data: Vec::new(),
                    cancelled: false,
                },
            );
            Some(sid)
        }
    };
    let Some(sid) = sid else {
        write_response(stream, 412, "Precondition Failed", &[], b"exists").await;
        return;
    };
    let host = req.headers.get("host").cloned().unwrap_or_default();
    let loc = format!("http://{host}/upload/session/{sid}");
    write_response(stream, 200, "OK", &[("Location", loc)], b"").await;
}

async fn handle_storage_list(
    stream: &mut TcpStream,
    state: &Arc<Mutex<ServerState>>,
    prefix: &str,
) {
    let items: Vec<Value> = {
        let st = state.lock().unwrap();
        st.objects
            .iter()
            .filter(|(k, _)| k.starts_with(prefix))
            .map(|(k, v)| {
                json!({
                    "name": k,
                    "bucket": "test-bucket",
                    "size": v.data.len().to_string(),
                    "contentType": v.content_type,
                    "generation": "1",
                    "etag": "test-etag",
                    "timeCreated": "2026-11-26T00:00:00Z",
                })
            })
            .collect()
    };
    let body = json!({ "kind": "storage#objects", "items": items }).to_string();
    write_json(stream, body.as_bytes()).await;
}

async fn handle_storage_object(
    stream: &mut TcpStream,
    req: &RecordedReq,
    state: &Arc<Mutex<ServerState>>,
    obj_enc: &str,
    qs: &[(String, String)],
) -> bool {
    let obj = percent_encoding::percent_decode_str(obj_enc)
        .decode_utf8_lossy()
        .into_owned();
    if req.method == "DELETE" {
        let removed = state.lock().unwrap().objects.remove(&obj).is_some();
        if removed {
            write_response(stream, 204, "No Content", &[], b"").await;
        } else {
            write_response(stream, 404, "Not Found", &[], b"not found").await;
        }
        return true;
    }
    if req.method != "GET" {
        return false;
    }

    let item = state.lock().unwrap().objects.get(&obj).cloned();
    let Some(item) = item else {
        write_response(stream, 404, "Not Found", &[], b"not found").await;
        return true;
    };
    if let Some(req_gen) = qget(qs, "generation") {
        if req_gen != item.generation.to_string() {
            write_response(stream, 404, "Not Found", &[], b"generation mismatch").await;
            return true;
        }
    }
    if qget(qs, "alt") == Some("media") {
        if let Some(range_hdr) = req.headers.get("range") {
            let total = item.data.len();
            match parse_byte_range(range_hdr, total) {
                Ok((start, end)) => {
                    let slice = &item.data[start..=end];
                    write_response(
                        stream,
                        206,
                        "Partial Content",
                        &[
                            ("Content-Type", item.content_type),
                            ("Content-Range", format!("bytes {start}-{end}/{total}")),
                            ("x-goog-generation", item.generation.to_string()),
                            ("ETag", "\"etag-1\"".into()),
                        ],
                        slice,
                    )
                    .await;
                }
                Err(()) => {
                    write_response(
                        stream,
                        416,
                        "Range Not Satisfiable",
                        &[("Content-Range", format!("bytes */{total}"))],
                        b"range not satisfiable",
                    )
                    .await;
                }
            }
        } else {
            write_response(
                stream,
                200,
                "OK",
                &[
                    ("Content-Type", item.content_type),
                    ("x-goog-generation", item.generation.to_string()),
                    ("ETag", "\"etag-1\"".into()),
                ],
                &item.data,
            )
            .await;
        }
    } else {
        let body = object_json("test-bucket", &obj, &item);
        write_json(stream, body.as_bytes()).await;
    }
    true
}

async fn handle_firestore(
    stream: &mut TcpStream,
    req: &RecordedReq,
    state: &Arc<Mutex<ServerState>>,
    path: &str,
) -> bool {
    let suffix = &path[FS_ROOT.len()..];
    match (req.method.as_str(), suffix) {
        ("POST", ":batchGet") => {
            handle_firestore_batch_get(stream, req, state).await;
            true
        }
        ("POST", ":runQuery") => {
            handle_firestore_run_query(stream, req, state).await;
            true
        }
        ("POST", ":commit") => {
            handle_firestore_commit(stream, req, state).await;
            true
        }
        _ => {
            if let Some(rel_enc) = suffix.strip_prefix('/') {
                handle_firestore_doc_or_col(stream, req, state, rel_enc).await
            } else {
                false
            }
        }
    }
}

async fn handle_firestore_batch_get(
    stream: &mut TcpStream,
    req: &RecordedReq,
    state: &Arc<Mutex<ServerState>>,
) {
    let body_json: Value = serde_json::from_slice(&req.body).unwrap_or_else(|_| json!({}));
    let names = body_json["documents"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let body = {
        let st = state.lock().unwrap();
        let out: Vec<Value> = names
            .iter()
            .map(|n| {
                let name = n.as_str().unwrap_or("");
                let rel = name.split_once("/documents/").map(|(_, r)| r).unwrap_or("");
                if let Some(doc) = st.documents.get(rel) {
                    json!({ "found": doc })
                } else {
                    json!({ "missing": name })
                }
            })
            .collect();
        serde_json::to_string(&out).unwrap()
    };
    write_json(stream, body.as_bytes()).await;
}

async fn handle_firestore_run_query(
    stream: &mut TcpStream,
    req: &RecordedReq,
    state: &Arc<Mutex<ServerState>>,
) {
    let body_json: Value = serde_json::from_slice(&req.body).unwrap_or_else(|_| json!({}));
    let col = body_json["structuredQuery"]["from"][0]["collectionId"]
        .as_str()
        .unwrap_or("");
    let prefix = format!("{col}/");
    let body = {
        let st = state.lock().unwrap();
        let out: Vec<Value> = st
            .documents
            .iter()
            .filter(|(k, _)| k.starts_with(&prefix))
            .map(|(_, doc)| json!({ "document": doc }))
            .collect();
        serde_json::to_string(&out).unwrap()
    };
    write_json(stream, body.as_bytes()).await;
}

async fn handle_firestore_commit(
    stream: &mut TcpStream,
    req: &RecordedReq,
    state: &Arc<Mutex<ServerState>>,
) {
    let body_json: Value = serde_json::from_slice(&req.body).unwrap_or_else(|_| json!({}));
    // As Google's answers: each write's `updateTime` (none after a delete) and the commit's time, a new
    // one each commit, so that a test tells this commit's version from an earlier one (crux#580).
    let body = {
        let mut st = state.lock().unwrap();
        st.next_gen += 1;
        let at = format!(
            "2026-11-27T00:01:{:02}.{:06}Z",
            st.next_gen % 60,
            st.next_gen
        );
        let mut results = Vec::new();
        for w in body_json["writes"].as_array().into_iter().flatten() {
            if let Some(name) = w["update"]["name"].as_str() {
                if let Some((_, rel)) = name.split_once("/documents/") {
                    let doc = json!({
                        "name": name,
                        "fields": w["update"]["fields"],
                        "createTime": "2026-11-27T00:00:00Z",
                        "updateTime": at,
                    });
                    st.documents.insert(rel.to_string(), doc);
                }
                results.push(json!({ "updateTime": at }));
            } else if let Some(name) = w["delete"].as_str() {
                if let Some((_, rel)) = name.split_once("/documents/") {
                    st.documents.remove(rel);
                }
                results.push(json!({}));
            }
        }
        json!({ "writeResults": results, "commitTime": at }).to_string()
    };
    write_json(stream, body.as_bytes()).await;
}

async fn handle_firestore_doc_or_col(
    stream: &mut TcpStream,
    req: &RecordedReq,
    state: &Arc<Mutex<ServerState>>,
    rel_enc: &str,
) -> bool {
    let rel = percent_encoding::percent_decode_str(rel_enc)
        .decode_utf8_lossy()
        .into_owned();
    let segs = rel.split('/').count();
    if req.method == "GET" && segs % 2 == 1 {
        let prefix = format!("{rel}/");
        let body = {
            let st = state.lock().unwrap();
            let docs: Vec<Value> = st
                .documents
                .iter()
                .filter(|(k, _)| k.starts_with(&prefix) && !k[prefix.len()..].contains('/'))
                .map(|(_, d)| d.clone())
                .collect();
            json!({ "documents": docs }).to_string()
        };
        write_json(stream, body.as_bytes()).await;
        return true;
    }
    if req.method == "GET" && segs.is_multiple_of(2) {
        let doc = state.lock().unwrap().documents.get(&rel).cloned();
        match doc {
            Some(d) => write_json(stream, d.to_string().as_bytes()).await,
            None => write_response(stream, 404, "Not Found", &[], b"not found").await,
        }
        return true;
    }
    if req.method == "PATCH" && segs.is_multiple_of(2) {
        let body_json: Value = serde_json::from_slice(&req.body).unwrap_or_else(|_| json!({}));
        let doc = json!({
            "name": format!("projects/test-proj/databases/(default)/documents/{rel}"),
            "fields": body_json["fields"],
            "createTime": "2026-11-27T00:00:00Z",
            "updateTime": "2026-11-27T00:00:01Z",
        });
        state.lock().unwrap().documents.insert(rel, doc.clone());
        write_json(stream, doc.to_string().as_bytes()).await;
        return true;
    }
    if req.method == "DELETE" && segs.is_multiple_of(2) {
        state.lock().unwrap().documents.remove(&rel);
        write_json(stream, b"{}").await;
        return true;
    }
    false
}
