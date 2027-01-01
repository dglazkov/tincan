// arch: client
// Firestore REST plumbing, value coding, errors and abortable sleeps. Part of collab-cli.mjs, the zero-dependency plain-Node collaborator helper (crux#594).

export const DEFAULT_MAX_PER_ROOM = 200;
export const DEFAULT_MAX_TOTAL = 2000;
export const DEFAULT_MAX_TASKS = 100;
export const DEFAULT_MAX_DOC_STATES = 512;
export const DEFAULT_CLAIM_TTL_MS = 120_000;
export const DEFAULT_HEARTBEAT_INTERVAL_MS = 30_000;
export const DEFAULT_PROGRESS_THROTTLE_MS = 2_000;
export const DEFAULT_INITIAL_BACKOFF_MS = 200;
export const DEFAULT_MAX_BACKOFF_MS = 15_000;

const FIRESTORE_HTTPS_ORIGIN = "https://firestore.googleapis.com";
const MAX_BATCH_WRITES = 500;

const GRPC_CODE_NAMES = {
  1: "CANCELLED",
  2: "UNKNOWN",
  3: "INVALID_ARGUMENT",
  4: "DEADLINE_EXCEEDED",
  5: "NOT_FOUND",
  6: "ALREADY_EXISTS",
  7: "PERMISSION_DENIED",
  8: "RESOURCE_EXHAUSTED",
  9: "FAILED_PRECONDITION",
  10: "ABORTED",
  11: "OUT_OF_RANGE",
  12: "UNIMPLEMENTED",
  13: "INTERNAL",
  14: "UNAVAILABLE",
  15: "DATA_LOSS",
  16: "UNAUTHENTICATED",
};

const NON_RETRIABLE_CODES = new Set([
  "INVALID_ARGUMENT",
  "PERMISSION_DENIED",
  "NOT_FOUND",
  "ALREADY_EXISTS",
  "FAILED_PRECONDITION",
  "OUT_OF_RANGE",
  "UNIMPLEMENTED",
]);

export class CollabCliError extends Error {
  /** @param {string} message @param {{ code?: string; status?: number; body?: unknown }} [details] */
  constructor(message, details = {}) {
    super(message);
    this.name = "CollabCliError";
    this.code = details.code;
    this.status = details.status;
    this.body = details.body;
  }
}

function cleanCollectionPath(path) {
  if (typeof path !== "string") {
    throw new TypeError(`Invalid Firestore collection path ${JSON.stringify(path)}`);
  }
  const parts = path
    .replace(/^\/+|\/+$/g, "")
    .split("/")
    .filter(Boolean);
  if (parts.length < 1 || parts.length % 2 !== 1) {
    throw new Error(`Invalid Firestore collection path ${JSON.stringify(path)}`);
  }
  return parts.join("/");
}

function isValidDocId(trimmed) {
  return Boolean(trimmed) && trimmed !== "." && trimmed !== ".." && !trimmed.includes("/");
}

function cleanDocId(id) {
  const trimmed = typeof id === "string" ? id.trim() : "";
  if (!isValidDocId(trimmed)) {
    throw new Error(`Invalid Firestore document id ${JSON.stringify(id)}`);
  }
  return trimmed;
}

function pctEncodePath(path) {
  return path
    .split("/")
    .map((seg) => encodeURIComponent(seg))
    .join("/");
}

const LOOPBACK_HOSTNAMES = new Set(["127.0.0.1", "[::1]", "localhost"]);

/** The origin's scheme, host and port, without any user, password, path or query; the given text when it cannot be parsed. */
function shownOrigin(origin) {
  try {
    const url = new URL(origin);
    if (url.origin && url.origin !== "null") return url.origin;
    return `${url.protocol}//${url.host}`;
  } catch {
    return origin.replace(/^([a-z][a-z0-9+.-]*:\/\/)?[^@/]*@/i, "$1");
  }
}

function isHttpsOrigin(origin) {
  try {
    return new URL(origin).protocol === "https:";
  } catch {
    return false;
  }
}

function isLoopbackOrigin(origin) {
  try {
    return LOOPBACK_HOSTNAMES.has(new URL(origin).hostname.toLowerCase());
  } catch {
    return false;
  }
}

let warnedTokenToVariableEmulator = false;

/** Says once for each process that a caller's token goes to the emulator FIRESTORE_EMULATOR_HOST names. */
function warnTokenToVariableEmulator(shown) {
  if (warnedTokenToVariableEmulator) return;
  warnedTokenToVariableEmulator = true;
  process.stderr.write(
    `collab-cli: FIRESTORE_EMULATOR_HOST is set, so the caller's bearer token goes to the emulator at ${shown}, not to live Firestore\n`,
  );
}

function resolveEndpoint(options) {
  if (!options || typeof options.projectId !== "string" || !options.projectId.trim()) {
    throw new Error("projectId is required");
  }
  const projectId = options.projectId.trim();
  const databaseId =
    typeof options.databaseId === "string" && options.databaseId.trim()
      ? options.databaseId.trim()
      : "(default)";

  let origin;
  let isEmulator = false;
  let fromVariable = false;
  if (typeof options.baseUrl === "string" && options.baseUrl.trim()) {
    origin = options.baseUrl.trim().replace(/\/+$/, "");
    isEmulator = origin.startsWith("http://");
  } else {
    fromVariable = options.host === undefined || options.host === null;
    const rawHost = options.host ?? process.env.FIRESTORE_EMULATOR_HOST;
    if (typeof rawHost === "string" && rawHost.trim()) {
      const trimmed = rawHost.trim().replace(/\/+$/, "");
      origin = trimmed.includes("://") ? trimmed : `http://${trimmed}`;
      isEmulator = true;
    } else {
      origin = FIRESTORE_HTTPS_ORIGIN;
      fromVariable = false;
    }
  }

  // A caller's own token never goes in clear text off this machine, nor quietly to the emulator a
  // leftover FIRESTORE_EMULATOR_HOST names (crux#632). Errors and the warning name the origin, never the token.
  const callerToken =
    typeof options.getToken === "function" || (typeof options.token === "string" && options.token.trim() !== "");
  if (callerToken && origin !== FIRESTORE_HTTPS_ORIGIN) {
    const shown = shownOrigin(origin);
    if (!isHttpsOrigin(origin) && !isLoopbackOrigin(origin)) {
      throw new CollabCliError(
        `Refusing to send a bearer token over plain HTTP to ${shown}: only a loopback emulator (127.0.0.1, [::1], localhost) may take one unencrypted`,
        { code: "UNAUTHENTICATED" },
      );
    }
    if (fromVariable) warnTokenToVariableEmulator(shown);
  }

  let getToken;
  if (typeof options.getToken === "function") {
    getToken = async () => {
      const tok = await options.getToken();
      if (typeof tok !== "string" || !tok.trim()) {
        throw new CollabCliError("Token provider returned an empty bearer token", {
          code: "UNAUTHENTICATED",
        });
      }
      return tok.trim();
    };
  } else if (typeof options.token === "string" && options.token.trim()) {
    const staticToken = options.token.trim();
    getToken = async () => staticToken;
  } else if (isEmulator) {
    getToken = async () => "owner";
  } else {
    throw new CollabCliError(
      "A bearer token provider (getToken or token) is required for live Firestore",
      { code: "UNAUTHENTICATED" },
    );
  }

  return {
    origin,
    projectId,
    databaseId,
    databaseName: `projects/${projectId}/databases/${databaseId}`,
    fetchFn: options.fetch ?? globalThis.fetch,
    getToken,
  };
}

function buildCollectionContext(endpoint, collectionPath) {
  const cleanCol = cleanCollectionPath(collectionPath);
  const segments = cleanCol.split("/");
  const collectionId = segments[segments.length - 1];
  const parentSegments = segments.slice(0, -1);
  const documentsRoot = `${endpoint.databaseName}/documents`;
  const parent =
    parentSegments.length > 0 ? `${documentsRoot}/${parentSegments.join("/")}` : documentsRoot;
  return { cleanCol, collectionId, parent, documentsRoot };
}

function encodeValue(val, fieldPath, transforms) {
  if (val === null) return { nullValue: null };
  if (typeof val === "boolean") return { booleanValue: val };
  if (typeof val === "number") {
    if (!Number.isFinite(val)) {
      throw new Error(`Unsupported non-finite number at ${fieldPath}`);
    }
    return Number.isInteger(val) ? { integerValue: String(val) } : { doubleValue: val };
  }
  if (typeof val === "string") return { stringValue: val };
  if (val instanceof Date) return { timestampValue: val.toISOString() };
  if (val instanceof Uint8Array) {
    return { bytesValue: Buffer.from(val).toString("base64") };
  }
  if (Array.isArray(val)) {
    const values = [];
    for (const item of val) {
      if (item === undefined) continue;
      values.push(encodeValue(item, fieldPath, transforms));
    }
    return { arrayValue: { values } };
  }
  if (typeof val === "object") {
    return { mapValue: { fields: encodeFields(val, fieldPath, transforms) } };
  }
  throw new Error(`Unsupported Firestore value at ${fieldPath}: ${typeof val}`);
}

function encodeFields(obj, prefix = "", transforms = []) {
  const fields = {};
  for (const [key, val] of Object.entries(obj)) {
    if (val === undefined) continue;
    const fieldPath = prefix ? `${prefix}.${key}` : key;
    fields[key] = encodeValue(val, fieldPath, transforms);
  }
  return fields;
}

function decodeValue(val) {
  if (!val || typeof val !== "object") return undefined;
  if ("nullValue" in val) return null;
  if ("booleanValue" in val) return Boolean(val.booleanValue);
  if ("integerValue" in val) return Number(val.integerValue);
  if ("doubleValue" in val) return Number(val.doubleValue);
  if ("stringValue" in val) return String(val.stringValue);
  if ("timestampValue" in val) return String(val.timestampValue);
  if ("bytesValue" in val) return new Uint8Array(Buffer.from(val.bytesValue, "base64"));
  if ("referenceValue" in val) return String(val.referenceValue);
  if ("geoPointValue" in val) return val.geoPointValue;
  if ("arrayValue" in val) {
    return (val.arrayValue?.values ?? []).map((item) => decodeValue(item));
  }
  if ("mapValue" in val) {
    return decodeFields(val.mapValue?.fields ?? {});
  }
  return undefined;
}

function decodeFields(fields) {
  const out = {};
  for (const [key, val] of Object.entries(fields ?? {})) {
    out[key] = decodeValue(val);
  }
  return out;
}

function extractDocId(name) {
  if (typeof name !== "string") return "";
  const idx = name.lastIndexOf("/");
  return idx >= 0 ? name.slice(idx + 1) : name;
}

function extractRelativePath(name, documentsRoot) {
  const prefix = `${documentsRoot}/`;
  return typeof name === "string" && name.startsWith(prefix) ? name.slice(prefix.length) : name;
}

function toTimestampMillis(value) {
  if (value == null) return undefined;
  if (value instanceof Date) {
    const ms = value.getTime();
    return Number.isFinite(ms) ? ms : undefined;
  }
  if (typeof value === "number") {
    return Number.isFinite(value) ? value : undefined;
  }
  if (typeof value === "string") {
    const ms = Date.parse(value);
    return Number.isFinite(ms) ? ms : undefined;
  }
  if (typeof value === "object") {
    if (typeof value.seconds === "number" || typeof value.seconds === "string") {
      const secs = Number(value.seconds);
      const nanos = typeof value.nanos === "number" ? value.nanos : Number(value.nanoseconds ?? 0);
      if (Number.isFinite(secs)) {
        return secs * 1000 + Math.floor((Number.isFinite(nanos) ? nanos : 0) / 1_000_000);
      }
    }
  }
  return undefined;
}

function parseTimestampNanos(iso) {
  if (typeof iso !== "string" || !iso) return undefined;
  const ms = Date.parse(iso);
  if (!Number.isFinite(ms)) return undefined;
  const fracMatch = iso.match(/\.(\d+)(?:Z|[+-]\d\d:\d\d)$/i);
  let subMsNanos = 0n;
  if (fracMatch) {
    const padded = fracMatch[1].slice(0, 9).padEnd(9, "0");
    subMsNanos = BigInt(padded.slice(3));
  }
  return BigInt(ms) * 1_000_000n + subMsNanos;
}

function maxIsoTimestamp(a, b) {
  if (!a) return b;
  if (!b) return a;
  const na = parseTimestampNanos(a);
  const nb = parseTimestampNanos(b);
  if (na === undefined) return b;
  if (nb === undefined) return a;
  return na >= nb ? a : b;
}

function extractErrorCode(status, body) {
  if (body && typeof body === "object" && body.error && typeof body.error === "object") {
    if (typeof body.error.status === "string") return body.error.status;
    if (typeof body.error.message === "string") return body.error.message;
  }
  if (status === 400) return "INVALID_ARGUMENT";
  if (status === 401) return "UNAUTHENTICATED";
  if (status === 403) return "PERMISSION_DENIED";
  if (status === 404) return "NOT_FOUND";
  if (status === 409) return "ABORTED";
  if (status === 429) return "RESOURCE_EXHAUSTED";
  if (status >= 500) return "UNAVAILABLE";
  return `HTTP_${status}`;
}

async function parseErrorResponse(res, contextMsg) {
  const text = await res.text().catch(() => "");
  let body = text;
  try {
    body = JSON.parse(text);
  } catch {
    // keep raw text
  }
  const code = extractErrorCode(res.status, body);
  const detail =
    body && typeof body === "object" && body.error?.message
      ? `${body.error.message} (${res.status} ${code})`
      : `HTTP ${res.status} (${code})`;
  return new CollabCliError(`${contextMsg}: ${detail}`, {
    status: res.status,
    code,
    body,
  });
}

function isRetriableError(err) {
  if (!err || typeof err !== "object") return true;
  if (err.name === "AbortError") return false;
  if (typeof err.code === "string" && NON_RETRIABLE_CODES.has(err.code)) {
    return false;
  }
  if (typeof err.status === "number") {
    if (err.status === 401 || err.status === 408 || err.status === 429 || err.status >= 500) {
      return true;
    }
    if (err.status >= 400 && err.status < 500) {
      return false;
    }
  }
  return true;
}

function abortError(reason) {
  if (reason instanceof Error) return reason;
  const err = new Error(typeof reason === "string" ? reason : "The operation was aborted");
  err.name = "AbortError";
  return err;
}

/** Waits `ms` on the given clock (crux#594), or the global one, rejecting once `signal` aborts. */
async function sleepAbortable(
  ms,
  signal,
  setTimerFn = globalThis.setTimeout,
  clearTimerFn = globalThis.clearTimeout,
) {
  if (signal?.aborted) {
    throw abortError(signal.reason);
  }
  if (ms <= 0) return;
  await new Promise((resolve, reject) => {
    const onAbort = () => {
      clearTimerFn(timer);
      reject(abortError(signal.reason));
    };
    const timer = setTimerFn(() => {
      signal?.removeEventListener("abort", onAbort);
      resolve();
    }, ms);
    signal?.addEventListener("abort", onAbort, { once: true });
  });
}
async function firestoreGetDoc(endpoint, docPath) {
  const url = `${endpoint.origin}/v1/${endpoint.databaseName}/documents/${pctEncodePath(docPath)}`;
  const token = await endpoint.getToken();
  const res = await endpoint.fetchFn(url, {
    method: "GET",
    headers: { Authorization: `Bearer ${token}` },
  });
  if (res.status === 404) return undefined;
  if (!res.ok) {
    throw await parseErrorResponse(res, `Firestore GET ${docPath} failed`);
  }
  const raw = await res.json();
  return {
    name: raw.name,
    id: extractDocId(raw.name),
    path: docPath,
    fields: decodeFields(raw.fields ?? {}),
    createTime: raw.createTime,
    updateTime: raw.updateTime,
  };
}

async function firestoreCommit(endpoint, writes, transaction) {
  if (writes.length === 0 && !transaction) return { writeResults: [] };
  const url = `${endpoint.origin}/v1/${endpoint.databaseName}/documents:commit`;
  const token = await endpoint.getToken();
  const res = await endpoint.fetchFn(url, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      Authorization: `Bearer ${token}`,
    },
    body: JSON.stringify({ writes, transaction }),
  });
  if (!res.ok) {
    throw await parseErrorResponse(res, "Firestore commit failed");
  }
  return res.json();
}

export {
  MAX_BATCH_WRITES,
  GRPC_CODE_NAMES,
  cleanCollectionPath,
  isValidDocId,
  cleanDocId,
  pctEncodePath,
  resolveEndpoint,
  buildCollectionContext,
  encodeFields,
  decodeFields,
  extractDocId,
  extractRelativePath,
  toTimestampMillis,
  parseTimestampNanos,
  maxIsoTimestamp,
  parseErrorResponse,
  isRetriableError,
  abortError,
  sleepAbortable,
  firestoreGetDoc,
  firestoreCommit,
};
