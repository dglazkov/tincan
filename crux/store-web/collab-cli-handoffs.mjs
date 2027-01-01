// arch: client
// Handoff cursors, waits, claims and replies. Part of collab-cli.mjs, the zero-dependency plain-Node collaborator helper (crux#594).

import {
  DEFAULT_CLAIM_TTL_MS,
  DEFAULT_HEARTBEAT_INTERVAL_MS,
  CollabCliError,
  cleanDocId,
  resolveEndpoint,
  buildCollectionContext,
  encodeFields,
  toTimestampMillis,
  parseTimestampNanos,
  maxIsoTimestamp,
  abortError,
  firestoreGetDoc,
  firestoreCommit,
} from "./collab-cli-firestore.mjs";
import {
  watchCollection,
} from "./collab-cli-watch.mjs";
import {
  pruneRooms,
} from "./collab-cli-prune.mjs";

/** Encodes an opaque cursor string from resume token, watermark timestamp, and tie-break doc IDs. */
export function encodeCursor(state) {
  const payload = {};
  if (typeof state?.r === "string" && state.r) payload.r = state.r;
  if (typeof state?.t === "string" && state.t) payload.t = state.t;
  if (Array.isArray(state?.ids) && state.ids.length > 0) payload.ids = state.ids;
  return `v1.${Buffer.from(JSON.stringify(payload), "utf8").toString("base64url")}`;
}

/** Decodes an opaque cursor string (or raw ISO timestamp / Firestore resumeToken). */
export function decodeCursor(cursor) {
  if (typeof cursor !== "string" || !cursor.trim()) return undefined;
  const trimmed = cursor.trim();
  if (trimmed.startsWith("v1.")) {
    try {
      const raw = JSON.parse(Buffer.from(trimmed.slice(3), "base64url").toString("utf8"));
      if (raw && typeof raw === "object") {
        return {
          r: typeof raw.r === "string" && raw.r ? raw.r : undefined,
          t: typeof raw.t === "string" && raw.t ? raw.t : undefined,
          ids: Array.isArray(raw.ids) ? raw.ids.filter((x) => typeof x === "string") : [],
        };
      }
    } catch {
      throw new CollabCliError(`Invalid cursor ${JSON.stringify(cursor)}`, {
        code: "INVALID_ARGUMENT",
      });
    }
  }
  if (/^\d{4}-\d{2}-\d{2}T/.test(trimmed) && Number.isFinite(Date.parse(trimmed))) {
    return { t: trimmed, ids: [] };
  }
  return { r: trimmed, ids: [] };
}

function isDocPastCursor(updateTimeIso, docId, cursorState) {
  if (!cursorState?.t) return true;
  if (!updateTimeIso) return true;
  const docNs = parseTimestampNanos(updateTimeIso);
  const curNs = parseTimestampNanos(cursorState.t);
  if (docNs === undefined || curNs === undefined) return true;
  if (docNs > curNs) return true;
  if (docNs < curNs) return false;
  return !(cursorState.ids ?? []).includes(docId);
}

function defaultSummary(doc) {
  const explicit = typeof doc.data?.summary === "string" ? doc.data.summary.trim() : "";
  if (explicit) return explicit;
  const roomId = typeof doc.data?.roomId === "string" ? doc.data.roomId : "";
  const rawText = typeof doc.data?.text === "string" ? doc.data.text : "";
  const compact = rawText.replace(/\s+/g, " ").trim();
  const clipped = compact.length > 160 ? `${compact.slice(0, 157)}...` : compact;
  const prefix = roomId ? `[${roomId}] ` : "";
  if (clipped) return `${prefix}${clipped}`;
  const ctx = doc.data?.context;
  if (ctx && typeof ctx === "object" && !Array.isArray(ctx)) {
    const keys = Object.keys(ctx);
    if (keys.length > 0) {
      return `${prefix}(${keys.slice(0, 6).join(", ")})`;
    }
  }
  return prefix ? prefix.trim() : doc.id;
}

/** Projects a `WaitHandoffEvent` down to the compact 5-field `s-wait-line` JSON shape. */
export function toWaitLine(event) {
  return {
    id: event.id,
    roomId: event.roomId,
    text: event.text,
    summary: event.summary,
    cursor: event.cursor,
  };
}

function buildWaitEvent(doc, cursor, claimExpired, formatSummary) {
  const data = doc.data ?? {};
  const roomId = typeof data.roomId === "string" ? data.roomId : "";
  const text = typeof data.text === "string" ? data.text : "";
  const summary = formatSummary ? formatSummary(doc) : defaultSummary(doc);
  return {
    id: doc.id,
    path: doc.path,
    roomId,
    text,
    summary,
    cursor,
    authorKind: typeof data.authorKind === "string" ? data.authorKind : "person",
    ...(typeof data.authorName === "string" ? { authorName: data.authorName } : {}),
    ...(typeof data.uid === "string" ? { uid: data.uid } : {}),
    state: typeof data.state === "string" ? data.state : "pending",
    ...(data.context && typeof data.context === "object" ? { context: data.context } : {}),
    ...(data.createdAt != null
      ? { createdAt: typeof data.createdAt === "string" ? data.createdAt : String(data.createdAt) }
      : {}),
    ...(doc.updateTime ? { updateTime: doc.updateTime } : {}),
    ...(claimExpired ? { claimExpired: true } : {}),
    ...(typeof data.claimedBy === "string" ? { claimedBy: data.claimedBy } : {}),
    ...(data.claimExpiresAt != null
      ? {
          claimExpiresAt:
            typeof data.claimExpiresAt === "string"
              ? data.claimExpiresAt
              : String(data.claimExpiresAt),
        }
      : {}),
  };
}

/**
 * What a wait emits, and so all its listen reads: a person's pending or claimed handoffs (crux#603).
 * A document that leaves it, as one done or noted, comes as a remove. Live Firestore serves an
 * equality and an `in` from its single-field indexes, with no composite index.
 */
const HANDOFF_WAIT_WHERE = {
  compositeFilter: {
    op: "AND",
    filters: [
      {
        fieldFilter: {
          field: { fieldPath: "authorKind" },
          op: "EQUAL",
          value: { stringValue: "person" },
        },
      },
      {
        fieldFilter: {
          field: { fieldPath: "state" },
          op: "IN",
          value: {
            arrayValue: { values: [{ stringValue: "pending" }, { stringValue: "claimed" }] },
          },
        },
      },
    ],
  },
};

async function* streamHandoffs(options) {
  const nowFn = options.now ?? (() => Date.now());
  const setTimerFn = options.setTimeout ?? globalThis.setTimeout;
  const clearTimerFn = options.clearTimeout ?? globalThis.clearTimeout;
  const initialCursor = decodeCursor(options.cursor);
  const controller = new AbortController();
  const outerSignal = options.signal;
  const onOuterAbort = () => controller.abort(outerSignal.reason);
  outerSignal?.addEventListener("abort", onOuterAbort, { once: true });

  // Maintain monotonically advancing cursor watermark + emitted doc version cache to survive RESET replays.
  let watermarkTime = initialCursor?.t;
  let watermarkIds = new Set(initialCursor?.ids ?? []);
  let prevResumeToken = initialCursor?.r;
  const emittedVersions = new Map();
  const watchedClaims = new Map();

  const advanceWatermark = (docTime, docId) => {
    if (!docTime) return;
    if (!watermarkTime) {
      watermarkTime = docTime;
      watermarkIds = new Set([docId]);
      return;
    }
    const docNs = parseTimestampNanos(docTime);
    const wmNs = parseTimestampNanos(watermarkTime);
    if (docNs === undefined || wmNs === undefined) return;
    if (docNs > wmNs) {
      watermarkTime = docTime;
      watermarkIds = new Set([docId]);
    } else if (docNs === wmNs) {
      watermarkIds.add(docId);
    }
  };

  const iter = watchCollection({
    ...options,
    where: HANDOFF_WAIT_WHERE,
    resumeToken: initialCursor?.r,
    signal: controller.signal,
  })[Symbol.asyncIterator]();

  let pendingNext = iter.next();

  try {
    while (!controller.signal.aborted) {
      // 1. Emit any watched claims whose claimExpiresAt has now passed.
      const nowMs = nowFn();
      const expiredReady = [];
      for (const [docId, entry] of watchedClaims.entries()) {
        if (entry.expiresAtMs <= nowMs) {
          watchedClaims.delete(docId);
          const versionKey = `${entry.doc.updateTime ?? ""}:expired`;
          if (emittedVersions.get(docId) !== versionKey) {
            emittedVersions.set(docId, versionKey);
            expiredReady.push(entry.doc);
          }
        }
      }
      expiredReady.sort((a, b) => {
        const ta = parseTimestampNanos(a.updateTime) ?? 0n;
        const tb = parseTimestampNanos(b.updateTime) ?? 0n;
        if (ta !== tb) return ta < tb ? -1 : 1;
        return a.id < b.id ? -1 : a.id > b.id ? 1 : 0;
      });
      for (const doc of expiredReady) {
        advanceWatermark(doc.updateTime, doc.id);
        const cursor = encodeCursor({
          r: prevResumeToken,
          t: watermarkTime,
          ids: [...watermarkIds],
        });
        yield buildWaitEvent(doc, cursor, true, options.formatSummary);
      }

      // 2. Find earliest future claim expiration so we wake without polling.
      let earliestExpiry = Infinity;
      for (const entry of watchedClaims.values()) {
        if (entry.expiresAtMs < earliestExpiry) {
          earliestExpiry = entry.expiresAtMs;
        }
      }

      let snapResult;
      if (earliestExpiry === Infinity) {
        snapResult = await pendingNext;
        pendingNext = iter.next();
      } else {
        const delayMs = Math.max(0, earliestExpiry - nowFn());
        let timerId;
        const timerPromise = new Promise((resolve) => {
          timerId = setTimerFn(() => resolve({ timedOut: true }), delayMs);
        });
        const raced = await Promise.race([
          pendingNext.then((res) => ({ timedOut: false, res })),
          timerPromise,
        ]);
        clearTimerFn(timerId);
        if (raced.timedOut) {
          continue;
        }
        snapResult = raced.res;
        pendingNext = iter.next();
      }

      if (snapResult.done) break;
      const snapshot = snapResult.value;
      const snapNowMs = nowFn();
      const eligible = [];

      for (const change of snapshot.changes) {
        if (change.kind === "delete" || change.kind === "remove") {
          watchedClaims.delete(change.id);
          continue;
        }
        const data = change.data ?? {};
        if (data.authorKind !== "person") {
          watchedClaims.delete(change.id);
          continue;
        }
        if (data.state === "pending") {
          watchedClaims.delete(change.id);
          const versionKey = `${change.updateTime ?? ""}:pending`;
          if (emittedVersions.get(change.id) === versionKey) continue;
          if (
            !isDocPastCursor(change.updateTime, change.id, {
              t: watermarkTime,
              ids: [...watermarkIds],
            })
          ) {
            continue;
          }
          eligible.push({ doc: change, claimExpired: false, versionKey });
        } else if (data.state === "claimed") {
          const expiresMs = toTimestampMillis(data.claimExpiresAt);
          if (expiresMs === undefined) {
            watchedClaims.delete(change.id);
            continue;
          }
          if (expiresMs <= snapNowMs) {
            watchedClaims.delete(change.id);
            const versionKey = `${change.updateTime ?? ""}:expired`;
            if (emittedVersions.get(change.id) === versionKey) continue;
            if (
              !isDocPastCursor(change.updateTime, change.id, {
                t: watermarkTime,
                ids: [...watermarkIds],
              })
            ) {
              continue;
            }
            eligible.push({ doc: change, claimExpired: true, versionKey });
          } else {
            watchedClaims.set(change.id, { doc: change, expiresAtMs: expiresMs });
          }
        } else {
          // `noted`, `delegated`, `done` and any state of a product's own: no collaborator's to take.
          watchedClaims.delete(change.id);
        }
      }

      eligible.sort((a, b) => {
        const ta = parseTimestampNanos(a.doc.updateTime) ?? 0n;
        const tb = parseTimestampNanos(b.doc.updateTime) ?? 0n;
        if (ta !== tb) return ta < tb ? -1 : 1;
        return a.doc.id < b.doc.id ? -1 : a.doc.id > b.doc.id ? 1 : 0;
      });

      const snapshotResumeToken = snapshot.resumeToken ?? prevResumeToken;
      for (let i = 0; i < eligible.length; i++) {
        const item = eligible[i];
        emittedVersions.set(item.doc.id, item.versionKey);
        advanceWatermark(item.doc.updateTime, item.doc.id);
        // Only attach the new snapshot resumeToken on the final eligible doc in this snapshot so
        // one-shot callers resuming mid-batch do not skip remaining same-snapshot handoffs.
        const isLast = i === eligible.length - 1;
        const cursor = encodeCursor({
          r: isLast ? snapshotResumeToken : prevResumeToken,
          t: watermarkTime,
          ids: [...watermarkIds],
        });
        yield buildWaitEvent(item.doc, cursor, item.claimExpired, options.formatSummary);
      }

      if (snapshot.resumeToken) {
        prevResumeToken = snapshot.resumeToken;
      }
      if (snapshot.readTime && eligible.length === 0) {
        watermarkTime = maxIsoTimestamp(watermarkTime, snapshot.readTime);
        if (watermarkTime === snapshot.readTime) {
          watermarkIds.clear();
        }
      }
    }
  } finally {
    outerSignal?.removeEventListener("abort", onOuterAbort);
    controller.abort();
    await iter.return?.().catch(() => {});
  }
}

async function waitOneHandoff(options) {
  const gen = streamHandoffs(options);
  try {
    const next = await gen.next();
    if (next.done || !next.value) {
      throw abortError(options.signal?.reason ?? "waitHandoffs aborted before a handoff arrived");
    }
    return next.value;
  } finally {
    await gen.return?.().catch(() => {});
  }
}

/**
 * Waits for unclaimed `person`-authored `pending` handoffs (or expired claims) over WebChannel,
 * and never emits `noted` or `delegated` messages.
 * In default one-shot mode (`stream` falsy), resolves with one event and closes the session.
 * With `stream: true`, returns an `AsyncGenerator` yielding events continuously.
 */
export function waitHandoffs(options) {
  if (options?.stream) {
    return streamHandoffs(options);
  }
  return waitOneHandoff(options);
}

function buildClaimHandle(endpoint, options, state) {
  let current = { ...state };
  const handle = {
    get id() {
      return current.id;
    },
    get path() {
      return current.path;
    },
    get roomId() {
      return current.roomId;
    },
    get claimedBy() {
      return current.claimedBy;
    },
    get claimedAt() {
      return current.claimedAt;
    },
    get claimExpiresAt() {
      return current.claimExpiresAt;
    },
    get updateTime() {
      return current.updateTime;
    },
    async renew(ttlMs) {
      const renewed = await renewClaim({
        ...options,
        ...(ttlMs !== undefined ? { ttlMs } : {}),
        expectedUpdateTime: current.updateTime,
      });
      current = {
        id: renewed.id,
        path: renewed.path,
        roomId: renewed.roomId,
        claimedBy: renewed.claimedBy,
        claimedAt: renewed.claimedAt,
        claimExpiresAt: renewed.claimExpiresAt,
        updateTime: renewed.updateTime,
      };
      return handle;
    },
    startHeartbeat(hbOptions = {}) {
      const intervalMs = Math.max(10, hbOptions.intervalMs ?? DEFAULT_HEARTBEAT_INTERVAL_MS);
      const ttlMs = hbOptions.ttlMs ?? options.ttlMs;
      let stopped = false;
      let inFlight = false;
      const timer = setInterval(() => {
        if (stopped || inFlight) return;
        inFlight = true;
        handle
          .renew(ttlMs)
          .catch((err) => {
            hbOptions.onError?.(err);
          })
          .finally(() => {
            inFlight = false;
          });
      }, intervalMs);
      timer.unref?.();
      return {
        stop() {
          if (stopped) return;
          stopped = true;
          clearInterval(timer);
        },
      };
    },
  };
  return handle;
}

async function performClaim(options, allowRenew) {
  const endpoint = resolveEndpoint(options);
  const { cleanCol, documentsRoot } = buildCollectionContext(endpoint, options.collectionPath);
  const handoffId = cleanDocId(options.handoffId);
  if (typeof options.claimedBy !== "string" || !options.claimedBy.trim()) {
    throw new Error("claimHandoff requires a non-empty claimedBy");
  }
  const claimedBy = options.claimedBy.trim();
  const ttlMs = Math.max(
    1,
    options.ttlMs ??
      (options.ttlSeconds !== undefined ? options.ttlSeconds * 1000 : DEFAULT_CLAIM_TTL_MS),
  );
  const nowMs = (options.now ?? (() => Date.now()))();
  const docPath = `${cleanCol}/${handoffId}`;

  const doc = await firestoreGetDoc(endpoint, docPath);
  if (!doc) {
    throw new CollabCliError(`Handoff not found: ${docPath}`, { code: "NOT_FOUND", status: 404 });
  }
  if (!doc.updateTime) {
    throw new CollabCliError(`Handoff missing updateTime: ${docPath}`, { code: "INTERNAL" });
  }
  if (options.expectedUpdateTime && doc.updateTime !== options.expectedUpdateTime) {
    throw new CollabCliError(`Claim precondition failed on ${docPath}`, {
      code: "FAILED_PRECONDITION",
      status: 400,
    });
  }

  const fields = doc.fields;
  if (fields.authorKind !== "person") {
    throw new CollabCliError(`Cannot claim non-person message ${docPath}`, {
      code: "FAILED_PRECONDITION",
    });
  }
  if (fields.state === "noted") {
    throw new CollabCliError(`Message ${docPath} is noted, not handed off`, {
      code: "FAILED_PRECONDITION",
    });
  }
  if (fields.state === "done") {
    throw new CollabCliError(`Handoff ${docPath} is already done`, {
      code: "FAILED_PRECONDITION",
    });
  }
  if (fields.state === "claimed") {
    const existingExpiryMs = toTimestampMillis(fields.claimExpiresAt);
    const expired = existingExpiryMs !== undefined && existingExpiryMs <= nowMs;
    if (allowRenew) {
      if (fields.claimedBy !== claimedBy) {
        throw new CollabCliError(
          `Cannot renew claim on ${docPath}: currently claimed by ${String(fields.claimedBy)}`,
          { code: "FAILED_PRECONDITION" },
        );
      }
    } else if (!expired) {
      throw new CollabCliError(
        `Handoff ${docPath} is already claimed by ${String(fields.claimedBy ?? "another agent")}`,
        { code: "ALREADY_CLAIMED" },
      );
    }
  } else if (allowRenew) {
    throw new CollabCliError(`Cannot renew claim on ${docPath}: state is ${String(fields.state)}`, {
      code: "FAILED_PRECONDITION",
    });
  }

  const nowIso = new Date(nowMs).toISOString();
  const claimedAtIso =
    allowRenew && fields.claimedAt
      ? typeof fields.claimedAt === "string"
        ? fields.claimedAt
        : new Date(toTimestampMillis(fields.claimedAt) ?? nowMs).toISOString()
      : nowIso;
  const claimExpiresAtIso = new Date(nowMs + ttlMs).toISOString();

  const updateFields = encodeFields({
    state: "claimed",
    claimedBy,
    claimedAt: new Date(claimedAtIso),
    claimExpiresAt: new Date(claimExpiresAtIso),
  });

  const commitRes = await firestoreCommit(endpoint, [
    {
      update: {
        name: `${documentsRoot}/${docPath}`,
        fields: updateFields,
      },
      updateMask: {
        fieldPaths: ["state", "claimedBy", "claimedAt", "claimExpiresAt"],
      },
      updateTransforms: [{ fieldPath: "updatedAt", setToServerValue: "REQUEST_TIME" }],
      currentDocument: { updateTime: doc.updateTime },
    },
  ]);

  const newUpdateTime = commitRes.writeResults?.[0]?.updateTime ?? doc.updateTime;
  return buildClaimHandle(endpoint, options, {
    id: handoffId,
    path: docPath,
    roomId: typeof fields.roomId === "string" ? fields.roomId : "",
    claimedBy,
    claimedAt: claimedAtIso,
    claimExpiresAt: claimExpiresAtIso,
    updateTime: newUpdateTime,
  });
}

/**
 * Atomically claims a `pending` (or expired `claimed`) `person` handoff using an optimistic
 * `updateTime` precondition and returns a handle with `renew()` and `startHeartbeat()`.
 * Refuses a `noted` or `done` message.
 */
export async function claimHandoff(options) {
  return performClaim(options, Boolean(options?.renew));
}

/** Renews an active claim owned by `claimedBy` using an optimistic `updateTime` precondition. */
export async function renewClaim(options) {
  return performClaim(options, true);
}

/**
 * Writes an `agent` reply document in the handoff's room, atomically marks the handoff `done`
 * when `handoffId` is provided, and prunes rooms unless `prune: false`.
 */
export async function replyHandoff(options) {
  const endpoint = resolveEndpoint(options);
  const { cleanCol, documentsRoot } = buildCollectionContext(endpoint, options.collectionPath);
  if (typeof options.text !== "string") {
    throw new TypeError("replyHandoff requires text to be a string");
  }

  let handoffDoc;
  let roomId = typeof options.roomId === "string" && options.roomId.trim() ? options.roomId.trim() : undefined;
  const handoffId =
    options.handoffId !== undefined ? cleanDocId(options.handoffId) : undefined;

  if (handoffId) {
    const handoffPath = `${cleanCol}/${handoffId}`;
    handoffDoc = await firestoreGetDoc(endpoint, handoffPath);
    if (!handoffDoc) {
      throw new CollabCliError(`Handoff not found: ${handoffPath}`, {
        code: "NOT_FOUND",
        status: 404,
      });
    }
    const docRoom = typeof handoffDoc.fields.roomId === "string" ? handoffDoc.fields.roomId : "";
    if (roomId && docRoom && roomId !== docRoom) {
      throw new CollabCliError(
        `Handoff ${handoffPath} belongs to room ${docRoom}, not ${roomId}`,
        { code: "INVALID_ARGUMENT" },
      );
    }
    roomId = roomId ?? docRoom;
  }

  if (!roomId) {
    throw new Error("replyHandoff requires roomId (or a handoffId with a roomId)");
  }

  const replyId =
    options.replyId !== undefined ? cleanDocId(options.replyId) : globalThis.crypto.randomUUID();
  const replyPath = `${cleanCol}/${replyId}`;
  const authorName =
    typeof options.authorName === "string" && options.authorName.trim()
      ? options.authorName.trim()
      : typeof options.claimedBy === "string" && options.claimedBy.trim()
        ? options.claimedBy.trim()
        : "agent";

  const replyData = {
    roomId,
    authorKind: "agent",
    authorName,
    text: options.text,
    state: "done",
    ...(handoffId ? { handoffId } : {}),
    ...(options.context !== undefined ? { context: options.context } : {}),
  };

  const writes = [
    {
      update: {
        name: `${documentsRoot}/${replyPath}`,
        fields: encodeFields(replyData),
      },
      updateTransforms: [
        { fieldPath: "createdAt", setToServerValue: "REQUEST_TIME" },
        { fieldPath: "updatedAt", setToServerValue: "REQUEST_TIME" },
      ],
      currentDocument: { exists: false },
    },
  ];

  if (handoffDoc && !options.keepOpen) {
    writes.push({
      update: {
        name: `${documentsRoot}/${handoffDoc.path}`,
        fields: encodeFields({
          state: "done",
          replyId,
        }),
      },
      updateMask: {
        fieldPaths: [
          "state",
          "replyId",
          "progressKind",
          "progressStep",
          "progressMessage",
          "progressAt",
          "progressError",
        ],
      },
      updateTransforms: [
        { fieldPath: "doneAt", setToServerValue: "REQUEST_TIME" },
        { fieldPath: "updatedAt", setToServerValue: "REQUEST_TIME" },
      ],
      currentDocument: { updateTime: handoffDoc.updateTime },
    });
  }

  await firestoreCommit(endpoint, writes);

  let pruned;
  if (options.prune !== false) {
    pruned = await pruneRooms({
      ...options,
      roomId,
      maxPerRoom: options.maxPerRoom,
      maxTotal: options.maxTotal,
    });
  }

  return {
    replyId,
    replyPath,
    roomId,
    ...(handoffId ? { handoffId } : {}),
    ...(pruned ? { pruned } : {}),
  };
}
