//! Firestore REST client with typed documents, queries, bounded read retries, and optimistic
//! transactions.
//!
//! Generalized from `nerd/tracker`'s `store.rs` and `reverie`'s server/CLI store code:
//! reads carry each document's `updateTime` version, idempotent reads (`get_raw`, `list_raw`,
//! `batch_get`, `query_raw`) retry transport/timeout/408/429/5xx failures under a bounded
//! [`RetryPolicy`] with Storage's `10s` connect and `60s` per-attempt timeout defaults, and
//! transactions attach `currentDocument` preconditions (`updateTime` or `exists: false`) on
//! `:commit`, retrying automatically with bounded backoff on `ABORTED`, `FAILED_PRECONDITION`,
//! and `ALREADY_EXISTS`.

// arch: client

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::google_auth::{TokenProvider, TokenSource};
use crate::{
    build_http, env_nonempty, pct_encode_path, rfc3339_utc, send_unary_bytes_once,
    send_unary_bytes_with_retry, Error,
};
pub use crate::{
    RetryPolicy, DEFAULT_ATTEMPT_TIMEOUT, DEFAULT_CONNECT_TIMEOUT, DEFAULT_RETRY_PAUSES,
};

/// Default Firestore REST API root.
pub const FIRESTORE_REST_BASE: &str = "https://firestore.googleapis.com/v1/";

/// Default bounded retry count for [`Firestore::transaction`].
pub const DEFAULT_TX_ATTEMPTS: usize = 5;

/// Plain JSON map representing a Firestore document's fields.
pub type Doc = Map<String, Value>;

/// A decoded Firestore document with its resource name, relative path, fields, and timestamps.
#[derive(Clone, Debug, PartialEq)]
pub struct Document {
    pub name: String,
    pub path: String,
    pub fields: Doc,
    pub create_time: Option<String>,
    pub update_time: Option<String>,
}

/// One write's outcome in a `:commit` response.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WriteResult {
    /// The document's `updateTime` once the write applied (its previous one where the write changed
    /// nothing); absent after a delete.
    pub update_time: Option<String>,
    /// The values of the write's field transforms (as a server timestamp), decoded, in order.
    pub transform_results: Vec<Value>,
}

/// What a `:commit` answered: one [`WriteResult`] per write, in the order written, and its time.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CommitResult {
    pub write_results: Vec<WriteResult>,
    pub commit_time: Option<String>,
}

impl CommitResult {
    fn from_response(resp: &Value) -> Self {
        let time = |v: &Value| {
            v.get("updateTime")
                .and_then(Value::as_str)
                .map(String::from)
        };
        Self {
            write_results: resp
                .get("writeResults")
                .and_then(Value::as_array)
                .map(|results| {
                    results
                        .iter()
                        .map(|w| WriteResult {
                            update_time: time(w),
                            transform_results: w
                                .get("transformResults")
                                .and_then(Value::as_array)
                                .map(|vs| vs.iter().map(from_firestore_value).collect())
                                .unwrap_or_default(),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            commit_time: resp
                .get("commitTime")
                .and_then(Value::as_str)
                .map(String::from),
        }
    }
}

impl Document {
    /// Returns the document ID (last path segment).
    pub fn id(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    /// Deserializes the document's fields into a typed Rust struct.
    pub fn decode<T: DeserializeOwned>(&self) -> Result<T, Error> {
        serde_json::from_value(Value::Object(self.fields.clone()))
            .map_err(|e| Error::Unreached(format!("decode document {}: {e}", self.path)))
    }
}

/// Optional write precondition checked atomically by Firestore.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Precondition {
    Exists(bool),
    UpdateTime(String),
}

impl Precondition {
    fn to_json(&self) -> Value {
        match self {
            Precondition::Exists(b) => json!({ "exists": b }),
            Precondition::UpdateTime(t) => json!({ "updateTime": t }),
        }
    }
}

/// Options for [`Firestore::list_raw`] and [`Firestore::list`].
#[derive(Clone, Debug, Default)]
pub struct ListOptions {
    pub page_size: Option<u32>,
    pub page_token: Option<String>,
    pub order_by: Option<String>,
    pub mask: Option<Vec<String>>,
}

/// One page of listed documents.
#[derive(Clone, Debug)]
pub struct ListPage<T> {
    pub docs: Vec<T>,
    pub next_page_token: Option<String>,
}

/// Options for [`Firestore::patch_with`].
#[derive(Clone, Debug, Default)]
pub struct WriteOptions {
    pub mask: Option<Vec<String>>,
    pub precondition: Option<Precondition>,
    pub server_timestamps: Vec<String>,
}

/// One write inside a batch commit or optimistic transaction.
#[derive(Clone, Debug)]
pub enum WriteOp {
    Set {
        path: String,
        fields: Doc,
        mask: Option<Vec<String>>,
        server_timestamps: Vec<String>,
        precondition: Option<Precondition>,
    },
    /// A [`WriteOp::Set`] that also writes `timestamps`: top-level fields, each a Firestore
    /// timestamp, as JSON has none and a JSON string is stored as a string. A field in both
    /// `fields` and `timestamps` is the timestamp, and a `mask` takes in every one of them.
    SetTimed {
        path: String,
        fields: Doc,
        timestamps: Vec<(String, SystemTime)>,
        mask: Option<Vec<String>>,
        server_timestamps: Vec<String>,
        precondition: Option<Precondition>,
    },
    Delete {
        path: String,
        precondition: Option<Precondition>,
    },
}

/// Structured query builder for `:runQuery`.
#[derive(Clone, Debug)]
pub struct Query {
    parent: Option<String>,
    collection_id: String,
    all_descendants: bool,
    filters: Vec<Value>,
    orders: Vec<(String, bool)>,
    limit: Option<u32>,
    offset: Option<u32>,
    select: Option<Vec<String>>,
}

impl Query {
    /// Queries a collection (or subcollection when `.parent(...)` is set).
    pub fn collection(collection_id: impl Into<String>) -> Self {
        Self {
            parent: None,
            collection_id: collection_id.into(),
            all_descendants: false,
            filters: Vec::new(),
            orders: Vec::new(),
            limit: None,
            offset: None,
            select: None,
        }
    }

    /// Queries across all collection groups with this ID.
    pub fn collection_group(collection_id: impl Into<String>) -> Self {
        let mut q = Self::collection(collection_id);
        q.all_descendants = true;
        q
    }

    /// Sets the parent document path (e.g. `"accounts/alice"` for `accounts/alice/items`).
    pub fn parent(mut self, parent_doc_path: impl Into<String>) -> Self {
        let p = parent_doc_path.into().trim_matches('/').to_string();
        self.parent = (!p.is_empty()).then_some(p);
        self
    }

    /// Adds a field filter (`==`, `<`, `<=`, `>`, `>=`, `!=`, `array-contains`, `in`,
    /// `array-contains-any`, `not-in`, or the Firestore enum name like `"EQUAL"`).
    pub fn filter(mut self, field: impl Into<String>, op: &str, value: Value) -> Self {
        let op_name = normalize_filter_op(op);
        self.filters.push(json!({
            "fieldFilter": {
                "field": { "fieldPath": field.into() },
                "op": op_name,
                "value": to_firestore_value(&value),
            }
        }));
        self
    }

    /// Filters where `field` is `null`.
    pub fn is_null(mut self, field: impl Into<String>) -> Self {
        self.filters.push(json!({
            "unaryFilter": {
                "op": "IS_NULL",
                "field": { "fieldPath": field.into() },
            }
        }));
        self
    }

    /// Filters where `field` is not `null`.
    pub fn is_not_null(mut self, field: impl Into<String>) -> Self {
        self.filters.push(json!({
            "unaryFilter": {
                "op": "IS_NOT_NULL",
                "field": { "fieldPath": field.into() },
            }
        }));
        self
    }

    pub fn order_by(mut self, field: impl Into<String>, descending: bool) -> Self {
        self.orders.push((field.into(), descending));
        self
    }

    pub fn limit(mut self, limit: u32) -> Self {
        self.limit = Some(limit);
        self
    }

    pub fn offset(mut self, offset: u32) -> Self {
        self.offset = Some(offset);
        self
    }

    pub fn select(mut self, fields: &[&str]) -> Self {
        self.select = Some(fields.iter().map(|s| (*s).to_string()).collect());
        self
    }

    fn to_body(&self) -> Value {
        let mut sq = json!({
            "from": [{
                "collectionId": self.collection_id,
                "allDescendants": self.all_descendants,
            }]
        });
        match self.filters.len() {
            0 => {}
            1 => sq["where"] = self.filters[0].clone(),
            _ => {
                sq["where"] = json!({
                    "compositeFilter": {
                        "op": "AND",
                        "filters": self.filters,
                    }
                });
            }
        }
        if !self.orders.is_empty() {
            sq["orderBy"] = Value::Array(
                self.orders
                    .iter()
                    .map(|(f, desc)| {
                        json!({
                            "field": { "fieldPath": f },
                            "direction": if *desc { "DESCENDING" } else { "ASCENDING" },
                        })
                    })
                    .collect(),
            );
        }
        if let Some(limit) = self.limit {
            sq["limit"] = json!(limit);
        }
        if let Some(offset) = self.offset {
            sq["offset"] = json!(offset);
        }
        if let Some(fields) = &self.select {
            sq["select"] = json!({
                "fields": fields.iter().map(|f| json!({ "fieldPath": f })).collect::<Vec<_>>()
            });
        }
        json!({ "structuredQuery": sq })
    }
}

fn normalize_filter_op(op: &str) -> &str {
    match op {
        "==" | "=" => "EQUAL",
        "!=" => "NOT_EQUAL",
        "<" => "LESS_THAN",
        "<=" => "LESS_THAN_OR_EQUAL",
        ">" => "GREATER_THAN",
        ">=" => "GREATER_THAN_OR_EQUAL",
        "array-contains" => "ARRAY_CONTAINS",
        "in" => "IN",
        "array-contains-any" => "ARRAY_CONTAINS_ANY",
        "not-in" => "NOT_IN",
        other => other,
    }
}

/// Firestore REST client.
#[derive(Clone)]
pub struct Firestore {
    http: reqwest::Client,
    base: String,
    project: String,
    database: String,
    auth: TokenProvider,
    retry: RetryPolicy,
    connect_timeout: Duration,
    attempt_timeout: Duration,
}

impl Firestore {
    /// Connects to `FIRESTORE_EMULATOR_HOST` (as `Owner`) when set, else production Firestore with ADC.
    pub fn new(project: impl Into<String>) -> Self {
        let project = project.into();
        if let Some(host) = env_nonempty("FIRESTORE_EMULATOR_HOST") {
            Self::emulator(host, project)
        } else {
            Self::google(project, TokenSource::Adc)
        }
    }

    /// Connects to a local Firestore emulator (`host:port`) with `TokenSource::Owner` by default.
    pub fn emulator(host: impl Into<String>, project: impl Into<String>) -> Self {
        let host = host.into();
        let base = if host.starts_with("http://") || host.starts_with("https://") {
            format!("{}/v1/", host.trim_end_matches('/'))
        } else {
            format!("http://{}/v1/", host.trim_end_matches('/'))
        };
        Self::with_defaults(base, project.into(), TokenSource::Owner)
    }

    /// Connects to production Firestore using the given [`TokenSource`].
    pub fn google(project: impl Into<String>, source: TokenSource) -> Self {
        Self::with_defaults(FIRESTORE_REST_BASE.to_string(), project.into(), source)
    }

    fn with_defaults(base: String, project: String, source: TokenSource) -> Self {
        let connect_timeout = DEFAULT_CONNECT_TIMEOUT;
        let attempt_timeout = DEFAULT_ATTEMPT_TIMEOUT;
        Self {
            http: build_http(connect_timeout, attempt_timeout),
            base,
            project,
            database: "(default)".to_string(),
            auth: TokenProvider::new(source),
            retry: RetryPolicy::default(),
            connect_timeout,
            attempt_timeout,
        }
    }

    pub fn with_auth(mut self, source: TokenSource) -> Self {
        self.auth = TokenProvider::new(source);
        self
    }

    pub fn with_token_provider(mut self, provider: TokenProvider) -> Self {
        self.auth = provider;
        self
    }

    pub fn with_database(mut self, database: impl Into<String>) -> Self {
        self.database = database.into();
        self
    }

    pub fn with_base_url(mut self, base: impl Into<String>) -> Self {
        let mut s = base.into();
        if !s.ends_with('/') {
            s.push('/');
        }
        self.base = s;
        self
    }

    /// Sets the bounded [`RetryPolicy`] used for idempotent reads (`get_raw`, `list_raw`,
    /// `batch_get`, `query_raw`).
    pub fn with_retry_policy(mut self, mut policy: RetryPolicy) -> Self {
        policy.max_attempts = policy.max_attempts.max(1);
        self.retry = policy;
        self
    }

    /// Sets explicit retry pauses between idempotent read attempts (e.g.
    /// `vec![Duration::ZERO, Duration::ZERO]` in tests).
    pub fn with_retry_pauses(mut self, pauses: impl Into<Vec<Duration>>) -> Self {
        self.retry = RetryPolicy::from_pauses(pauses);
        self
    }

    /// Sets the per-attempt timeout used for Firestore REST requests.
    pub fn with_attempt_timeout(mut self, timeout: Duration) -> Self {
        self.attempt_timeout = timeout.max(Duration::from_millis(1));
        self.http = build_http(self.connect_timeout, self.attempt_timeout);
        self
    }

    /// Alias for [`Firestore::with_attempt_timeout`].
    pub fn with_timeout(self, timeout: Duration) -> Self {
        self.with_attempt_timeout(timeout)
    }

    /// Sets the TCP/TLS connect timeout on the underlying HTTP client.
    pub fn with_connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout.max(Duration::from_millis(1));
        self.http = build_http(self.connect_timeout, self.attempt_timeout);
        self
    }

    pub fn retry_policy(&self) -> &RetryPolicy {
        &self.retry
    }

    pub fn attempt_timeout(&self) -> Duration {
        self.attempt_timeout
    }

    pub fn connect_timeout(&self) -> Duration {
        self.connect_timeout
    }

    pub fn project(&self) -> &str {
        &self.project
    }

    pub fn database_name(&self) -> String {
        format!("projects/{}/databases/{}", self.project, self.database)
    }

    /// Full Firestore resource name for a relative document path (`collection/id`).
    pub fn doc_name(&self, path: &str) -> Result<String, Error> {
        let clean = clean_path(path)?;
        if clean.split('/').count() % 2 != 0 {
            return Err(Error::Unreached(format!(
                "document path {path:?} must have an even number of segments"
            )));
        }
        Ok(format!("{}/documents/{clean}", self.database_name()))
    }

    fn doc_url(&self, path: &str) -> Result<String, Error> {
        let clean = clean_path(path)?;
        if clean.split('/').count() % 2 != 0 {
            return Err(Error::Unreached(format!(
                "document path {path:?} must have an even number of segments"
            )));
        }
        Ok(format!(
            "{}{}/documents/{}",
            self.base,
            self.database_name(),
            pct_encode_path(&clean)
        ))
    }

    fn collection_url(&self, collection_path: &str) -> Result<String, Error> {
        let clean = clean_path(collection_path)?;
        if clean.split('/').count() % 2 == 0 {
            return Err(Error::Unreached(format!(
                "collection path {collection_path:?} must have an odd number of segments"
            )));
        }
        Ok(format!(
            "{}{}/documents/{}",
            self.base,
            self.database_name(),
            pct_encode_path(&clean)
        ))
    }

    async fn call_json(&self, req: reqwest::RequestBuilder) -> Result<Value, Error> {
        let (status, _, bytes) =
            send_unary_bytes_once(self.attempt_timeout, "firestore", req).await?;
        parse_json_response(status, &bytes).map_err(|err| self.auth.redact(err))
    }

    async fn call_json_with_retry<F, Fut>(&self, make_req: F) -> Result<Value, Error>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<reqwest::RequestBuilder, Error>>,
    {
        let (status, _, bytes) =
            send_unary_bytes_with_retry(&self.retry, self.attempt_timeout, "firestore", make_req)
                .await
                .map_err(|err| self.auth.redact(err))?;
        parse_json_response(status, &bytes).map_err(|err| self.auth.redact(err))
    }

    async fn authed_get_with_retry(&self, url: String) -> Result<Value, Error> {
        self.call_json_with_retry(|| {
            let url = url.clone();
            async move {
                let token = self.auth.bearer_for(&url).await?;
                Ok(self.http.get(url).bearer_auth(token))
            }
        })
        .await
    }

    async fn authed_post(&self, url: String, body: &Value) -> Result<Value, Error> {
        let token = self.auth.bearer_for(&url).await?;
        self.call_json(
            self.http
                .post(url)
                .bearer_auth(token)
                .header("content-type", "application/json")
                .body(body.to_string()),
        )
        .await
    }

    async fn authed_post_with_retry(&self, url: String, body: &Value) -> Result<Value, Error> {
        let body = Bytes::from(body.to_string());
        self.call_json_with_retry(|| {
            let url = url.clone();
            let body = body.clone();
            async move {
                let token = self.auth.bearer_for(&url).await?;
                Ok(self
                    .http
                    .post(url)
                    .bearer_auth(token)
                    .header("content-type", "application/json")
                    .body(body))
            }
        })
        .await
    }

    /// Reads one document, returning `Ok(None)` when missing.
    pub async fn get_raw(&self, path: &str) -> Result<Option<Document>, Error> {
        let url = self.doc_url(path)?;
        match self.authed_get_with_retry(url).await {
            Ok(v) => Ok(Some(from_firestore_doc(&v))),
            Err(err) if err.is_not_found() => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Reads and deserializes one document into `T`, returning `Ok(None)` when missing.
    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<Option<T>, Error> {
        self.get_raw(path)
            .await?
            .map(|doc| doc.decode())
            .transpose()
    }

    /// Reads multiple documents in one `:batchGet` RPC, preserving input order.
    pub async fn batch_get(&self, paths: &[&str]) -> Result<Vec<Option<Document>>, Error> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let mut names = Vec::with_capacity(paths.len());
        for p in paths {
            names.push(self.doc_name(p)?);
        }
        let answers = self
            .authed_post_with_retry(
                format!("{}{}/documents:batchGet", self.base, self.database_name()),
                &json!({ "documents": names }),
            )
            .await?;
        let mut found: HashMap<String, Document> = HashMap::new();
        for item in answers.as_array().into_iter().flatten() {
            if item["found"].is_object() {
                let doc = from_firestore_doc(&item["found"]);
                found.insert(doc.name.clone(), doc);
            }
        }
        Ok(names.iter().map(|n| found.get(n).cloned()).collect())
    }

    /// Lists documents in a collection (top-level or subcollection).
    pub async fn list_raw(
        &self,
        collection_path: &str,
        opts: ListOptions,
    ) -> Result<ListPage<Document>, Error> {
        let mut url = self.collection_url(collection_path)?;
        let mut params: Vec<(String, String)> = Vec::new();
        if let Some(ps) = opts.page_size {
            params.push(("pageSize".into(), ps.to_string()));
        }
        if let Some(pt) = opts.page_token {
            params.push(("pageToken".into(), pt));
        }
        if let Some(ob) = opts.order_by {
            params.push(("orderBy".into(), ob));
        }
        if let Some(mask) = opts.mask {
            for field in mask {
                params.push(("mask.fieldPaths".into(), field));
            }
        }
        if !params.is_empty() {
            let qs: String = form_urlencoded::Serializer::new(String::new())
                .extend_pairs(params)
                .finish();
            url.push('?');
            url.push_str(&qs);
        }
        let resp = self.authed_get_with_retry(url).await?;
        let docs = resp
            .get("documents")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().map(from_firestore_doc).collect())
            .unwrap_or_default();
        let next_page_token = resp
            .get("nextPageToken")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(String::from);
        Ok(ListPage {
            docs,
            next_page_token,
        })
    }

    /// Lists and deserializes documents in a collection.
    pub async fn list<T: DeserializeOwned>(
        &self,
        collection_path: &str,
        opts: ListOptions,
    ) -> Result<ListPage<T>, Error> {
        let page = self.list_raw(collection_path, opts).await?;
        let mut out = Vec::with_capacity(page.docs.len());
        for doc in page.docs {
            out.push(doc.decode()?);
        }
        Ok(ListPage {
            docs: out,
            next_page_token: page.next_page_token,
        })
    }

    /// Executes a structured query (`:runQuery`).
    pub async fn query_raw(&self, query: &Query) -> Result<Vec<Document>, Error> {
        let url = match &query.parent {
            Some(p) => format!("{}:runQuery", self.doc_url(p)?),
            None => format!("{}{}/documents:runQuery", self.base, self.database_name()),
        };
        let answers = self.authed_post_with_retry(url, &query.to_body()).await?;
        let docs = answers
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| item["document"].is_object())
            .map(|item| from_firestore_doc(&item["document"]))
            .collect();
        Ok(docs)
    }

    /// Executes a structured query and deserializes each matching document.
    pub async fn query<T: DeserializeOwned>(&self, query: &Query) -> Result<Vec<T>, Error> {
        self.query_raw(query)
            .await?
            .into_iter()
            .map(|d| d.decode())
            .collect()
    }

    /// Overwrites a document at `path` (creating it if absent).
    pub async fn set<T: Serialize>(&self, path: &str, value: &T) -> Result<Document, Error> {
        let fields = encode_typed(value)?;
        self.patch_with(path, fields, WriteOptions::default()).await
    }

    /// Creates a document at `path`, failing with `ALREADY_EXISTS` if it already exists.
    pub async fn create<T: Serialize>(&self, path: &str, value: &T) -> Result<Document, Error> {
        let fields = encode_typed(value)?;
        self.patch_with(
            path,
            fields,
            WriteOptions {
                precondition: Some(Precondition::Exists(false)),
                ..Default::default()
            },
        )
        .await
    }

    /// Updates only the keys present in `fields` (via `updateMask.fieldPaths`).
    pub async fn patch(&self, path: &str, fields: Doc) -> Result<Document, Error> {
        let mask: Vec<String> = fields.keys().cloned().collect();
        self.patch_with(
            path,
            fields,
            WriteOptions {
                mask: Some(mask),
                ..Default::default()
            },
        )
        .await
    }

    /// Patches or sets a document with optional field mask, preconditions, and server timestamps.
    pub async fn patch_with(
        &self,
        path: &str,
        fields: Doc,
        opts: WriteOptions,
    ) -> Result<Document, Error> {
        if opts.server_timestamps.is_empty()
            && !matches!(opts.precondition, Some(Precondition::UpdateTime(_)))
        {
            let mut url = self.doc_url(path)?;
            let mut params: Vec<(String, String)> = Vec::new();
            if let Some(mask) = &opts.mask {
                for field in mask {
                    params.push(("updateMask.fieldPaths".into(), field.clone()));
                }
            }
            if let Some(Precondition::Exists(exists)) = opts.precondition {
                params.push(("currentDocument.exists".into(), exists.to_string()));
            }
            if !params.is_empty() {
                let qs: String = form_urlencoded::Serializer::new(String::new())
                    .extend_pairs(params)
                    .finish();
                url.push('?');
                url.push_str(&qs);
            }
            let body = json!({ "fields": to_firestore_fields(&fields) });
            let token = self.auth.bearer_for(&url).await?;
            let resp = self
                .call_json(
                    self.http
                        .patch(url)
                        .bearer_auth(token)
                        .header("content-type", "application/json")
                        .body(body.to_string()),
                )
                .await?;
            return Ok(from_firestore_doc(&resp));
        }

        // A whole-document set with no server values leaves the document exactly as written, so its
        // fields and the commit's `updateTime` are the document: no read back (crux#580).
        let whole = opts.mask.is_none() && opts.server_timestamps.is_empty();
        let written = whole.then(|| (self.doc_name(path), to_firestore_fields(&fields)));
        let result = self
            .commit_results(vec![WriteOp::Set {
                path: path.to_string(),
                fields,
                mask: opts.mask,
                server_timestamps: opts.server_timestamps,
                precondition: opts.precondition,
            }])
            .await?;
        if let (Some((Ok(name), fields)), Some(update_time)) = (
            written,
            result
                .write_results
                .first()
                .and_then(|w| w.update_time.clone()),
        ) {
            return Ok(from_firestore_doc(&json!({
                "name": name,
                "fields": fields,
                "updateTime": update_time,
            })));
        }
        self.committed(path).await
    }

    /// [`Firestore::patch_with`] that also writes `timestamps`, top-level fields that are each a
    /// Firestore timestamp, as [`WriteOp::SetTimed`] has them.
    pub async fn patch_with_timestamps(
        &self,
        path: &str,
        fields: Doc,
        timestamps: Vec<(String, SystemTime)>,
        opts: WriteOptions,
    ) -> Result<Document, Error> {
        self.commit(vec![WriteOp::SetTimed {
            path: path.to_string(),
            fields,
            timestamps,
            mask: opts.mask,
            server_timestamps: opts.server_timestamps,
            precondition: opts.precondition,
        }])
        .await?;
        self.committed(path).await
    }

    /// Reads back a document just committed at `path`.
    async fn committed(&self, path: &str) -> Result<Document, Error> {
        self.get_raw(path)
            .await?
            .ok_or_else(|| Error::Unreached(format!("committed document {path} disappeared")))
    }

    /// Deletes a document, optionally enforcing a precondition.
    pub async fn delete(
        &self,
        path: &str,
        precondition: Option<Precondition>,
    ) -> Result<(), Error> {
        if let Some(Precondition::UpdateTime(_)) = precondition {
            return self
                .commit(vec![WriteOp::Delete {
                    path: path.to_string(),
                    precondition,
                }])
                .await;
        }
        let mut url = self.doc_url(path)?;
        if let Some(Precondition::Exists(exists)) = precondition {
            url.push_str(&format!("?currentDocument.exists={exists}"));
        }
        let token = self.auth.bearer_for(&url).await?;
        self.call_json(self.http.delete(url).bearer_auth(token))
            .await
            .map(|_| ())
    }

    /// Atomically commits a batch of writes via `:commit`.
    pub async fn commit(&self, writes: Vec<WriteOp>) -> Result<(), Error> {
        self.commit_results(writes).await.map(|_| ())
    }

    /// Atomically commits a batch of writes via `:commit` and returns what Firestore answered: each
    /// write's `updateTime`, in order, and the commit's time, so no caller reads a document back only
    /// to learn its new version (crux#580). An empty batch sends nothing and returns an empty result.
    pub async fn commit_results(&self, writes: Vec<WriteOp>) -> Result<CommitResult, Error> {
        if writes.is_empty() {
            return Ok(CommitResult::default());
        }
        let mut wire = Vec::with_capacity(writes.len());
        for w in writes {
            wire.push(self.encode_write_op(w, None)?);
        }
        self.post_commit(wire).await
    }

    async fn post_commit(&self, wire: Vec<Value>) -> Result<CommitResult, Error> {
        let resp = self
            .authed_post(
                format!("{}{}/documents:commit", self.base, self.database_name()),
                &json!({ "writes": wire }),
            )
            .await?;
        Ok(CommitResult::from_response(&resp))
    }

    fn encode_write_op(
        &self,
        op: WriteOp,
        reads: Option<&HashMap<String, Option<String>>>,
    ) -> Result<Value, Error> {
        match op {
            WriteOp::Set {
                path,
                fields,
                mask,
                server_timestamps,
                precondition,
            } => self.encode_write_op(
                WriteOp::SetTimed {
                    path,
                    fields,
                    timestamps: Vec::new(),
                    mask,
                    server_timestamps,
                    precondition,
                },
                reads,
            ),
            WriteOp::SetTimed {
                path,
                fields,
                timestamps,
                mut mask,
                server_timestamps,
                precondition,
            } => {
                let name = self.doc_name(&path)?;
                let mut fields = to_firestore_fields(&fields);
                for (field, at) in timestamps {
                    if let Some(mask) = mask.as_mut().filter(|m| !m.contains(&field)) {
                        mask.push(field.clone());
                    }
                    fields.insert(field, to_firestore_timestamp(at)?);
                }
                for ts_field in &server_timestamps {
                    fields.remove(ts_field);
                }
                let mut w = json!({
                    "update": {
                        "name": name,
                        "fields": fields,
                    }
                });
                if let Some(mask) = mask {
                    w["updateMask"] = json!({ "fieldPaths": mask });
                }
                if !server_timestamps.is_empty() {
                    w["updateTransforms"] = Value::Array(
                        server_timestamps
                            .into_iter()
                            .map(|field_path| {
                                json!({
                                    "fieldPath": field_path,
                                    "setToServerValue": "REQUEST_TIME",
                                })
                            })
                            .collect(),
                    );
                }
                if let Some(cond) = precondition {
                    w["currentDocument"] = cond.to_json();
                } else if let Some(reads) = reads {
                    if let Some(version) = reads.get(&name) {
                        w["currentDocument"] = match version {
                            Some(t) => json!({ "updateTime": t }),
                            None => json!({ "exists": false }),
                        };
                    }
                }
                Ok(w)
            }
            WriteOp::Delete { path, precondition } => {
                let name = self.doc_name(&path)?;
                let mut w = json!({ "delete": name });
                if let Some(cond) = precondition {
                    w["currentDocument"] = cond.to_json();
                } else if let Some(reads) = reads {
                    if let Some(version) = reads.get(&name) {
                        w["currentDocument"] = match version {
                            Some(t) => json!({ "updateTime": t }),
                            None => json!({ "exists": false }),
                        };
                    }
                }
                Ok(w)
            }
        }
    }

    /// Runs an optimistic read-modify-write transaction with [`DEFAULT_TX_ATTEMPTS`] retries.
    pub async fn transaction<T, F, Fut>(&self, f: F) -> Result<T, Error>
    where
        F: FnMut(Tx) -> Fut,
        Fut: Future<Output = Result<T, Error>>,
    {
        self.run_transaction(DEFAULT_TX_ATTEMPTS, f).await
    }

    /// Runs an optimistic transaction with up to `max_attempts` bounded retries on `ABORTED`,
    /// `FAILED_PRECONDITION`, and `ALREADY_EXISTS`.
    pub async fn run_transaction<T, F, Fut>(&self, max_attempts: usize, f: F) -> Result<T, Error>
    where
        F: FnMut(Tx) -> Fut,
        Fut: Future<Output = Result<T, Error>>,
    {
        self.run_transaction_with_results(max_attempts, f)
            .await
            .map(|(val, _)| val)
    }

    /// [`Firestore::transaction`] that also returns the commit's [`CommitResult`].
    pub async fn transaction_with_results<T, F, Fut>(
        &self,
        f: F,
    ) -> Result<(T, CommitResult), Error>
    where
        F: FnMut(Tx) -> Fut,
        Fut: Future<Output = Result<T, Error>>,
    {
        self.run_transaction_with_results(DEFAULT_TX_ATTEMPTS, f)
            .await
    }

    /// [`Firestore::run_transaction`] that also returns the successful attempt's [`CommitResult`]:
    /// each queued write's `updateTime`, in the order queued, and the commit's time (crux#580).
    pub async fn run_transaction_with_results<T, F, Fut>(
        &self,
        max_attempts: usize,
        mut f: F,
    ) -> Result<(T, CommitResult), Error>
    where
        F: FnMut(Tx) -> Fut,
        Fut: Future<Output = Result<T, Error>>,
    {
        let attempts = max_attempts.max(1);
        for attempt in 0..attempts {
            let tx = Tx::new(self.clone());
            match f(tx.clone()).await {
                Ok(val) => match tx.commit_results().await {
                    Ok(result) => return Ok((val, result)),
                    Err(err) if err.lost() && attempt + 1 < attempts => {}
                    Err(err) => return Err(err),
                },
                Err(err) if err.lost() && attempt + 1 < attempts => {}
                Err(err) => return Err(err),
            }
            let backoff_ms = 15u64.saturating_mul(1u64 << attempt.min(5)).min(250);
            tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
        }
        unreachable!("loop returns on last attempt")
    }
}

/// Optimistic transaction tracking document `updateTime` versions across reads and writes.
#[derive(Clone)]
pub struct Tx {
    client: Firestore,
    state: Arc<Mutex<TxState>>,
}

#[derive(Default)]
struct TxState {
    reads: HashMap<String, Option<String>>,
    writes: Vec<WriteOp>,
}

impl Tx {
    fn new(client: Firestore) -> Self {
        Self {
            client,
            state: Arc::new(Mutex::new(TxState::default())),
        }
    }

    fn record_read(&self, name: &str, update_time: Option<String>) {
        self.state
            .lock()
            .unwrap()
            .reads
            .entry(name.to_string())
            .or_insert(update_time);
    }

    /// Reads one document and records its `updateTime` (or absence) as an optimistic precondition.
    pub async fn get_raw(&self, path: &str) -> Result<Option<Document>, Error> {
        let name = self.client.doc_name(path)?;
        let doc = self.client.get_raw(path).await?;
        let version = doc.as_ref().and_then(|d| d.update_time.clone());
        self.record_read(&name, version);
        Ok(doc)
    }

    /// Reads and deserializes one document while recording its optimistic precondition.
    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<Option<T>, Error> {
        self.get_raw(path)
            .await?
            .map(|doc| doc.decode())
            .transpose()
    }

    /// Batch-reads documents and records each document's version (or absence).
    pub async fn batch_get(&self, paths: &[&str]) -> Result<Vec<Option<Document>>, Error> {
        let docs = self.client.batch_get(paths).await?;
        for (path, doc) in paths.iter().zip(&docs) {
            let name = self.client.doc_name(path)?;
            let version = doc.as_ref().and_then(|d| d.update_time.clone());
            self.record_read(&name, version);
        }
        Ok(docs)
    }

    /// Runs a query and records each matched document's `updateTime` in the transaction.
    pub async fn query_raw(&self, query: &Query) -> Result<Vec<Document>, Error> {
        let docs = self.client.query_raw(query).await?;
        for doc in &docs {
            self.record_read(&doc.name, doc.update_time.clone());
        }
        Ok(docs)
    }

    /// Runs a typed query inside the transaction.
    pub async fn query<T: DeserializeOwned>(&self, query: &Query) -> Result<Vec<T>, Error> {
        self.query_raw(query)
            .await?
            .into_iter()
            .map(|d| d.decode())
            .collect()
    }

    /// Queues a full document write in the transaction.
    pub fn set<T: Serialize>(&self, path: impl Into<String>, value: &T) -> Result<(), Error> {
        let fields = encode_typed(value)?;
        self.set_raw(path, fields);
        Ok(())
    }

    /// Queues a full raw document write in the transaction.
    pub fn set_raw(&self, path: impl Into<String>, fields: Doc) {
        self.state.lock().unwrap().writes.push(WriteOp::Set {
            path: path.into(),
            fields,
            mask: None,
            server_timestamps: Vec::new(),
            precondition: None,
        });
    }

    /// Queues a create-only write (`currentDocument.exists = false`) in the transaction.
    pub fn create<T: Serialize>(&self, path: impl Into<String>, value: &T) -> Result<(), Error> {
        let fields = encode_typed(value)?;
        self.state.lock().unwrap().writes.push(WriteOp::Set {
            path: path.into(),
            fields,
            mask: None,
            server_timestamps: Vec::new(),
            precondition: Some(Precondition::Exists(false)),
        });
        Ok(())
    }

    /// Queues a partial field patch in the transaction.
    pub fn patch(&self, path: impl Into<String>, fields: Doc) {
        let mask: Vec<String> = fields.keys().cloned().collect();
        self.state.lock().unwrap().writes.push(WriteOp::Set {
            path: path.into(),
            fields,
            mask: Some(mask),
            server_timestamps: Vec::new(),
            precondition: None,
        });
    }

    /// Queues a write operation directly in the transaction.
    pub fn push(&self, op: WriteOp) {
        self.state.lock().unwrap().writes.push(op);
    }

    /// Queues a document delete in the transaction.
    pub fn delete(&self, path: impl Into<String>) {
        self.state.lock().unwrap().writes.push(WriteOp::Delete {
            path: path.into(),
            precondition: None,
        });
    }

    /// Commits all queued writes atomically, holding every written document to the `updateTime`
    /// observed when it was read (or `exists: false` when read as absent).
    pub async fn commit(&self) -> Result<(), Error> {
        self.commit_results().await.map(|_| ())
    }

    /// [`Tx::commit`] that returns each queued write's `updateTime`, in the order queued, and the
    /// commit's time (crux#580). With nothing queued it sends nothing and returns an empty result.
    pub async fn commit_results(&self) -> Result<CommitResult, Error> {
        let (reads, writes) = {
            let mut state = self.state.lock().unwrap();
            let writes = std::mem::take(&mut state.writes);
            let reads = state.reads.clone();
            (reads, writes)
        };
        if writes.is_empty() {
            return Ok(CommitResult::default());
        }
        let mut wire = Vec::with_capacity(writes.len());
        for op in writes {
            wire.push(self.client.encode_write_op(op, Some(&reads))?);
        }
        self.client.post_commit(wire).await
    }
}

fn parse_json_response(status: u16, bytes: &[u8]) -> Result<Value, Error> {
    let text = String::from_utf8_lossy(bytes);
    if status >= 300 {
        return Err(Error::Said(status, text.trim().to_string()));
    }
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&text).map_err(|e| Error::Unreached(format!("invalid JSON: {e}")))
}

fn clean_path(path: &str) -> Result<String, Error> {
    let trimmed = path.trim().trim_matches('/');
    if trimmed.is_empty()
        || trimmed.contains('\0')
        || trimmed.contains('\\')
        || trimmed
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return Err(Error::Unreached(format!("invalid Firestore path {path:?}")));
    }
    Ok(trimmed.to_string())
}

/// Serializes `value` into a plain JSON object for Firestore field encoding.
pub fn encode_typed<T: Serialize>(value: &T) -> Result<Doc, Error> {
    match serde_json::to_value(value).map_err(|e| Error::Unreached(e.to_string()))? {
        Value::Object(map) => Ok(map),
        other => Err(Error::Unreached(format!(
            "Firestore document must serialize to a JSON object, got {other}"
        ))),
    }
}

/// Encodes a plain JSON value into Firestore REST's tagged `Value` representation.
pub fn to_firestore_value(v: &Value) -> Value {
    match v {
        Value::Null => json!({ "nullValue": null }),
        Value::Bool(b) => json!({ "booleanValue": b }),
        Value::Number(n) if n.is_i64() || n.is_u64() => json!({ "integerValue": n.to_string() }),
        Value::Number(n) => json!({ "doubleValue": n }),
        Value::String(s) => json!({ "stringValue": s }),
        Value::Array(a) => json!({
            "arrayValue": { "values": a.iter().map(to_firestore_value).collect::<Vec<_>>() }
        }),
        Value::Object(o) => json!({
            "mapValue": { "fields": to_firestore_fields(o) }
        }),
    }
}

/// Encodes a moment as Firestore REST's `timestampValue`, to the microsecond Firestore keeps,
/// later digits cut off. [`from_firestore_value`] reads one back as its RFC 3339 string.
pub fn to_firestore_timestamp(at: SystemTime) -> Result<Value, Error> {
    // Firestore's last second is 9999-12-31T23:59:59Z.
    let since = at
        .duration_since(UNIX_EPOCH)
        .ok()
        .filter(|d| d.as_secs() <= 253_402_300_799)
        .ok_or_else(|| {
            Error::Unreached("a Firestore timestamp is from 1970 to 9999 here".to_string())
        })?;
    let whole = rfc3339_utc(since.as_secs());
    let at = match since.subsec_micros() {
        0 => whole,
        micros => format!("{}.{micros:06}Z", whole.trim_end_matches('Z')),
    };
    Ok(json!({ "timestampValue": at }))
}

/// Encodes a plain JSON object into Firestore REST's `fields` map.
pub fn to_firestore_fields(doc: &Doc) -> Map<String, Value> {
    doc.iter()
        .map(|(k, v)| (k.clone(), to_firestore_value(v)))
        .collect()
}

/// Decodes a Firestore REST tagged `Value` back into plain JSON.
pub fn from_firestore_value(v: &Value) -> Value {
    let Some((kind, inner)) = v.as_object().and_then(|o| o.iter().next()) else {
        return Value::Null;
    };
    match kind.as_str() {
        "integerValue" => inner
            .as_str()
            .and_then(|s| s.parse::<i64>().ok())
            .map_or_else(|| inner.clone(), |n| json!(n)),
        // Firestore REST can omit `.0` for whole-number doubles; keep them as JSON floats
        // so callers do not read them as integers and round-trips stay `doubleValue`.
        "doubleValue" => inner
            .as_f64()
            .and_then(serde_json::Number::from_f64)
            .map_or_else(|| inner.clone(), Value::Number),
        "arrayValue" => Value::Array(
            inner
                .get("values")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(from_firestore_value)
                .collect(),
        ),
        "mapValue" => Value::Object(
            inner
                .get("fields")
                .and_then(Value::as_object)
                .map(|f| {
                    f.iter()
                        .map(|(k, v)| (k.clone(), from_firestore_value(v)))
                        .collect()
                })
                .unwrap_or_default(),
        ),
        _ => inner.clone(),
    }
}

/// Decodes a Firestore REST `Document` JSON object into [`Document`].
pub fn from_firestore_doc(raw: &Value) -> Document {
    let name = raw
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let path = name
        .split_once("/documents/")
        .map(|(_, p)| p.to_string())
        .unwrap_or_else(|| name.clone());
    let fields = raw
        .get("fields")
        .and_then(Value::as_object)
        .map(|f| {
            f.iter()
                .map(|(k, v)| (k.clone(), from_firestore_value(v)))
                .collect()
        })
        .unwrap_or_default();
    Document {
        name,
        path,
        fields,
        create_time: raw
            .get("createTime")
            .and_then(Value::as_str)
            .map(String::from),
        update_time: raw
            .get("updateTime")
            .and_then(Value::as_str)
            .map(String::from),
    }
}
