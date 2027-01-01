// arch: none — Node Security Rules test harness backed by firestore-emulator.
// Zero-Java Node rules-test harness backed by crux's single-binary `firestore-emulator`
// (Firestore, Cloud Storage, cross-service `storage.rules`, and unsigned Google/custom test JWTs).

import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";

export const SERVER_TIMESTAMP = Symbol("crux.store.SERVER_TIMESTAMP");

export class RulesTestError extends Error {
  /** @param {string} message @param {{ status?: number; code?: string; body?: unknown }} [details] */
  constructor(message, details = {}) {
    super(message);
    this.name = "RulesTestError";
    this.status = details.status;
    this.code = details.code;
    this.body = details.body;
  }
}

function base64Url(input) {
  const buf = typeof input === "string" ? Buffer.from(input, "utf8") : Buffer.from(input);
  return buf.toString("base64").replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
}

/** Mints an unsigned JWT (`alg: "none"`) accepted by `firestore-emulator`. */
export function mintUnsignedJwt(payload) {
  const header = base64Url(JSON.stringify({ alg: "none", typ: "JWT" }));
  const claims = base64Url(JSON.stringify(payload));
  return `${header}.${claims}.`;
}

/** Mints an unsigned Google sign-in test JWT matching Firebase Auth token claims. */
export function mintGoogleJwt(uid, options = {}) {
  const projectId = options.projectId ?? "demo-project";
  const now = options.nowSecs ?? Math.floor(Date.now() / 1000);
  const email = options.email;
  const emailVerified = options.emailVerified ?? (email !== undefined);
  const identities = { "google.com": [uid] };
  if (email !== undefined) {
    identities.email = [email];
  }
  return mintUnsignedJwt({
    iss: `https://securetoken.google.com/${projectId}`,
    aud: projectId,
    auth_time: now,
    user_id: uid,
    sub: uid,
    iat: now,
    exp: now + 3600,
    ...(email !== undefined ? { email, email_verified: emailVerified } : {}),
    ...(options.name !== undefined ? { name: options.name } : {}),
    ...(options.claims ?? {}),
    firebase: {
      identities,
      sign_in_provider: "google.com",
    },
  });
}

/** Mints an unsigned custom-auth test JWT with optional custom claims. */
export function mintCustomJwt(uid, claims = {}, options = {}) {
  const projectId = options.projectId ?? "demo-project";
  const now = options.nowSecs ?? Math.floor(Date.now() / 1000);
  return mintUnsignedJwt({
    iss: `https://securetoken.google.com/${projectId}`,
    aud: projectId,
    auth_time: now,
    user_id: uid,
    sub: uid,
    iat: now,
    exp: now + 3600,
    ...claims,
    firebase: {
      identities: {},
      sign_in_provider: "custom",
    },
  });
}

/** Resolves the `firestore-emulator` binary from explicit path, `FIRESTORE_EMULATOR_BIN`, `PATH`, or `~/.local/bin`. */
export function findEmulatorBin(explicitBin) {
  if (explicitBin) {
    if (!existsSync(explicitBin)) {
      throw new Error(`firestore-emulator binary not found at ${explicitBin}`);
    }
    return explicitBin;
  }
  const fromEnv = process.env.FIRESTORE_EMULATOR_BIN;
  if (fromEnv) {
    if (!existsSync(fromEnv)) {
      throw new Error(`FIRESTORE_EMULATOR_BIN does not exist: ${fromEnv}`);
    }
    return fromEnv;
  }
  const which = spawnSync("which", ["firestore-emulator"], { encoding: "utf8" });
  if (which.status === 0) {
    const resolved = which.stdout.trim().split("\n")[0];
    if (resolved) return resolved;
  }
  const localBin = join(homedir(), ".local/bin/firestore-emulator");
  if (existsSync(localBin)) {
    return localBin;
  }
  throw new Error(
    "Could not find firestore-emulator binary (set FIRESTORE_EMULATOR_BIN or install firestore-emulator on PATH)",
  );
}

function encodeValue(val, fieldPath, transforms) {
  if (val === SERVER_TIMESTAMP) {
    transforms.push({ fieldPath, setToServerValue: "REQUEST_TIME" });
    return undefined;
  }
  if (val === null) return { nullValue: null };
  if (typeof val === "boolean") return { booleanValue: val };
  if (typeof val === "number") {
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
      if (item === SERVER_TIMESTAMP) {
        throw new Error(`SERVER_TIMESTAMP is not allowed inside arrays (${fieldPath})`);
      }
      const encoded = encodeValue(item, fieldPath, transforms);
      if (encoded !== undefined) values.push(encoded);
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
    const encoded = encodeValue(val, fieldPath, transforms);
    if (encoded !== undefined) {
      fields[key] = encoded;
    }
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
  if ("timestampValue" in val) return new Date(val.timestampValue);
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

function cleanDocPath(path) {
  const trimmed = path.replace(/^\/+|\/+$/g, "");
  const parts = trimmed.split("/").filter(Boolean);
  if (parts.length < 2 || parts.length % 2 !== 0) {
    throw new Error(`Invalid Firestore document path ${JSON.stringify(path)}`);
  }
  return parts.join("/");
}

function cleanCollectionPath(path) {
  const trimmed = path.replace(/^\/+|\/+$/g, "");
  const parts = trimmed.split("/").filter(Boolean);
  if (parts.length < 1 || parts.length % 2 !== 1) {
    throw new Error(`Invalid Firestore collection path ${JSON.stringify(path)}`);
  }
  return parts.join("/");
}

function cleanStoragePath(path) {
  const trimmed = path.replace(/^\/+|\/+$/g, "");
  if (!trimmed) {
    throw new Error("Storage object path cannot be empty");
  }
  return trimmed;
}

function extractErrorCode(status, body) {
  if (body && typeof body === "object") {
    const err = body.error;
    if (err && typeof err === "object") {
      if (typeof err.status === "string") return err.status;
      if (typeof err.message === "string") return err.message;
    }
  }
  if (status === 403) return "PERMISSION_DENIED";
  if (status === 404) return "NOT_FOUND";
  if (status === 401) return "UNAUTHENTICATED";
  return `HTTP_${status}`;
}

async function parseErrorResponse(res, fallbackMessage) {
  const text = await res.text();
  let body = text;
  try {
    body = JSON.parse(text);
  } catch {
    // keep raw text
  }
  const code = extractErrorCode(res.status, body);
  const msg =
    body && typeof body === "object" && body.error?.message
      ? `${fallbackMessage}: ${body.error.message} (${res.status} ${code})`
      : `${fallbackMessage}: HTTP ${res.status}`;
  return new RulesTestError(msg, { status: res.status, code, body });
}

function isPermissionDeniedError(err) {
  if (!err || typeof err !== "object") return false;
  const status = err.status;
  if (status === 403 || status === 401) return true;
  const code = typeof err.code === "string" ? err.code.toLowerCase() : "";
  if (
    code === "permission_denied" ||
    code === "permission-denied" ||
    code === "unauthenticated" ||
    code === "storage/unauthorized" ||
    code === "storage/unauthenticated"
  ) {
    return true;
  }
  const msg = typeof err.message === "string" ? err.message.toLowerCase() : "";
  return msg.includes("permission_denied") || msg.includes("permission denied");
}

/** Asserts that an operation allowed by rules resolves cleanly. */
export async function assertSucceeds(promise, message) {
  try {
    return await promise;
  } catch (err) {
    const prefix = message ? `${message}: ` : "";
    throw new assert.AssertionError({
      message: `${prefix}Expected operation to succeed, but it failed: ${err instanceof Error ? err.message : String(err)}`,
      actual: err,
      expected: "resolved promise",
      operator: "assertSucceeds",
    });
  }
}

/** Asserts that an operation denied by rules rejects with permission denial (or `expected` status/code/pattern). */
export async function assertFails(promise, expected, message) {
  let result;
  try {
    result = await promise;
  } catch (err) {
    if (expected === undefined) {
      if (!isPermissionDeniedError(err)) {
        const prefix = message ? `${message}: ` : "";
        throw new assert.AssertionError({
          message: `${prefix}Expected permission denial, but failed with unexpected error: ${err instanceof Error ? err.message : String(err)}`,
          actual: err,
          expected: "PERMISSION_DENIED (403)",
          operator: "assertFails",
        });
      }
      return err instanceof Error ? err : new Error(String(err));
    }
    if (typeof expected === "string") {
      const code = err?.code ?? "";
      const msg = err?.message ?? "";
      if (code !== expected && !msg.includes(expected)) {
        throw new assert.AssertionError({
          message: `${message ? `${message}: ` : ""}Expected error matching ${JSON.stringify(expected)}, got ${code || msg}`,
          actual: err,
          expected,
          operator: "assertFails",
        });
      }
      return err instanceof Error ? err : new Error(String(err));
    }
    if (expected instanceof RegExp) {
      const text = `${err?.code ?? ""} ${err?.message ?? ""}`;
      if (!expected.test(text)) {
        throw new assert.AssertionError({
          message: `${message ? `${message}: ` : ""}Expected error matching ${expected}, got ${text}`,
          actual: err,
          expected: String(expected),
          operator: "assertFails",
        });
      }
      return err instanceof Error ? err : new Error(String(err));
    }
    if (typeof expected === "object" && expected !== null) {
      if (expected.status !== undefined && err?.status !== expected.status) {
        throw new assert.AssertionError({
          message: `${message ? `${message}: ` : ""}Expected status ${expected.status}, got ${err?.status}`,
          actual: err?.status,
          expected: expected.status,
          operator: "assertFails",
        });
      }
      if (expected.code !== undefined && err?.code !== expected.code) {
        throw new assert.AssertionError({
          message: `${message ? `${message}: ` : ""}Expected code ${expected.code}, got ${err?.code}`,
          actual: err?.code,
          expected: expected.code,
          operator: "assertFails",
        });
      }
      return err instanceof Error ? err : new Error(String(err));
    }
    return err instanceof Error ? err : new Error(String(err));
  }

  throw new assert.AssertionError({
    message: `${message ? `${message}: ` : ""}Expected operation to be denied, but it succeeded`,
    actual: result,
    expected: "rejected promise",
    operator: "assertFails",
  });
}

function createContext({ host, projectId, bucket, uid, token, authScheme = "Bearer", request = fetch }) {
  const dbBase = `projects/${projectId}/databases/(default)/documents`;
  const authHeaders = () => (token ? { Authorization: `${authScheme} ${token}` } : {});

  async function commitWrite(write) {
    const res = await request(
      `http://${host}/v1/${dbBase}:commit`,
      {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          ...authHeaders(),
        },
        body: JSON.stringify({ writes: [write] }),
      },
      "Firestore commit",
    );
    if (!res.ok) {
      throw await parseErrorResponse(res, "Firestore commit failed");
    }
    return res.json();
  }

  function buildWrite(path, data, mode) {
    const clean = cleanDocPath(path);
    const transforms = [];
    const fields = encodeFields(data, "", transforms);
    const write = {
      update: {
        name: `${dbBase}/${clean}`,
        fields,
      },
    };
    if (transforms.length > 0) {
      write.updateTransforms = transforms;
    }
    if (mode === "create") {
      write.currentDocument = { exists: false };
    } else if (mode === "update") {
      const fieldPaths = Object.keys(data).filter((k) => data[k] !== undefined);
      write.updateMask = { fieldPaths };
      write.currentDocument = { exists: true };
    }
    return write;
  }

  function decodeDocument(doc) {
    const prefix = `${dbBase}/`;
    const docPath = doc.name.startsWith(prefix) ? doc.name.slice(prefix.length) : doc.name;
    const id = docPath.split("/").pop();
    return {
      id,
      path: docPath,
      data: decodeFields(doc.fields ?? {}),
    };
  }

  return {
    uid,
    token,

    async getDoc(path) {
      const clean = cleanDocPath(path);
      const res = await request(
        `http://${host}/v1/${dbBase}/${clean}`,
        { headers: authHeaders() },
        `Firestore getDoc(${clean})`,
      );
      if (res.status === 404) return undefined;
      if (!res.ok) {
        throw await parseErrorResponse(res, `Firestore getDoc(${clean}) failed`);
      }
      const doc = await res.json();
      return decodeFields(doc.fields ?? {});
    },

    async createDoc(path, data) {
      await commitWrite(buildWrite(path, data, "create"));
    },

    async setDoc(path, data) {
      await commitWrite(buildWrite(path, data, "set"));
    },

    async updateDoc(path, data) {
      await commitWrite(buildWrite(path, data, "update"));
    },

    async deleteDoc(path) {
      const clean = cleanDocPath(path);
      await commitWrite({ delete: `${dbBase}/${clean}` });
    },

    async listDocs(collectionPath) {
      const clean = cleanCollectionPath(collectionPath);
      const res = await request(
        `http://${host}/v1/${dbBase}/${clean}`,
        { headers: authHeaders() },
        `Firestore listDocs(${clean})`,
      );
      if (!res.ok) {
        throw await parseErrorResponse(res, `Firestore listDocs(${clean}) failed`);
      }
      const body = await res.json();
      return (body.documents ?? []).map(decodeDocument);
    },

    async runQuery(structuredQuery, options = {}) {
      if (!structuredQuery || typeof structuredQuery !== "object" || Array.isArray(structuredQuery)) {
        throw new Error("Firestore runQuery requires a structuredQuery object");
      }
      const parentSuffix = options.parent ? `/${cleanDocPath(options.parent)}` : "";
      const collectionLabel = Array.isArray(structuredQuery.from)
        ? structuredQuery.from.map((entry) => entry?.collectionId).filter(Boolean).join(",")
        : "";
      const opLabel = `Firestore runQuery(${collectionLabel || "query"})`;
      const res = await request(
        `http://${host}/v1/${dbBase}${parentSuffix}:runQuery`,
        {
          method: "POST",
          headers: {
            "Content-Type": "application/json",
            ...authHeaders(),
          },
          body: JSON.stringify({ structuredQuery }),
        },
        opLabel,
      );
      if (!res.ok) {
        throw await parseErrorResponse(res, `${opLabel} failed`);
      }
      const rows = await res.json();
      if (!Array.isArray(rows)) {
        return [];
      }
      const docs = [];
      for (const row of rows) {
        if (row && typeof row === "object" && row.document) {
          docs.push(decodeDocument(row.document));
        }
      }
      return docs;
    },

    async upload(path, data, options = {}) {
      const clean = cleanStoragePath(path);
      const bytes =
        typeof data === "string"
          ? new TextEncoder().encode(data)
          : data instanceof Uint8Array
            ? data
            : new Uint8Array(data);
      const contentType = options.contentType ?? "application/octet-stream";
      if (options.metadata && Object.keys(options.metadata).length > 0) {
        const boundary = `crux-${Date.now()}-${Math.random().toString(16).slice(2)}`;
        const metaPart = JSON.stringify({
          name: clean,
          contentType,
          metadata: options.metadata,
        });
        const head = new TextEncoder().encode(
          `--${boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n${metaPart}\r\n--${boundary}\r\nContent-Type: ${contentType}\r\n\r\n`,
        );
        const tail = new TextEncoder().encode(`\r\n--${boundary}--\r\n`);
        const body = new Uint8Array(head.length + bytes.length + tail.length);
        body.set(head, 0);
        body.set(bytes, head.length);
        body.set(tail, head.length + bytes.length);
        const res = await request(
          `http://${host}/v0/b/${encodeURIComponent(bucket)}/o?uploadType=multipart&name=${encodeURIComponent(clean)}`,
          {
            method: "POST",
            headers: {
              "Content-Type": `multipart/related; boundary=${boundary}`,
              ...authHeaders(),
            },
            body,
          },
          `Storage upload(${clean})`,
        );
        if (!res.ok) {
          throw await parseErrorResponse(res, `Storage upload(${clean}) failed`);
        }
        return res.json();
      }
      const res = await request(
        `http://${host}/v0/b/${encodeURIComponent(bucket)}/o?name=${encodeURIComponent(clean)}`,
        {
          method: "POST",
          headers: {
            "Content-Type": contentType,
            ...authHeaders(),
          },
          body: bytes,
        },
        `Storage upload(${clean})`,
      );
      if (!res.ok) {
        throw await parseErrorResponse(res, `Storage upload(${clean}) failed`);
      }
      return res.json();
    },

    async download(path, options = {}) {
      const clean = cleanStoragePath(path);
      const query = options.token === undefined ? "" : `&token=${encodeURIComponent(options.token)}`;
      const res = await request(
        `http://${host}/v0/b/${encodeURIComponent(bucket)}/o/${encodeURIComponent(clean)}?alt=media${query}`,
        { headers: authHeaders() },
        `Storage download(${clean})`,
      );
      if (!res.ok) {
        throw await parseErrorResponse(res, `Storage download(${clean}) failed`);
      }
      return new Uint8Array(await res.arrayBuffer());
    },

    async downloadText(path) {
      const bytes = await this.download(path);
      return new TextDecoder().decode(bytes);
    },

    async getMetadata(path) {
      const clean = cleanStoragePath(path);
      const res = await request(
        `http://${host}/v0/b/${encodeURIComponent(bucket)}/o/${encodeURIComponent(clean)}`,
        { headers: authHeaders() },
        `Storage getMetadata(${clean})`,
      );
      if (!res.ok) {
        throw await parseErrorResponse(res, `Storage getMetadata(${clean}) failed`);
      }
      return res.json();
    },

    /** Removes every download token, by the request the Rust store's `Storage::remove_download_tokens` makes. */
    async removeDownloadTokens(path) {
      const clean = cleanStoragePath(path);
      const res = await request(
        `http://${host}/storage/v1/b/${encodeURIComponent(bucket)}/o/${encodeURIComponent(clean)}`,
        {
          method: "PATCH",
          headers: { "Content-Type": "application/json", ...authHeaders() },
          body: JSON.stringify({ metadata: { firebaseStorageDownloadTokens: null } }),
        },
        `Storage removeDownloadTokens(${clean})`,
      );
      if (!res.ok) {
        throw await parseErrorResponse(res, `Storage removeDownloadTokens(${clean}) failed`);
      }
    },

    async listStorage(prefix = "") {
      const q = prefix ? `?prefix=${encodeURIComponent(prefix)}` : "";
      const res = await request(
        `http://${host}/v0/b/${encodeURIComponent(bucket)}/o${q}`,
        { headers: authHeaders() },
        `Storage listStorage(${prefix})`,
      );
      if (!res.ok) {
        throw await parseErrorResponse(res, `Storage listStorage(${prefix}) failed`);
      }
      return res.json();
    },

    async deleteStorage(path) {
      const clean = cleanStoragePath(path);
      const res = await request(
        `http://${host}/v0/b/${encodeURIComponent(bucket)}/o/${encodeURIComponent(clean)}`,
        {
          method: "DELETE",
          headers: authHeaders(),
        },
        `Storage deleteStorage(${clean})`,
      );
      if (!res.ok) {
        throw await parseErrorResponse(res, `Storage deleteStorage(${clean}) failed`);
      }
    },
  };
}

/**
 * Starts (or connects to) `firestore-emulator`, loads `firestore.rules` and `storage.rules`,
 * and returns a test environment with JWT helpers, typed Firestore/Storage contexts, and state reset.
 */
export async function createRulesTestEnv(options = {}) {
  const projectId = options.projectId ?? "demo-project";
  const bucket = options.bucket ?? `${projectId}.appspot.com`;
  const requestTimeoutMs = options.requestTimeoutMs ?? 30_000;

  let host = options.host ?? (options.forceSpawn ? undefined : process.env.FIRESTORE_EMULATOR_HOST);
  let child;
  let closing = false;
  let exitGuard;
  let exitedError;

  if (!host) {
    const bin = findEmulatorBin(options.bin);
    const args = ["--host", "127.0.0.1", "--port", "0"];
    if (options.firestoreRulesPath) {
      args.push("--rules", options.firestoreRulesPath);
    }
    if (options.storageRulesPath) {
      args.push("--storage-rules", options.storageRulesPath);
    }
    child = spawn(bin, args, { stdio: ["ignore", "pipe", "pipe"] });
    let stderr = "";
    child.stderr?.on("data", (chunk) => {
      stderr += String(chunk);
      if (stderr.length > 16_384) {
        stderr = stderr.slice(-16_384);
      }
    });
    exitGuard = () => {
      if (child && !child.killed) child.kill("SIGKILL");
    };
    process.once("exit", exitGuard);

    let settledStartup = false;
    let rejectStartup;
    let cleanupStartup = () => {};
    child.once("exit", (code, signal) => {
      if (closing) return;
      const detail = stderr.trim();
      const err = new Error(
        `firestore-emulator exited prematurely (code=${code}, signal=${signal})${detail ? `: ${detail}` : ""}`,
      );
      exitedError = err;
      if (!settledStartup) {
        settledStartup = true;
        cleanupStartup();
        rejectStartup?.(err);
      }
    });

    host = await new Promise((resolve, reject) => {
      rejectStartup = reject;
      const timeoutMs = options.startupTimeoutMs ?? 30_000;
      const rl = createInterface({ input: child.stdout });
      const timer = setTimeout(() => {
        if (settledStartup) return;
        settledStartup = true;
        cleanupStartup();
        child?.kill("SIGKILL");
        reject(new Error(`firestore-emulator did not print API endpoint within ${timeoutMs}ms: ${stderr}`));
      }, timeoutMs);
      cleanupStartup = () => {
        clearTimeout(timer);
        rl.close();
      };
      rl.on("line", (line) => {
        const match = line.match(/^API endpoint: http:\/\/([^/\s]+)/);
        if (match && !settledStartup) {
          settledStartup = true;
          cleanupStartup();
          child.stdout?.resume();
          resolve(match[1]);
        }
      });
    });
  }

  async function emulatorFetch(url, init = {}, operation = "Emulator request") {
    if (exitedError) {
      throw new RulesTestError(`${operation} failed: ${exitedError.message}`, {
        code: "emulator-exited",
      });
    }
    const timeoutSignal = AbortSignal.timeout(requestTimeoutMs);
    const signal = init.signal
      ? AbortSignal.any([init.signal, timeoutSignal])
      : timeoutSignal;
    try {
      return await fetch(url, { ...init, signal });
    } catch (err) {
      if (exitedError) {
        throw new RulesTestError(`${operation} failed: ${exitedError.message}`, {
          code: "emulator-exited",
        });
      }
      const timedOut =
        err instanceof Error && (err.name === "TimeoutError" || err.name === "AbortError");
      const reason = timedOut
        ? `timed out after ${requestTimeoutMs}ms`
        : err instanceof Error
          ? err.message
          : String(err);
      throw new RulesTestError(`${operation} failed (${reason})`, {
        code: timedOut ? "timeout" : "network-error",
      });
    }
  }

  async function putRules(endpoint, name, content, resource) {
    const file = resource === undefined ? { name, content } : { name, resource, content };
    const res = await emulatorFetch(
      `http://${host}${endpoint}`,
      {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ rules: { files: [file] } }),
      },
      `Load ${name}`,
    );
    if (!res.ok) {
      throw await parseErrorResponse(res, `Failed to load ${name}`);
    }
  }

  async function loadFirestoreRules(content) {
    await putRules(`/emulator/v1/projects/${projectId}:securityRules`, "firestore.rules", content);
  }

  // Binds the rules to the project and to its bucket by resource, so a custom bucket name (one the
  // emulator cannot map back to projectId) is judged by them too, with cross-service
  // firestore.get()/exists() reading projectId, ahead of any --storage-rules default (crux#584).
  async function loadStorageRules(content) {
    await putRules(`/emulator/v1/projects/${projectId}:storageRules`, "storage.rules", content);
    await putRules(
      "/internal/setRules",
      "storage.rules",
      content,
      `projects/${projectId}/buckets/${bucket}`,
    );
  }

  async function close() {
    closing = true;
    if (exitGuard) {
      process.removeListener("exit", exitGuard);
      exitGuard = undefined;
    }
    if (child) {
      const proc = child;
      child = undefined;
      await new Promise((resolve) => {
        if (proc.exitCode !== null || proc.signalCode !== null) {
          resolve();
          return;
        }
        proc.once("exit", () => resolve());
        proc.kill("SIGTERM");
        setTimeout(() => {
          if (proc.exitCode === null && proc.signalCode === null) {
            proc.kill("SIGKILL");
          }
        }, 2000).unref();
      });
    }
  }

  // The caller has no env to close until this function returns, and a running emulator keeps its process from ending.
  try {
    const firestoreRules =
      options.firestoreRules ??
      (options.firestoreRulesPath ? readFileSync(options.firestoreRulesPath, "utf8") : undefined);
    if (firestoreRules !== undefined) {
      await loadFirestoreRules(firestoreRules);
    }

    const storageRules =
      options.storageRules ??
      (options.storageRulesPath ? readFileSync(options.storageRulesPath, "utf8") : undefined);
    if (storageRules !== undefined) {
      await loadStorageRules(storageRules);
    }
  } catch (err) {
    await close();
    throw err;
  }

  async function clearFirestore() {
    const res = await emulatorFetch(
      `http://${host}/emulator/v1/projects/${projectId}/databases/(default)/documents`,
      { method: "DELETE" },
      "Clear Firestore emulator",
    );
    if (!res.ok) {
      throw await parseErrorResponse(res, "Failed to clear Firestore emulator");
    }
  }

  async function clearStorage() {
    const res = await emulatorFetch(
      `http://${host}/emulator/v1/projects/${projectId}:resetStorage?bucket=${encodeURIComponent(bucket)}`,
      { method: "POST" },
      "Clear Storage emulator",
    );
    if (!res.ok) {
      throw await parseErrorResponse(res, "Failed to clear Storage emulator");
    }
  }

  async function clearAuth() {
    const res = await emulatorFetch(
      `http://${host}/emulator/v1/projects/${projectId}/accounts`,
      { method: "DELETE" },
      "Clear Auth emulator",
    );
    if (!res.ok) {
      throw await parseErrorResponse(res, "Failed to clear Auth emulator");
    }
  }

  async function clear() {
    await Promise.all([clearFirestore(), clearStorage(), clearAuth()]);
  }

  const ownerCtx = createContext({
    host,
    projectId,
    bucket,
    uid: undefined,
    token: "owner",
    authScheme: "Bearer",
    request: emulatorFetch,
  });

  return {
    host,
    firestoreHost: host,
    storageHost: host,
    authHost: host,
    projectId,
    bucket,

    clientConfig(overrides = {}) {
      return {
        projectId,
        apiKey: "fake-api-key",
        storageBucket: bucket,
        emulators: {
          firestore: host,
          storage: host,
          auth: host,
        },
        ...overrides,
      };
    },

    loadFirestoreRules,
    loadStorageRules,
    clear,
    clearFirestore,
    clearStorage,
    clearAuth,

    unauthenticated() {
      return createContext({ host, projectId, bucket, uid: undefined, token: undefined, request: emulatorFetch });
    },

    google(uid, opts = {}) {
      const token = mintGoogleJwt(uid, { projectId, ...opts });
      return createContext({ host, projectId, bucket, uid, token, request: emulatorFetch });
    },

    custom(uid, claims = {}, opts = {}) {
      const token = mintCustomJwt(uid, claims, { projectId, ...opts });
      return createContext({ host, projectId, bucket, uid, token, request: emulatorFetch });
    },

    authenticated(token, uid) {
      return createContext({ host, projectId, bucket, uid, token, request: emulatorFetch });
    },

    owner() {
      return ownerCtx;
    },

    async withSecurityRulesDisabled(fn) {
      return fn(ownerCtx);
    },

    close,
  };
}
