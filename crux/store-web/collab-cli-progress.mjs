// arch: client
// Collaborator progress stream reading. Part of collab-cli.mjs, the zero-dependency plain-Node collaborator helper (crux#594).

import {
  DEFAULT_MAX_DOC_STATES,
  DEFAULT_CLAIM_TTL_MS,
  DEFAULT_PROGRESS_THROTTLE_MS,
  CollabCliError,
  resolveEndpoint,
  buildCollectionContext,
  encodeFields,
  decodeFields,
  toTimestampMillis,
  firestoreGetDoc,
  firestoreCommit,
} from "./collab-cli-firestore.mjs";
import {
  ACTIVE_PROGRESS_TEXT_FIELDS,
  PROGRESS_FIELD_PATHS,
  CLAIM_FIELD_PATHS,
  HANDOFF_ACTIVE_FIELDS,
  CLEAN_ENDED_OUTCOMES,
  MAX_PROGRESS_STEP_CHARS,
  MAX_PROGRESS_MESSAGE_CHARS,
  MAX_PROGRESS_ERROR_CHARS,
  clipProgressText,
  formatProgressAgentName,
  parseProgressEventAt,
  extractProgressEventIds,
  createTaskUpdates,
} from "./collab-cli-tasks.mjs";

function formatEndedProgressError(event) {
  const why = typeof event?.why === "string" ? clipProgressText(event.why, MAX_PROGRESS_ERROR_CHARS) : "";
  const outcome = typeof event?.outcome === "string" ? event.outcome.trim().toLowerCase() : "";
  if (why) return why;
  if (outcome && CLEAN_ENDED_OUTCOMES.has(outcome)) return undefined;
  if (outcome === "stopped") return "Collaborator turn stopped before finishing";
  if (outcome === "offline") return "Collaborator turn lost network connection before finishing";
  if (outcome === "paused") return "Collaborator turn paused before finishing";
  if (outcome === "limit") return "Collaborator turn hit its time limit before finishing";
  if (outcome === "held") return "Collaborator turn paused while waiting on another fix";
  if (outcome) {
    return clipProgressText(`Collaborator turn ended (${outcome}) before finishing`, MAX_PROGRESS_ERROR_CHARS);
  }
  return "Collaborator turn ended before finishing";
}

async function* iterStreamChunks(input, signal) {
  const iter =
    typeof input?.[Symbol.asyncIterator] === "function"
      ? input[Symbol.asyncIterator]()
      : typeof input?.getReader === "function"
        ? (() => {
            const reader = input.getReader();
            return {
              next: () => reader.read(),
              return: async () => {
                await reader.cancel().catch(() => {});
                return { done: true, value: undefined };
              },
            };
          })()
        : null;
  if (!iter) {
    throw new TypeError("consumeProgress input must be an AsyncIterable or ReadableStream");
  }
  try {
    while (!signal?.aborted) {
      const nextPromise = iter.next();
      if (signal) {
        let onAbort;
        const abortPromise = new Promise((resolve) => {
          onAbort = () => resolve({ aborted: true });
          signal.addEventListener("abort", onAbort, { once: true });
        });
        const raced = await Promise.race([
          nextPromise.then((res) => ({ aborted: false, res })),
          abortPromise,
        ]);
        signal.removeEventListener("abort", onAbort);
        if (raced.aborted) {
          nextPromise.catch(() => {});
          break;
        }
        if (raced.res.done) break;
        yield raced.res.value;
      } else {
        const res = await nextPromise;
        if (res.done) break;
        yield res.value;
      }
    }
  } finally {
    await iter.return?.().catch(() => {});
  }
}

/**
 * Writes one plan to a handoff under an updateTime precondition. `known` holds the document as this
 * process last wrote it, from the updateTime its commit returned, so a run of progress writes reads
 * it once (crux#603): a write another writer made stale is refused, and only then is it read again.
 * A document it read and did not write is never kept, as no precondition would say it went stale.
 */
async function mutateHandoffDoc(
  endpoint,
  documentsRoot,
  docPath,
  buildPlan,
  { allowDelegated = false, known = {} } = {},
) {
  let reads = 0;
  while (reads < 3) {
    let doc = known.doc;
    known.doc = undefined;
    if (!doc) {
      reads += 1;
      doc = await firestoreGetDoc(endpoint, docPath);
    }
    if (!doc) {
      return { updated: false, protected: false };
    }
    if (!doc.updateTime) {
      throw new CollabCliError(`Handoff missing updateTime: ${docPath}`, { code: "INTERNAL" });
    }
    const fields = doc.fields ?? {};
    if (
      fields.authorKind !== "person" ||
      fields.state === "noted" ||
      fields.state === "done" ||
      (!allowDelegated && fields.state === "delegated")
    ) {
      return { updated: false, protected: true };
    }
    const plan = buildPlan(doc);
    if (!plan) {
      return { updated: false, protected: false };
    }
    const fieldPaths = [...new Set([...Object.keys(plan.fields), ...(plan.deletePaths ?? [])])];
    let committed;
    try {
      committed = await firestoreCommit(endpoint, [
        {
          update: {
            name: `${documentsRoot}/${docPath}`,
            fields: encodeFields(plan.fields),
          },
          updateMask: { fieldPaths },
          updateTransforms: [{ fieldPath: "updatedAt", setToServerValue: "REQUEST_TIME" }],
          currentDocument: { updateTime: doc.updateTime },
        },
      ]);
    } catch (err) {
      if ((err?.code === "FAILED_PRECONDITION" || err?.code === "ABORTED") && reads < 3) {
        continue;
      }
      throw err;
    }
    const updateTime = committed?.writeResults?.[0]?.updateTime;
    if (typeof updateTime === "string" && updateTime) {
      const nextFields = { ...fields, ...decodeFields(encodeFields(plan.fields)) };
      for (const path of plan.deletePaths ?? []) {
        if (!(path in plan.fields)) delete nextFields[path];
      }
      nextFields.updatedAt = updateTime;
      known.doc = { ...doc, fields: nextFields, updateTime };
    }
    return { updated: true, protected: false };
  }
  return { updated: false, protected: false };
}

function mergePendingProgress(existing, event, nowMs) {
  const next = existing ? { ...existing } : {};
  next.progressAt = parseProgressEventAt(event.at, nowMs);
  next.agentName = formatProgressAgentName(event);
  if (event.type === "step") {
    const kind = typeof event.kind === "string" && event.kind.trim() ? event.kind.trim() : "step";
    const stepText = clipProgressText(event.words, MAX_PROGRESS_STEP_CHARS);
    next.progressKind = kind;
    if (stepText) {
      next.progressStep = stepText;
      next.clearStep = false;
    } else {
      delete next.progressStep;
      next.clearStep = true;
    }
  } else if (event.type === "saying") {
    const msgText = clipProgressText(event.words, MAX_PROGRESS_MESSAGE_CHARS);
    next.progressKind = "saying";
    if (msgText) {
      next.progressMessage = msgText;
      next.clearMessage = false;
    } else {
      delete next.progressMessage;
      next.clearMessage = true;
    }
  }
  return next;
}

/**
 * Reads nerd's newline-delimited JSON collaborator progress stream (`started`, `step`, `saying`,
 * `heartbeat`, `ended`, `tasks`, `task`), updates matching handoff documents in `collectionPath`,
 * and optionally maintains a single-home task ledger in `tasksCollectionPath`.
 */
export async function consumeProgress(options) {
  const endpoint = resolveEndpoint(options);
  const { cleanCol, documentsRoot } = buildCollectionContext(endpoint, options.collectionPath);
  const maxDocStates = Math.max(1, Math.floor(options.maxDocStates ?? DEFAULT_MAX_DOC_STATES));
  const input = options.input ?? process.stdin;
  const nowFn = options.now ?? (() => Date.now());
  const setTimerFn = options.setTimeout ?? globalThis.setTimeout;
  const clearTimerFn = options.clearTimeout ?? globalThis.clearTimeout;
  const ttlMs = Math.max(
    1,
    options.ttlMs ??
      (options.ttlSeconds !== undefined ? options.ttlSeconds * 1000 : DEFAULT_CLAIM_TTL_MS),
  );
  const throttleMs = Math.max(0, options.throttleMs ?? DEFAULT_PROGRESS_THROTTLE_MS);
  const signal = options.signal;

  const stats = {
    eventsRead: 0,
    eventsApplied: 0,
    writesCommitted: 0,
    linesSkipped: 0,
    handoffsProtected: 0,
    tasksWritten: 0,
    tasksReconciled: 0,
    tasksPruned: 0,
    docStatesSize: 0,
    peakDocStates: 0,
    docStatesEvicted: 0,
  };

  const tasks = createTaskUpdates({
    endpoint, documentsRoot, cleanCol, options, nowFn, stats, delegateHandoff,
  });
  if (signal?.aborted) {
    return stats;
  }

  const docStates = new Map();

  const cancelPendingTimer = (state) => {
    if (state.timer !== undefined) {
      clearTimerFn(state.timer);
      state.timer = undefined;
    }
  };

  const evictLruDocState = () => {
    for (const [oldId, oldState] of docStates.entries()) {
      if (oldState.inFlight === 0 && oldState.timer === undefined && oldState.pending === undefined) {
        docStates.delete(oldId);
        stats.docStatesEvicted += 1;
        return true;
      }
    }
    for (const [oldId, oldState] of docStates.entries()) {
      if (oldState.inFlight === 0) {
        cancelPendingTimer(oldState);
        oldState.pending = undefined;
        docStates.delete(oldId);
        stats.docStatesEvicted += 1;
        return true;
      }
    }
    return false;
  };

  const getDocState = (handoffId) => {
    let state = docStates.get(handoffId);
    if (state) {
      // Refresh LRU position.
      docStates.delete(handoffId);
      docStates.set(handoffId, state);
      return state;
    }
    while (docStates.size >= maxDocStates) {
      if (!evictLruDocState()) break;
    }
    state = {
      lastWriteMs: undefined,
      pending: undefined,
      timer: undefined,
      inFlight: 0,
      queue: Promise.resolve(),
      // The handoff as this process last wrote it, so the next write reads nothing (crux#603).
      known: {},
    };
    docStates.set(handoffId, state);
    if (docStates.size > stats.peakDocStates) {
      stats.peakDocStates = docStates.size;
    }
    return state;
  };

  const evictIfSettled = (handoffId, state, expectedQueue) => {
    if (
      state.inFlight === 0 &&
      state.timer === undefined &&
      state.pending === undefined &&
      state.queue === expectedQueue &&
      docStates.get(handoffId) === state
    ) {
      docStates.delete(handoffId);
      stats.docStatesEvicted += 1;
    }
  };

  const enqueueDocOp = (handoffId, event, fn, mutateOptions = {}) => {
    const state = getDocState(handoffId);
    const docPath = `${cleanCol}/${handoffId}`;
    state.inFlight += 1;
    const run = state.queue.then(async () => {
      try {
        const res = await mutateHandoffDoc(endpoint, documentsRoot, docPath, fn, {
          ...mutateOptions,
          known: state.known,
        });
        if (res.updated) stats.writesCommitted += 1;
        if (res.protected) stats.handoffsProtected += 1;
      } catch (err) {
        options.onError?.(err, { handoffId, event });
      } finally {
        state.inFlight = Math.max(0, state.inFlight - 1);
      }
    });
    const nextQueue = run.catch(() => {});
    state.queue = nextQueue;
    return { state, queue: nextQueue };
  };

  async function delegateHandoff(handoffId, event) {
    const state = getDocState(handoffId);
    cancelPendingTimer(state);
    state.pending = undefined;
    state.lastWriteMs = undefined;
    const op = enqueueDocOp(
      handoffId,
      event,
      (doc) => {
        const f = doc.fields ?? {};
        if (f.state === "pending" || f.state === "claimed") {
          return {
            fields: { state: "delegated" },
            deletePaths: HANDOFF_ACTIVE_FIELDS,
          };
        }
        if (f.state === "delegated") {
          const hasStale = HANDOFF_ACTIVE_FIELDS.some((k) => f[k] !== undefined);
          if (!hasStale) return null;
          return {
            fields: { state: "delegated" },
            deletePaths: HANDOFF_ACTIVE_FIELDS,
          };
        }
        return null;
      },
      { allowDelegated: true },
    );
    await op.queue;
    evictIfSettled(handoffId, op.state, op.queue);
  }

  const writeProgressUpdate = (handoffId, event, pending) => {
    return enqueueDocOp(handoffId, event, (doc) => {
      const writeNowMs = nowFn();
      const fields = {
        claimExpiresAt: new Date(writeNowMs + ttlMs),
        progressAt: pending.progressAt,
      };
      const deletePaths = ["progressError"];
      if (pending.progressKind !== undefined) fields.progressKind = pending.progressKind;
      if (pending.progressStep !== undefined) fields.progressStep = pending.progressStep;
      else if (pending.clearStep) deletePaths.push("progressStep");
      if (pending.progressMessage !== undefined) fields.progressMessage = pending.progressMessage;
      else if (pending.clearMessage) deletePaths.push("progressMessage");
      if (doc.fields.state !== "claimed") {
        fields.state = "claimed";
        fields.claimedBy = pending.agentName;
        fields.claimedAt = new Date(writeNowMs);
      }
      return { fields, deletePaths };
    }).queue;
  };

  const flushPending = (handoffId, event) => {
    const state = getDocState(handoffId);
    cancelPendingTimer(state);
    const pending = state.pending;
    if (!pending) return undefined;
    state.pending = undefined;
    state.lastWriteMs = nowFn();
    return writeProgressUpdate(handoffId, event, pending);
  };

  const handleEvent = async (event) => {
    if (!event || typeof event !== "object" || Array.isArray(event)) {
      stats.linesSkipped += 1;
      return;
    }
    if (typeof event.type !== "string" || !event.type.trim()) {
      stats.linesSkipped += 1;
      return;
    }
    stats.eventsRead += 1;
    const type = event.type.trim();

    if (type === "task") return tasks.single(event);
    if (type === "tasks") return tasks.snapshot(event);

    if (
      type !== "started" &&
      type !== "step" &&
      type !== "saying" &&
      type !== "heartbeat" &&
      type !== "ended"
    ) {
      return;
    }

    const ids = extractProgressEventIds(event);
    if (ids.length === 0) return;
    stats.eventsApplied += 1;

    if (type === "started") {
      const claimedBy = formatProgressAgentName(event);
      await Promise.all(
        ids.map((handoffId) => {
          const state = getDocState(handoffId);
          cancelPendingTimer(state);
          state.pending = undefined;
          state.lastWriteMs = undefined;
          return enqueueDocOp(handoffId, event, (doc) => {
            const writeNowMs = nowFn();
            const existingClaimedAt =
              doc.fields.state === "claimed" &&
              doc.fields.claimedBy === claimedBy &&
              doc.fields.claimedAt != null
                ? new Date(toTimestampMillis(doc.fields.claimedAt) ?? writeNowMs)
                : new Date(writeNowMs);
            return {
              fields: {
                state: "claimed",
                claimedBy,
                claimedAt: existingClaimedAt,
                claimExpiresAt: new Date(writeNowMs + ttlMs),
                progressAt: parseProgressEventAt(event.at, writeNowMs),
              },
              deletePaths: [...ACTIVE_PROGRESS_TEXT_FIELDS, "progressError"],
            };
          }).queue;
        }),
      );
      return;
    }

    if (type === "step" || type === "saying") {
      const immediate = [];
      for (const handoffId of ids) {
        const state = getDocState(handoffId);
        const nowMs = nowFn();
        state.pending = mergePendingProgress(state.pending, event, nowMs);
        const elapsed = state.lastWriteMs === undefined ? Infinity : nowMs - state.lastWriteMs;
        if (throttleMs === 0 || elapsed >= throttleMs) {
          const p = flushPending(handoffId, event);
          if (p) immediate.push(p);
        } else if (state.timer === undefined) {
          const remaining = Math.max(0, throttleMs - elapsed);
          state.timer = setTimerFn(() => {
            state.timer = undefined;
            if (!signal?.aborted) {
              flushPending(handoffId, event);
            }
          }, remaining);
          state.timer?.unref?.();
        }
      }
      if (immediate.length > 0) {
        await Promise.all(immediate);
      }
      return;
    }

    if (type === "heartbeat") {
      const agentName = formatProgressAgentName(event);
      await Promise.all(
        ids.map((handoffId) => {
          const state = getDocState(handoffId);
          cancelPendingTimer(state);
          const pending = state.pending;
          state.pending = undefined;
          if (pending) {
            state.lastWriteMs = nowFn();
            const merged = {
              ...pending,
              progressAt: parseProgressEventAt(event.at, nowFn()),
            };
            return writeProgressUpdate(handoffId, event, merged);
          }
          return enqueueDocOp(handoffId, event, (doc) => {
            const writeNowMs = nowFn();
            const fields = {
              claimExpiresAt: new Date(writeNowMs + ttlMs),
              progressAt: parseProgressEventAt(event.at, writeNowMs),
            };
            if (doc.fields.state !== "claimed") {
              fields.state = "claimed";
              fields.claimedBy = agentName;
              fields.claimedAt = new Date(writeNowMs);
            }
            return { fields, deletePaths: ["progressError"] };
          }).queue;
        }),
      );
      return;
    }

    if (type === "ended") {
      const errorNote = formatEndedProgressError(event);
      await Promise.all(
        ids.map(async (handoffId) => {
          const state = getDocState(handoffId);
          cancelPendingTimer(state);
          state.pending = undefined;
          state.lastWriteMs = undefined;
          const op = enqueueDocOp(handoffId, event, () => ({
            fields: {
              state: "pending",
              ...(errorNote ? { progressError: errorNote } : {}),
            },
            deletePaths: [
              ...PROGRESS_FIELD_PATHS,
              ...CLAIM_FIELD_PATHS,
              ...(errorNote ? [] : ["progressError"]),
            ],
          }));
          await op.queue;
          evictIfSettled(handoffId, op.state, op.queue);
        }),
      );
    }
  };

  const processLine = async (rawLine) => {
    const trimmed = rawLine.trim();
    if (!trimmed) return;
    let parsed;
    try {
      parsed = JSON.parse(trimmed);
    } catch (err) {
      stats.linesSkipped += 1;
      options.onError?.(err, { line: rawLine });
      return;
    }
    await handleEvent(parsed);
  };

  const decoder = new TextDecoder("utf-8");
  let buffer = "";
  try {
    for await (const chunk of iterStreamChunks(input, signal)) {
      if (typeof chunk === "string") {
        buffer += chunk;
      } else if (ArrayBuffer.isView(chunk)) {
        buffer += decoder.decode(chunk, { stream: true });
      } else {
        continue;
      }
      let nl = buffer.indexOf("\n");
      while (nl !== -1) {
        const line = buffer.slice(0, nl);
        buffer = buffer.slice(nl + 1);
        await processLine(line);
        nl = buffer.indexOf("\n");
      }
    }
    buffer += decoder.decode();
    if (!signal?.aborted && buffer.trim()) {
      await processLine(buffer);
    }
  } finally {
    for (const [handoffId, state] of docStates.entries()) {
      cancelPendingTimer(state);
      if (!signal?.aborted && state.pending) {
        flushPending(handoffId, { type: "step", event_ids: [handoffId] });
      }
    }
    await Promise.all([
      ...[...docStates.values()].map((state) => state.queue),
      tasks.drain(),
    ]);
    stats.docStatesSize = docStates.size;
  }

  return stats;
}
