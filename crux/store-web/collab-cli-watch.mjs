// arch: client
// The Firestore WebChannel live-push watch. Part of collab-cli.mjs, the zero-dependency plain-Node collaborator helper (crux#594).

import {
  DEFAULT_INITIAL_BACKOFF_MS,
  DEFAULT_MAX_BACKOFF_MS,
  GRPC_CODE_NAMES,
  CollabCliError,
  resolveEndpoint,
  buildCollectionContext,
  decodeFields,
  extractDocId,
  extractRelativePath,
  parseErrorResponse,
  isRetriableError,
  sleepAbortable,
} from "./collab-cli-firestore.mjs";

/** Parses WebChannel `LENGTH\nJSON` frames where LENGTH is in UTF-16 code units. */
class WebChannelFrameParser {
  constructor() {
    this.decoder = new TextDecoder("utf-8");
    this.buffer = "";
  }

  /** @param {Uint8Array} chunk */
  push(chunk) {
    this.buffer += this.decoder.decode(chunk, { stream: true });
    return this.drain();
  }

  flush() {
    this.buffer += this.decoder.decode();
    return this.drain();
  }

  drain() {
    const frames = [];
    while (true) {
      const nl = this.buffer.indexOf("\n");
      if (nl === -1) break;
      const lenStr = this.buffer.slice(0, nl).trim();
      if (lenStr === "" && nl === 0) {
        this.buffer = this.buffer.slice(1);
        continue;
      }
      if (!/^\d+$/.test(lenStr)) {
        throw new CollabCliError(`Invalid WebChannel frame length: ${JSON.stringify(lenStr)}`, {
          code: "INTERNAL",
        });
      }
      const length = Number(lenStr);
      const start = nl + 1;
      if (this.buffer.length - start < length) break;
      const jsonText = this.buffer.slice(start, start + length);
      this.buffer = this.buffer.slice(start + length);
      frames.push(JSON.parse(jsonText));
    }
    return frames;
  }
}

/**
 * Low-level Firestore v1 WebChannel live push listener (`/google.firestore.v1.Firestore/Listen/channel`).
 * Automatically reconnects with exponential backoff and resumes from the latest `resumeToken`.
 * `roomId` and `where` (a structured-query filter) narrow what it listens to, and so what it reads.
 */
export async function* watchCollection(options) {
  const endpoint = resolveEndpoint(options);
  const { collectionId, parent, documentsRoot } = buildCollectionContext(
    endpoint,
    options.collectionPath,
  );
  const initialBackoffMs = Math.max(1, options.initialBackoffMs ?? DEFAULT_INITIAL_BACKOFF_MS);
  const maxBackoffMs = Math.max(initialBackoffMs, options.maxBackoffMs ?? DEFAULT_MAX_BACKOFF_MS);
  const signal = options.signal;
  // Every wait here (backoff, session teardown) is on the caller's clock (crux#594).
  const setTimerFn = options.setTimeout ?? globalThis.setTimeout;
  const clearTimerFn = options.clearTimeout ?? globalThis.clearTimeout;

  const channelBaseUrl = `${endpoint.origin}/google.firestore.v1.Firestore/Listen/channel?VER=8&database=${encodeURIComponent(
    endpoint.databaseName,
  )}`;

  let latestResumeToken =
    typeof options.resumeToken === "string" && options.resumeToken ? options.resumeToken : undefined;
  let attempt = 0;

  while (!signal?.aborted) {
    let rid = Math.floor(10_000 + Math.random() * 80_000);
    let sid;
    let gsessionParam = "";
    let aid = 0;
    let terminated = false;
    const sessionController = new AbortController();
    const forwardAbort = () => sessionController.abort(signal.reason);
    signal?.addEventListener("abort", forwardAbort, { once: true });

    const terminateSession = async () => {
      if (terminated || !sid) return;
      terminated = true;
      try {
        rid += 1;
        const termUrl = `${channelBaseUrl}&SID=${encodeURIComponent(sid)}&RID=${rid}&TYPE=terminate${gsessionParam}`;
        const token = await endpoint.getToken().catch(() => undefined);
        const termController = new AbortController();
        const termTimer = setTimerFn(() => termController.abort(), 1_000);
        try {
          await endpoint
            .fetchFn(termUrl, {
              method: "POST",
              headers: {
                ...(token ? { Authorization: `Bearer ${token}` } : {}),
              },
              signal: termController.signal,
            })
            .catch(() => {});
        } finally {
          clearTimerFn(termTimer);
        }
      } catch {
        // best-effort session teardown
      }
    };

    try {
      const token = await endpoint.getToken();
      const structuredQuery = {
        from: [{ collectionId }],
      };
      const filters = [];
      if (typeof options.roomId === "string" && options.roomId.length > 0) {
        filters.push({
          fieldFilter: {
            field: { fieldPath: "roomId" },
            op: "EQUAL",
            value: { stringValue: options.roomId },
          },
        });
      }
      // A caller's own filter, so the listen reads only what it emits (crux#603).
      if (options.where && typeof options.where === "object") {
        filters.push(options.where);
      }
      if (filters.length === 1) {
        structuredQuery.where = filters[0];
      } else if (filters.length > 1) {
        structuredQuery.where = { compositeFilter: { op: "AND", filters } };
      }
      const addTarget = {
        targetId: 1,
        query: {
          parent,
          structuredQuery,
        },
      };
      if (latestResumeToken) {
        addTarget.resumeToken = latestResumeToken;
      }
      const listenReq = {
        database: endpoint.databaseName,
        addTarget,
      };

      const form = new URLSearchParams({
        headers: `Authorization: Bearer ${token}\r\n`,
        count: "1",
        ofs: "0",
        req0___data__: JSON.stringify(listenReq),
      });

      const openUrl = `${channelBaseUrl}&RID=${rid}&CVER=22&X-HTTP-Session-Id=gsessionid&t=1`;
      const openRes = await endpoint.fetchFn(openUrl, {
        method: "POST",
        headers: {
          "Content-Type": "application/x-www-form-urlencoded",
          Authorization: `Bearer ${token}`,
        },
        body: form.toString(),
        signal: sessionController.signal,
      });

      if (!openRes.ok) {
        throw await parseErrorResponse(openRes, "WebChannel Listen open failed");
      }

      const gsessionid = openRes.headers?.get?.("x-http-session-id");
      if (gsessionid) {
        gsessionParam = `&gsessionid=${encodeURIComponent(gsessionid)}`;
      }

      const openText = await openRes.text();
      const openParser = new WebChannelFrameParser();
      const openFrames = [
        ...openParser.push(new TextEncoder().encode(openText)),
        ...openParser.flush(),
      ];
      const extractedSid = openFrames?.[0]?.[0]?.[1]?.[1];
      if (typeof extractedSid !== "string" || !extractedSid) {
        throw new CollabCliError(`WebChannel handshake missing SID: ${openText}`, {
          code: "INTERNAL",
        });
      }
      sid = extractedSid;

      let changes = [];
      let reset = false;
      let current = false;

      // Re-attach the GET back-channel if the server ends the HTTP stream cleanly (e.g., GFE rotation).
      while (!sessionController.signal.aborted) {
        const backUrl = `${channelBaseUrl}&RID=rpc&SID=${encodeURIComponent(
          sid,
        )}&AID=${aid}&CI=0&TYPE=xmlhttp&t=1${gsessionParam}`;
        const backRes = await endpoint.fetchFn(backUrl, {
          method: "GET",
          headers: {
            Authorization: `Bearer ${token}`,
          },
          signal: sessionController.signal,
        });

        if (!backRes.ok) {
          const err = await parseErrorResponse(backRes, "WebChannel Listen back-channel failed");
          if (backRes.status === 400) {
            // Session expired or unknown SID: force outer reconnect with resumeToken.
            sid = undefined;
            throw new CollabCliError(err.message, { code: "UNAVAILABLE", status: 503 });
          }
          throw err;
        }
        if (!backRes.body) {
          throw new CollabCliError("WebChannel Listen response had no body", {
            code: "UNAVAILABLE",
          });
        }

        const reader = backRes.body.getReader();
        const parser = new WebChannelFrameParser();
        const processFrames = [];

        const handleWebChannelFrame = (frame) => {
          if (!Array.isArray(frame)) return;
          for (const entry of frame) {
            if (!Array.isArray(entry) || entry.length < 2) continue;
            const [arrId, messages] = entry;
            if (typeof arrId === "number") {
              aid = arrId;
            }
            if (!Array.isArray(messages)) continue;
            for (const msg of messages) {
              if (msg === "noop" || msg == null || typeof msg !== "object") continue;
              if (msg.error) {
                const code = typeof msg.error.status === "string" ? msg.error.status : "INTERNAL";
                throw new CollabCliError(msg.error.message || code, { code });
              }
              if (msg.documentChange) {
                const doc = msg.documentChange.document;
                if (doc && typeof doc.name === "string") {
                  const targetIds = msg.documentChange.targetIds ?? [];
                  const removedIds = msg.documentChange.removedTargetIds ?? [];
                  const kind =
                    removedIds.includes(1) && !targetIds.includes(1) ? "remove" : "upsert";
                  changes.push({
                    kind,
                    id: extractDocId(doc.name),
                    path: extractRelativePath(doc.name, documentsRoot),
                    data: decodeFields(doc.fields ?? {}),
                    createTime: doc.createTime,
                    updateTime: doc.updateTime,
                  });
                }
              } else if (msg.documentDelete) {
                const docName = msg.documentDelete.document;
                if (typeof docName === "string") {
                  changes.push({
                    kind: "delete",
                    id: extractDocId(docName),
                    path: extractRelativePath(docName, documentsRoot),
                    readTime: msg.documentDelete.readTime,
                  });
                }
              } else if (msg.documentRemove) {
                const docName = msg.documentRemove.document;
                if (typeof docName === "string") {
                  changes.push({
                    kind: "remove",
                    id: extractDocId(docName),
                    path: extractRelativePath(docName, documentsRoot),
                    readTime: msg.documentRemove.readTime,
                  });
                }
              } else if (msg.targetChange) {
                const tc = msg.targetChange;
                const tcType = tc.targetChangeType;
                if (tcType === "REMOVE" && tc.cause) {
                  const grpcCode = tc.cause.code;
                  const code = GRPC_CODE_NAMES[grpcCode] ?? "PERMISSION_DENIED";
                  throw new CollabCliError(tc.cause.message || code, { code });
                }
                if (tcType === "RESET") {
                  reset = true;
                  changes = [];
                } else if (tcType === "CURRENT") {
                  current = true;
                  if (typeof tc.resumeToken === "string" && tc.resumeToken) {
                    latestResumeToken = tc.resumeToken;
                  }
                } else if (
                  (!tcType || tcType === "NO_CHANGE") &&
                  (!tc.targetIds || tc.targetIds.length === 0)
                ) {
                  if (typeof tc.resumeToken === "string" && tc.resumeToken) {
                    latestResumeToken = tc.resumeToken;
                  }
                  attempt = 0;
                  processFrames.push({
                    type: "snapshot",
                    changes,
                    readTime: tc.readTime,
                    resumeToken: latestResumeToken,
                    reset,
                    current,
                  });
                  changes = [];
                  reset = false;
                  current = false;
                }
              }
            }
          }
        };

        try {
          while (!sessionController.signal.aborted) {
            const { done, value } = await reader.read();
            if (done) {
              for (const frame of parser.flush()) {
                handleWebChannelFrame(frame);
              }
              while (processFrames.length > 0) {
                yield processFrames.shift();
              }
              break;
            }
            if (value && value.byteLength > 0) {
              for (const frame of parser.push(value)) {
                handleWebChannelFrame(frame);
              }
              while (processFrames.length > 0) {
                yield processFrames.shift();
              }
            }
          }
        } finally {
          await reader.cancel().catch(() => {});
        }
        // If we hit clean EOF on the back-channel (without abort), re-attach with AID on the same SID.
      }
    } catch (err) {
      if (signal?.aborted) {
        await terminateSession();
        return;
      }
      if (!isRetriableError(err)) {
        await terminateSession();
        throw err;
      }
      await terminateSession();
      const delayMs = Math.min(maxBackoffMs, initialBackoffMs * 2 ** Math.min(attempt, 10));
      attempt += 1;
      options.onReconnect?.({
        attempt,
        delayMs,
        error: err instanceof Error ? err : new Error(String(err)),
      });
      try {
        await sleepAbortable(delayMs, signal, setTimerFn, clearTimerFn);
      } catch {
        return;
      }
    } finally {
      signal?.removeEventListener("abort", forwardAbort);
      await terminateSession();
    }
  }
}
