// arch: client
// Upload-first content-addressed Cloud Storage helpers and reactive media URL signal with expiry refresh.

import { Signal } from "@lit-labs/signals";
import {
  type FirebaseStorage,
  getBlob,
  getDownloadURL,
  getMetadata,
  ref,
  uploadBytesResumable,
} from "firebase/storage";

export const DEFAULT_HASH_CHUNK_BYTES = 4 * 1024 * 1024;

export interface ContentAddressedAsset {
  path: string;
  sha256: string;
  contentType: string;
  size: number;
}

export interface UploadProgress {
  bytesTransferred: number;
  totalBytes: number;
}

export interface UploadContentAddressedOptions {
  contentType?: string;
  customMetadata?: Record<string, string>;
  onProgress?: (progress: UploadProgress) => void;
  /** Caller-verified existence check for `allow read: if false` buckets; must verify content integrity. */
  exists?: (path: string, size: number, sha256: string) => Promise<boolean>;
  chunkSize?: number;
}

export interface MediaAssetRef {
  path: string;
  bucket?: string;
  public?: boolean;
}

export type MediaAssetInput = string | MediaAssetRef | null | undefined;

export type MediaUrlResolution =
  | string
  | {
      url: string;
      expiresAt?: string | number | Date;
    };

export type MediaUrlResolver<TAsset> = (
  asset: NonNullable<TAsset>,
  context: { signal: AbortSignal },
) => Promise<MediaUrlResolution> | MediaUrlResolution;

export type MediaUrlState =
  | { status: "idle"; url: undefined; expiresAt: undefined; error: undefined }
  | { status: "loading"; url: string | undefined; expiresAt: number | undefined; error: undefined }
  | { status: "ready"; url: string; expiresAt: number | undefined; error: undefined }
  | { status: "error"; url: string | undefined; expiresAt: number | undefined; error: Error };

export type MediaUrlSignal = Signal.Computed<MediaUrlState> & {
  dispose(): void;
  readonly disposed: boolean;
};

export interface MediaUrlSignalOptions {
  refreshBeforeMs?: number;
  now?: () => number;
  setTimeout?: typeof globalThis.setTimeout;
  clearTimeout?: typeof globalThis.clearTimeout;
}

export interface SignedUrlResolverOptions {
  fetch?: typeof globalThis.fetch;
  getIdToken?: () => Promise<string | null | undefined>;
  headers?: Record<string, string>;
}

const SHA256_K = new Uint32Array([
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
  0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
  0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
  0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
  0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
  0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
  0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
  0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
]);

/** Incremental FIPS 180-4 SHA-256 hasher for O(1)-memory chunked Blob/File hashing. */
class IncrementalSha256 {
  private readonly state = new Uint32Array([
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
  ]);
  private readonly block = new Uint8Array(64);
  private readonly w = new Uint32Array(64);
  private blockLen = 0;
  private totalBytes = 0;

  update(chunk: Uint8Array): void {
    this.totalBytes += chunk.length;
    let offset = 0;
    if (this.blockLen > 0) {
      const need = 64 - this.blockLen;
      if (chunk.length < need) {
        this.block.set(chunk, this.blockLen);
        this.blockLen += chunk.length;
        return;
      }
      this.block.set(chunk.subarray(0, need), this.blockLen);
      this.compress(this.block, 0);
      this.blockLen = 0;
      offset = need;
    }
    while (offset + 64 <= chunk.length) {
      this.compress(chunk, offset);
      offset += 64;
    }
    if (offset < chunk.length) {
      this.block.set(chunk.subarray(offset), 0);
      this.blockLen = chunk.length - offset;
    }
  }

  digestHex(): string {
    const padLen = this.blockLen < 56 ? 56 - this.blockLen : 120 - this.blockLen;
    const tail = new Uint8Array(padLen + 8);
    tail[0] = 0x80;
    const bitLen = this.totalBytes * 8;
    const hi = Math.floor(bitLen / 0x1_0000_0000);
    const lo = bitLen >>> 0;
    const view = new DataView(tail.buffer);
    view.setUint32(padLen, hi, false);
    view.setUint32(padLen + 4, lo, false);

    // Process padding without altering totalBytes.
    let pos = 0;
    if (this.blockLen > 0) {
      const need = 64 - this.blockLen;
      this.block.set(tail.subarray(0, need), this.blockLen);
      this.compress(this.block, 0);
      pos = need;
    }
    while (pos < tail.length) {
      this.compress(tail, pos);
      pos += 64;
    }

    let hex = "";
    for (let i = 0; i < 8; i++) {
      hex += this.state[i]!.toString(16).padStart(8, "0");
    }
    return hex;
  }

  private compress(buf: Uint8Array, offset: number): void {
    const w = this.w;
    for (let i = 0; i < 16; i++) {
      const j = offset + i * 4;
      w[i] =
        ((buf[j]! << 24) | (buf[j + 1]! << 16) | (buf[j + 2]! << 8) | buf[j + 3]!) >>> 0;
    }
    for (let i = 16; i < 64; i++) {
      const s0_in = w[i - 15]!;
      const s0 = ((s0_in >>> 7) | (s0_in << 25)) ^ ((s0_in >>> 18) | (s0_in << 14)) ^ (s0_in >>> 3);
      const s1_in = w[i - 2]!;
      const s1 =
        ((s1_in >>> 17) | (s1_in << 15)) ^ ((s1_in >>> 19) | (s1_in << 13)) ^ (s1_in >>> 10);
      w[i] = (w[i - 16]! + s0 + w[i - 7]! + s1) >>> 0;
    }
    let a = this.state[0]!;
    let b = this.state[1]!;
    let c = this.state[2]!;
    let d = this.state[3]!;
    let e = this.state[4]!;
    let f = this.state[5]!;
    let g = this.state[6]!;
    let h = this.state[7]!;
    for (let i = 0; i < 64; i++) {
      const S1 = ((e >>> 6) | (e << 26)) ^ ((e >>> 11) | (e << 21)) ^ ((e >>> 25) | (e << 7));
      const ch = (e & f) ^ (~e & g);
      const temp1 = (h + S1 + ch + SHA256_K[i]! + w[i]!) >>> 0;
      const S0 = ((a >>> 2) | (a << 30)) ^ ((a >>> 13) | (a << 19)) ^ ((a >>> 22) | (a << 10));
      const maj = (a & b) ^ (a & c) ^ (b & c);
      const temp2 = (S0 + maj) >>> 0;
      h = g;
      g = f;
      f = e;
      e = (d + temp1) >>> 0;
      d = c;
      c = b;
      b = a;
      a = (temp1 + temp2) >>> 0;
    }
    this.state[0] = (this.state[0]! + a) >>> 0;
    this.state[1] = (this.state[1]! + b) >>> 0;
    this.state[2] = (this.state[2]! + c) >>> 0;
    this.state[3] = (this.state[3]! + d) >>> 0;
    this.state[4] = (this.state[4]! + e) >>> 0;
    this.state[5] = (this.state[5]! + f) >>> 0;
    this.state[6] = (this.state[6]! + g) >>> 0;
    this.state[7] = (this.state[7]! + h) >>> 0;
  }
}

function toError(err: unknown): Error {
  return err instanceof Error ? err : new Error(String(err));
}

function errorCode(err: unknown): string | undefined {
  return typeof err === "object" && err !== null && "code" in err
    ? String((err as { code?: unknown }).code)
    : undefined;
}

function isBlobLike(input: unknown): input is Blob {
  return (
    typeof input === "object" &&
    input !== null &&
    typeof (input as Blob).size === "number" &&
    typeof (input as Blob).slice === "function" &&
    !(input instanceof Uint8Array) &&
    !(input instanceof ArrayBuffer)
  );
}

/** Computes lowercase hex SHA-256 for Blob/File/Uint8Array/ArrayBuffer in bounded chunk memory. */
export async function hashSha256Hex(
  input: Blob | Uint8Array | ArrayBuffer,
  chunkSize = DEFAULT_HASH_CHUNK_BYTES,
): Promise<{ sha256: string; contentType: string | undefined; size: number }> {
  const step = Math.max(1, Math.floor(chunkSize));
  const hasher = new IncrementalSha256();
  if (isBlobLike(input)) {
    const size = input.size;
    for (let offset = 0; offset < size; offset += step) {
      const slice = input.slice(offset, Math.min(size, offset + step));
      const buffer = await slice.arrayBuffer();
      hasher.update(new Uint8Array(buffer));
    }
    return {
      sha256: hasher.digestHex(),
      contentType: input.type || undefined,
      size,
    };
  }
  if (input instanceof Uint8Array) {
    for (let offset = 0; offset < input.byteLength; offset += step) {
      hasher.update(input.subarray(offset, Math.min(input.byteLength, offset + step)));
    }
    return {
      sha256: hasher.digestHex(),
      contentType: undefined,
      size: input.byteLength,
    };
  }
  if (input instanceof ArrayBuffer) {
    const view = new Uint8Array(input);
    for (let offset = 0; offset < view.byteLength; offset += step) {
      hasher.update(view.subarray(offset, Math.min(view.byteLength, offset + step)));
    }
    return {
      sha256: hasher.digestHex(),
      contentType: undefined,
      size: view.byteLength,
    };
  }
  throw new TypeError("Expected Blob, Uint8Array, or ArrayBuffer");
}

/**
 * Hashes `blob` incrementally in chunks with SHA-256 and uploads write-once via resumable upload
 * to `{prefix}/{sha256}`. Returns `{ path, sha256, contentType, size }` for the caller's
 * Firestore commit.
 */
export async function uploadContentAddressed(
  storage: FirebaseStorage,
  prefix: string,
  blob: Blob | Uint8Array | ArrayBuffer,
  options?: UploadContentAddressedOptions,
): Promise<ContentAddressedAsset> {
  const { sha256, contentType: detectedType, size } = await hashSha256Hex(
    blob,
    options?.chunkSize,
  );
  const contentType = options?.contentType || detectedType || "application/octet-stream";
  const cleanPrefix = prefix.replace(/^\/+|\/+$/g, "");
  const path = cleanPrefix ? `${cleanPrefix}/${sha256}` : sha256;

  if (options?.exists && (await options.exists(path, size, sha256))) {
    return { path, sha256, contentType, size };
  }

  const objectRef = ref(storage, path);
  const uploadInput = blob instanceof ArrayBuffer ? new Uint8Array(blob) : blob;

  try {
    const task = uploadBytesResumable(objectRef, uploadInput, {
      contentType,
      customMetadata: {
        sha256,
        ...options?.customMetadata,
      },
    });
    await new Promise<void>((resolve, reject) => {
      task.on(
        "state_changed",
        (snapshot) => {
          options?.onProgress?.({
            bytesTransferred: snapshot.bytesTransferred,
            totalBytes: snapshot.totalBytes,
          });
        },
        (err) => reject(err),
        () => resolve(),
      );
    });
  } catch (err) {
    // Under write-once rules (`allow create: if resource == null`), re-uploading an identical blob
    // returns storage/unauthorized; check caller `exists` (for `allow read: if false` buckets) or
    // fall back to `getMetadata` + `getBlob` SHA-256 verification when Storage reads are permitted.
    if (errorCode(err) === "storage/unauthorized") {
      if (options?.exists) {
        if (await options.exists(path, size, sha256)) {
          return { path, sha256, contentType, size };
        }
        throw err;
      }
      let existing: Awaited<ReturnType<typeof getMetadata>> | undefined;
      try {
        existing = await getMetadata(objectRef);
      } catch {
        // Object doesn't exist or cannot be read; surface the original upload error.
      }
      if (existing) {
        if (existing.size !== size) {
          throw new Error(
            `Existing object at ${path} has size ${existing.size}, expected ${size}`,
          );
        }
        const existingBlob = await getBlob(objectRef);
        const verified = await hashSha256Hex(existingBlob, options?.chunkSize);
        if (verified.size !== size || verified.sha256 !== sha256) {
          throw new Error(
            `Existing object at ${path} has sha256 ${verified.sha256}, expected ${sha256}`,
          );
        }
        return {
          path,
          sha256,
          contentType: existing.contentType || contentType,
          size,
        };
      }
    }
    throw err;
  }

  return { path, sha256, contentType, size };
}

/** Extracts the Storage object path from a string or `{ path }` asset descriptor. */
export function assetPath(asset: MediaAssetInput): string | undefined {
  if (typeof asset === "string") return asset || undefined;
  if (asset && typeof asset === "object" && typeof asset.path === "string") {
    return asset.path || undefined;
  }
  return undefined;
}

/** Builds a resolver for public Cloud Storage assets using Firebase Storage download URLs. */
export function publicStorageResolver(storage: FirebaseStorage): MediaUrlResolver<MediaAssetInput> {
  return async (asset) => {
    const path = assetPath(asset);
    if (!path) {
      throw new Error("Cannot resolve public storage URL for empty asset path");
    }
    return getDownloadURL(ref(storage, path));
  };
}

/**
 * Builds a resolver for private Cloud Storage assets backed by the Rust server's signed-URL route,
 * expecting JSON `{ url, expiresAt }`.
 */
export function signedUrlResolver(
  endpoint: string | ((asset: NonNullable<MediaAssetInput>) => string),
  options: SignedUrlResolverOptions = {},
): MediaUrlResolver<MediaAssetInput> {
  const fetchFn = options.fetch ?? globalThis.fetch;
  return async (asset, { signal }) => {
    const path = assetPath(asset);
    if (!path) {
      throw new Error("Cannot resolve signed URL for empty asset path");
    }
    const target =
      typeof endpoint === "function"
        ? endpoint(asset)
        : `${endpoint}${endpoint.includes("?") ? "&" : "?"}path=${encodeURIComponent(path)}`;
    const headers: Record<string, string> = { ...options.headers };
    if (options.getIdToken) {
      const token = await options.getIdToken();
      if (token) {
        headers.Authorization = `Bearer ${token}`;
      }
    }
    const response = await fetchFn(target, { headers, signal });
    if (!response.ok) {
      throw new Error(`Signed URL request failed (${response.status}) for ${path}`);
    }
    const body = (await response.json()) as { url?: unknown; expiresAt?: unknown };
    if (typeof body.url !== "string" || !body.url) {
      throw new Error(`Signed URL response missing url for ${path}`);
    }
    return {
      url: body.url,
      expiresAt:
        typeof body.expiresAt === "string" || typeof body.expiresAt === "number"
          ? body.expiresAt
          : undefined,
    };
  };
}

function parseExpiresAt(expiresAt: string | number | Date | undefined): number | undefined {
  if (expiresAt === undefined) return undefined;
  if (expiresAt instanceof Date) {
    const ms = expiresAt.getTime();
    return Number.isFinite(ms) ? ms : undefined;
  }
  if (typeof expiresAt === "number") {
    return Number.isFinite(expiresAt) ? expiresAt : undefined;
  }
  const ms = Date.parse(expiresAt);
  return Number.isFinite(ms) ? ms : undefined;
}

function serializeAsset(asset: unknown): string {
  if (asset == null || asset === "") return "";
  if (typeof asset === "string") return `s:${asset}`;
  return `o:${JSON.stringify(asset)}`;
}

/**
 * Reactively resolves public Cloud Storage URLs or short-lived signed URLs from an asset signal,
 * automatically refreshing signed URLs before `expiresAt` and cleaning up on `dispose()`.
 */
export function mediaUrlSignal<TAsset>(
  assetSignal: Signal.State<TAsset> | Signal.Computed<TAsset>,
  resolver: MediaUrlResolver<TAsset>,
  options: MediaUrlSignalOptions = {},
): MediaUrlSignal {
  const now = options.now ?? (() => Date.now());
  const setTimer = options.setTimeout ?? globalThis.setTimeout.bind(globalThis);
  const clearTimer = options.clearTimeout ?? globalThis.clearTimeout.bind(globalThis);

  const state = new Signal.State<MediaUrlState>({
    status: "idle",
    url: undefined,
    expiresAt: undefined,
    error: undefined,
  });

  let disposed = false;
  let generation = 0;
  let currentKey = "";
  let inFlight: AbortController | undefined;
  let refreshTimer: ReturnType<typeof setTimeout> | undefined;

  function cancelPending() {
    if (refreshTimer !== undefined) {
      clearTimer(refreshTimer);
      refreshTimer = undefined;
    }
    if (inFlight) {
      inFlight.abort();
      inFlight = undefined;
    }
  }

  function scheduleRefresh(asset: NonNullable<TAsset>, gen: number, expiresAtMs: number) {
    const ttlMs = expiresAtMs - now();
    if (ttlMs <= 0) return;
    const leadMs =
      options.refreshBeforeMs ?? Math.min(60_000, Math.max(200, Math.floor(ttlMs * 0.25)));
    const delayMs =
      options.refreshBeforeMs !== undefined
        ? Math.max(0, ttlMs - leadMs)
        : Math.max(10, ttlMs - Math.min(leadMs, Math.max(0, ttlMs - 10)));
    refreshTimer = setTimer(() => {
      refreshTimer = undefined;
      if (!disposed && gen === generation) {
        void resolveAsset(asset, gen, true);
      }
    }, delayMs);
  }

  async function resolveAsset(asset: NonNullable<TAsset>, gen: number, isRefresh: boolean) {
    if (inFlight) {
      inFlight.abort();
    }
    const controller = new AbortController();
    inFlight = controller;
    if (!isRefresh) {
      state.set({
        status: "loading",
        url: undefined,
        expiresAt: undefined,
        error: undefined,
      });
    }
    try {
      const resolved = await resolver(asset, { signal: controller.signal });
      if (disposed || gen !== generation || controller.signal.aborted) return;
      inFlight = undefined;
      const url = typeof resolved === "string" ? resolved : resolved.url;
      const expiresAtMs =
        typeof resolved === "string" ? undefined : parseExpiresAt(resolved.expiresAt);
      state.set({
        status: "ready",
        url,
        expiresAt: expiresAtMs,
        error: undefined,
      });
      if (expiresAtMs !== undefined) {
        scheduleRefresh(asset, gen, expiresAtMs);
      }
    } catch (err) {
      if (disposed || gen !== generation || controller.signal.aborted) return;
      inFlight = undefined;
      const prev = state.get();
      state.set({
        status: "error",
        url: isRefresh ? prev.url : undefined,
        expiresAt: isRefresh ? prev.expiresAt : undefined,
        error: toError(err),
      });
    }
  }

  const tracker = new Signal.Computed(() => assetSignal.get());

  function syncAsset() {
    if (disposed) return;
    const asset = tracker.get();
    const nextKey = serializeAsset(asset);
    if (nextKey === currentKey) return;
    currentKey = nextKey;
    generation += 1;
    cancelPending();
    if (!nextKey || asset == null) {
      state.set({
        status: "idle",
        url: undefined,
        expiresAt: undefined,
        error: undefined,
      });
      return;
    }
    void resolveAsset(asset as NonNullable<TAsset>, generation, false);
  }

  let microtaskScheduled = false;
  const watcher = new Signal.subtle.Watcher(() => {
    if (!microtaskScheduled) {
      microtaskScheduled = true;
      queueMicrotask(() => {
        microtaskScheduled = false;
        if (disposed) return;
        for (const pending of watcher.getPending()) {
          pending.get();
        }
        watcher.watch();
        syncAsset();
      });
    }
  });
  watcher.watch(tracker);
  syncAsset();

  const computed = new Signal.Computed<MediaUrlState>(() => state.get());
  const out = Object.assign(computed, {
    dispose() {
      if (disposed) return;
      disposed = true;
      generation += 1;
      cancelPending();
      watcher.unwatch(tracker);
    },
  });
  Object.defineProperty(out, "disposed", {
    get: () => disposed,
    enumerable: true,
  });
  return out as MediaUrlSignal;
}
