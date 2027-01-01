// arch: client
// The task ledger: updates, snapshots and write plans. Part of collab-cli.mjs, the zero-dependency plain-Node collaborator helper (crux#594).

import {
  DEFAULT_MAX_TASKS,
  MAX_BATCH_WRITES,
  cleanCollectionPath,
  isValidDocId,
  encodeFields,
  decodeFields,
  parseTimestampNanos,
  firestoreGetDoc,
  firestoreCommit,
} from "./collab-cli-firestore.mjs";
import { firestoreListDocs, pruneTasksCollection } from "./collab-cli-prune.mjs";

const ACTIVE_PROGRESS_TEXT_FIELDS = ["progressKind", "progressStep", "progressMessage"];
const PROGRESS_FIELD_PATHS = [...ACTIVE_PROGRESS_TEXT_FIELDS, "progressAt"];
const CLAIM_FIELD_PATHS = ["claimedBy", "claimedAt", "claimExpiresAt"];
const HANDOFF_ACTIVE_FIELDS = [...CLAIM_FIELD_PATHS, ...PROGRESS_FIELD_PATHS, "progressError"];
const CLEAN_ENDED_OUTCOMES = new Set(["done", "completed", "succeeded", "success", "ok"]);
const MAX_PROGRESS_STEP_CHARS = 240;
const MAX_PROGRESS_MESSAGE_CHARS = 1000;
const MAX_PROGRESS_ERROR_CHARS = 240;
const RESERVED_TASK_FIELDS = new Set([
  "issue",
  "project",
  "title",
  "url",
  "status",
  "eventIds",
  "run",
  "agent",
  "model",
  "effort",
  "stepKind",
  "stepWords",
  "stepAt",
  "sayingWords",
  "sayingAt",
  "asking",
  "held",
  "outcome",
  "why",
  "openedAt",
  "closedAt",
  "updatedAt",
]);

function clipProgressText(value, maxChars) {
  if (typeof value !== "string") return "";
  const compact = value.replace(/\s+/g, " ").trim();
  if (!compact) return "";
  return compact.length > maxChars ? `${compact.slice(0, maxChars - 3)}...` : compact;
}

function formatProgressAgentName(event) {
  const agent = typeof event?.agent === "string" ? event.agent.trim() : "";
  const model = typeof event?.model === "string" ? event.model.trim() : "";
  if (agent && model && model !== agent) return `${agent}/${model}`;
  return agent || model || "collaborator";
}

function parseOptionalDate(rawAt) {
  if (typeof rawAt === "string" && rawAt.trim()) {
    const ms = Date.parse(rawAt);
    if (Number.isFinite(ms)) return new Date(ms);
  }
  return undefined;
}

function parseProgressEventAt(rawAt, nowMs) {
  return parseOptionalDate(rawAt) ?? new Date(nowMs);
}

function extractValidDocIds(rawIds) {
  if (!Array.isArray(rawIds)) return [];
  const seen = new Set();
  const ids = [];
  for (const item of rawIds) {
    if (typeof item !== "string") continue;
    const trimmed = item.trim();
    if (!isValidDocId(trimmed) || seen.has(trimmed)) continue;
    seen.add(trimmed);
    ids.push(trimmed);
  }
  return ids;
}

function extractProgressEventIds(event) {
  return extractValidDocIds(event?.event_ids);
}

function parseTaskIssue(task) {
  if (!task || typeof task !== "object" || Array.isArray(task)) return null;
  let issue;
  if (typeof task.issue === "number" && Number.isInteger(task.issue) && task.issue > 0) {
    issue = task.issue;
  } else if (typeof task.issue === "string" && /^\d+$/.test(task.issue.trim())) {
    const parsed = Number(task.issue.trim());
    if (Number.isInteger(parsed) && parsed > 0) issue = parsed;
  }
  if (!issue) return null;
  const docId = String(issue);
  if (!isValidDocId(docId)) return null;
  return { issue, docId };
}

function normalizeTaskStatus(rawStatus, fallback) {
  if (typeof rawStatus === "string" && rawStatus.trim()) {
    return rawStatus.trim();
  }
  return fallback || "queued";
}

function applyOptionalTaskString(fields, deletePaths, key, value, maxChars) {
  if (value === null) {
    deletePaths.push(key);
    return;
  }
  if (typeof value === "string") {
    const text = maxChars ? clipProgressText(value, maxChars) : value.trim();
    if (text) {
      fields[key] = text;
    } else {
      deletePaths.push(key);
    }
  }
}

function resolvePreservedProgressAt(
  existingDoc,
  existingAt,
  explicitRawAt,
  contentUnchanged,
  eventAt,
  nowMs,
) {
  const explicit = parseOptionalDate(explicitRawAt);
  if (explicit) return explicit;
  if (existingDoc && existingAt !== undefined && contentUnchanged) {
    return undefined;
  }
  return parseProgressEventAt(eventAt, nowMs);
}

function buildTaskUpsertPlan(task, issue, event, nowMs, existingDoc, meta, fillMissing = false) {
  const existingFields = existingDoc?.fields ?? {};
  const status = normalizeTaskStatus(
    task.status,
    typeof existingFields.status === "string" ? existingFields.status : "queued",
  );
  const fields = {
    issue,
    status,
  };
  const deletePaths = [];

  if (typeof task.project === "string") {
    fields.project = task.project;
  } else if (!existingDoc) {
    fields.project = "";
  }
  if (typeof task.title === "string") {
    fields.title = task.title;
  } else if (!existingDoc) {
    fields.title = "";
  }
  if (typeof task.url === "string") {
    fields.url = task.url;
  } else if (!existingDoc) {
    fields.url = "";
  }

  const rawEventIds = Array.isArray(task.event_ids)
    ? task.event_ids
    : Array.isArray(task.eventIds)
      ? task.eventIds
      : undefined;
  if (rawEventIds !== undefined) {
    fields.eventIds = extractValidDocIds(rawEventIds);
  } else if (!existingDoc) {
    fields.eventIds = [];
  }

  for (const key of ["run", "agent", "model", "effort"]) {
    applyOptionalTaskString(fields, deletePaths, key, task[key]);
  }

  // Step fields (object `{ kind, words, at }`, string, flat fields, or null).
  if (task.step === null) {
    deletePaths.push("stepKind", "stepWords", "stepAt");
  } else if (task.step && typeof task.step === "object" && !Array.isArray(task.step)) {
    const kind = typeof task.step.kind === "string" ? task.step.kind.trim() : "";
    if (kind) fields.stepKind = kind;
    else deletePaths.push("stepKind");
    const words = clipProgressText(task.step.words, MAX_PROGRESS_STEP_CHARS);
    if (words) fields.stepWords = words;
    else deletePaths.push("stepWords");
    const stepUnchanged =
      fields.stepKind === existingFields.stepKind && fields.stepWords === existingFields.stepWords;
    const stepAt = resolvePreservedProgressAt(
      existingDoc,
      existingFields.stepAt,
      task.step.at,
      stepUnchanged,
      event.at,
      nowMs,
    );
    if (stepAt) fields.stepAt = stepAt;
  } else if (typeof task.step === "string") {
    const kind = typeof (task.stepKind ?? task.step_kind) === "string"
      ? String(task.stepKind ?? task.step_kind).trim()
      : "";
    if (kind) fields.stepKind = kind;
    else deletePaths.push("stepKind");
    const words = clipProgressText(task.step, MAX_PROGRESS_STEP_CHARS);
    if (words) fields.stepWords = words;
    else deletePaths.push("stepWords");
    const stepUnchanged =
      fields.stepKind === existingFields.stepKind && fields.stepWords === existingFields.stepWords;
    const stepAt = resolvePreservedProgressAt(
      existingDoc,
      existingFields.stepAt,
      task.stepAt ?? task.step_at,
      stepUnchanged,
      event.at,
      nowMs,
    );
    if (stepAt) fields.stepAt = stepAt;
  } else if (
    task.stepKind !== undefined ||
    task.step_kind !== undefined ||
    task.stepWords !== undefined ||
    task.step_words !== undefined
  ) {
    const rawKind = task.stepKind ?? task.step_kind;
    const rawWords = task.stepWords ?? task.step_words;
    applyOptionalTaskString(fields, deletePaths, "stepKind", rawKind);
    applyOptionalTaskString(fields, deletePaths, "stepWords", rawWords, MAX_PROGRESS_STEP_CHARS);
    if (fields.stepKind !== undefined || fields.stepWords !== undefined) {
      const stepUnchanged =
        (rawKind === undefined || fields.stepKind === existingFields.stepKind) &&
        (rawWords === undefined || fields.stepWords === existingFields.stepWords);
      const stepAt = resolvePreservedProgressAt(
        existingDoc,
        existingFields.stepAt,
        task.stepAt ?? task.step_at,
        stepUnchanged,
        event.at,
        nowMs,
      );
      if (stepAt) fields.stepAt = stepAt;
    } else {
      deletePaths.push("stepAt");
    }
  } else if (status === "queued" || status === "done") {
    deletePaths.push("stepKind", "stepWords", "stepAt");
  }

  // Saying fields (object `{ words, at }`, string, flat fields, or null).
  if (task.saying === null) {
    deletePaths.push("sayingWords", "sayingAt");
  } else if (task.saying && typeof task.saying === "object" && !Array.isArray(task.saying)) {
    const words = clipProgressText(task.saying.words, MAX_PROGRESS_MESSAGE_CHARS);
    if (words) {
      fields.sayingWords = words;
      const sayingAt = resolvePreservedProgressAt(
        existingDoc,
        existingFields.sayingAt,
        task.saying.at,
        words === existingFields.sayingWords,
        event.at,
        nowMs,
      );
      if (sayingAt) fields.sayingAt = sayingAt;
    } else {
      deletePaths.push("sayingWords", "sayingAt");
    }
  } else if (typeof task.saying === "string") {
    const words = clipProgressText(task.saying, MAX_PROGRESS_MESSAGE_CHARS);
    if (words) {
      fields.sayingWords = words;
      const sayingAt = resolvePreservedProgressAt(
        existingDoc,
        existingFields.sayingAt,
        task.sayingAt ?? task.saying_at,
        words === existingFields.sayingWords,
        event.at,
        nowMs,
      );
      if (sayingAt) fields.sayingAt = sayingAt;
    } else {
      deletePaths.push("sayingWords", "sayingAt");
    }
  } else if (task.sayingWords !== undefined || task.saying_words !== undefined) {
    const rawWords = task.sayingWords ?? task.saying_words;
    applyOptionalTaskString(
      fields,
      deletePaths,
      "sayingWords",
      rawWords,
      MAX_PROGRESS_MESSAGE_CHARS,
    );
    if (fields.sayingWords !== undefined) {
      const sayingAt = resolvePreservedProgressAt(
        existingDoc,
        existingFields.sayingAt,
        task.sayingAt ?? task.saying_at,
        fields.sayingWords === existingFields.sayingWords,
        event.at,
        nowMs,
      );
      if (sayingAt) fields.sayingAt = sayingAt;
    } else {
      deletePaths.push("sayingAt");
    }
  } else if (status === "queued" || status === "done") {
    deletePaths.push("sayingWords", "sayingAt");
  }

  // Waiting question (`asking`) and held flag (`held`).
  if (task.asking === null || task.asking === false) {
    deletePaths.push("asking");
  } else if (typeof task.asking === "string") {
    applyOptionalTaskString(fields, deletePaths, "asking", task.asking, MAX_PROGRESS_MESSAGE_CHARS);
  } else if (task.asking === true) {
    fields.asking = "Waiting for input";
  } else if (status !== "waiting") {
    deletePaths.push("asking");
  }

  if (task.held === null || task.held === false) {
    deletePaths.push("held");
  } else if (task.held === true) {
    fields.held = true;
  } else if (typeof task.held === "string") {
    applyOptionalTaskString(fields, deletePaths, "held", task.held, MAX_PROGRESS_STEP_CHARS);
  } else if (status !== "queued") {
    deletePaths.push("held");
  }

  // Terminal / failure text.
  if (task.outcome === null) {
    deletePaths.push("outcome");
  } else if (typeof task.outcome === "string") {
    applyOptionalTaskString(fields, deletePaths, "outcome", task.outcome, MAX_PROGRESS_MESSAGE_CHARS);
  } else if (status !== "done") {
    deletePaths.push("outcome");
  }

  if (task.why === null) {
    deletePaths.push("why");
  } else if (typeof task.why === "string") {
    applyOptionalTaskString(fields, deletePaths, "why", task.why, MAX_PROGRESS_MESSAGE_CHARS);
  } else if (status !== "failed") {
    deletePaths.push("why");
  }

  // Timestamps (`openedAt`, `closedAt`).
  const openedDate = parseOptionalDate(task.opened_at ?? task.openedAt);
  if (openedDate) {
    fields.openedAt = openedDate;
  } else if (!existingDoc) {
    fields.openedAt = parseProgressEventAt(event.at, nowMs);
  }

  const rawClosed = task.closed_at ?? task.closedAt;
  if (rawClosed === null) {
    deletePaths.push("closedAt");
  } else {
    const closedDate = parseOptionalDate(rawClosed);
    if (closedDate) {
      fields.closedAt = closedDate;
    } else if (status === "done") {
      if (!existingFields.closedAt) {
        fields.closedAt = parseProgressEventAt(event.at, nowMs);
      }
    } else {
      deletePaths.push("closedAt");
    }
  }

  // Immutable metadata is applied on document creation without overriding ledger fields. With
  // `fillMissing` (`fillMissingTaskMeta`, crux#588) it also fills keys an existing document lacks,
  // never replacing one it already holds.
  if ((!existingDoc || fillMissing) && meta && typeof meta === "object" && !Array.isArray(meta)) {
    for (const [key, val] of Object.entries(meta)) {
      if (val === undefined || RESERVED_TASK_FIELDS.has(key)) continue;
      if (existingDoc && existingFields[key] !== undefined) continue;
      fields[key] = val;
    }
  }

  return { fields, deletePaths };
}

function taskTimestampNanos(val) {
  if (val instanceof Date) {
    const ms = val.getTime();
    return Number.isFinite(ms) ? BigInt(ms) * 1_000_000n : undefined;
  }
  if (typeof val === "string") {
    return parseTimestampNanos(val);
  }
  return undefined;
}

function taskFieldValuesEqual(plannedVal, existingVal) {
  if (plannedVal instanceof Date) {
    const plannedNs = taskTimestampNanos(plannedVal);
    const existingNs = taskTimestampNanos(existingVal);
    return plannedNs !== undefined && plannedNs === existingNs;
  }
  if (Array.isArray(plannedVal)) {
    if (!Array.isArray(existingVal) || plannedVal.length !== existingVal.length) {
      return false;
    }
    for (let i = 0; i < plannedVal.length; i++) {
      if (!taskFieldValuesEqual(plannedVal[i], existingVal[i])) return false;
    }
    return true;
  }
  if (plannedVal instanceof Uint8Array) {
    if (!(existingVal instanceof Uint8Array) || plannedVal.length !== existingVal.length) {
      return false;
    }
    for (let i = 0; i < plannedVal.length; i++) {
      if (plannedVal[i] !== existingVal[i]) return false;
    }
    return true;
  }
  if (plannedVal && typeof plannedVal === "object") {
    if (
      !existingVal ||
      typeof existingVal !== "object" ||
      Array.isArray(existingVal) ||
      existingVal instanceof Date ||
      existingVal instanceof Uint8Array
    ) {
      return false;
    }
    const plannedKeys = Object.keys(plannedVal).filter((k) => plannedVal[k] !== undefined);
    const existingKeys = Object.keys(existingVal).filter((k) => existingVal[k] !== undefined);
    if (plannedKeys.length !== existingKeys.length) return false;
    for (const k of plannedKeys) {
      if (!Object.prototype.hasOwnProperty.call(existingVal, k)) return false;
      if (!taskFieldValuesEqual(plannedVal[k], existingVal[k])) return false;
    }
    return true;
  }
  return Object.is(plannedVal, existingVal);
}

function taskPlanIsNoOp(plan, existingDoc) {
  if (!existingDoc) return false;
  const existingFields = existingDoc.fields ?? {};
  for (const [key, val] of Object.entries(plan.fields)) {
    if (val === undefined) continue;
    if (!taskFieldValuesEqual(val, existingFields[key])) {
      return false;
    }
  }
  for (const delKey of plan.deletePaths) {
    if (Object.prototype.hasOwnProperty.call(plan.fields, delKey) && plan.fields[delKey] !== undefined) {
      continue;
    }
    if (existingFields[delKey] !== undefined) {
      return false;
    }
  }
  return true;
}

/** Creates or updates one task ledger document; takes one options object of named fields (crux#594). */
async function upsertTaskDoc({
  endpoint,
  documentsRoot,
  cleanCol,
  cleanTasksCol,
  docId,
  issue,
  task,
  event,
  nowFn,
  resolveTaskMeta,
  onError,
  prelistedDocsById,
  fillMissingTaskMeta = false,
}) {
  const docPath = `${cleanTasksCol}/${docId}`;
  let resolvedMeta;
  let metaResolved = false;

  for (let attempt = 0; attempt < 3; attempt++) {
    const existingDoc =
      attempt === 0 && prelistedDocsById
        ? prelistedDocsById.get(docId)
        : await firestoreGetDoc(endpoint, docPath);
    // Filling an existing document's missing details needs an `updateTime` guard, so a concurrent
    // writer's link is never overwritten (crux#588).
    const fillMissing = Boolean(fillMissingTaskMeta && existingDoc?.updateTime);
    if (
      (!existingDoc || fillMissing) &&
      !metaResolved &&
      typeof resolveTaskMeta === "function"
    ) {
      metaResolved = true;
      try {
        resolvedMeta = await resolveTaskMeta(task, {
          projectId: endpoint.projectId,
          collectionPath: cleanCol,
          tasksCollectionPath: cleanTasksCol,
          event,
          ...(existingDoc ? { existing: { ...(existingDoc.fields ?? {}) } } : {}),
        });
      } catch (err) {
        onError?.(err, { event });
      }
    }

    const plan = buildTaskUpsertPlan(
      task,
      issue,
      event,
      nowFn(),
      existingDoc,
      existingDoc && !fillMissing ? undefined : resolvedMeta,
      fillMissing,
    );

    if (existingDoc && taskPlanIsNoOp(plan, existingDoc)) {
      return { written: false, status: plan.fields.status };
    }

    const encodedFields = encodeFields(plan.fields);
    const write = {
      update: {
        name: `${documentsRoot}/${docPath}`,
        fields: encodedFields,
      },
      updateTransforms: [{ fieldPath: "updatedAt", setToServerValue: "REQUEST_TIME" }],
    };
    if (existingDoc) {
      const fieldPaths = [...new Set([...Object.keys(plan.fields), ...plan.deletePaths])];
      write.updateMask = { fieldPaths };
      write.currentDocument = existingDoc.updateTime
        ? { updateTime: existingDoc.updateTime }
        : { exists: true };
    } else {
      write.currentDocument = { exists: false };
    }

    try {
      const commitRes = await firestoreCommit(endpoint, [write]);
      if (prelistedDocsById) {
        const writeUpdateTime = commitRes?.writeResults?.[0]?.updateTime;
        const mergedFields = existingDoc ? { ...existingDoc.fields } : {};
        for (const delKey of plan.deletePaths) {
          delete mergedFields[delKey];
        }
        Object.assign(mergedFields, decodeFields(encodedFields));
        if (writeUpdateTime) {
          mergedFields.updatedAt = writeUpdateTime;
        } else if (!mergedFields.updatedAt) {
          mergedFields.updatedAt = new Date(nowFn()).toISOString();
        }
        prelistedDocsById.set(docId, {
          name: `${documentsRoot}/${docPath}`,
          id: docId,
          path: docPath,
          fields: mergedFields,
          createTime: existingDoc?.createTime ?? writeUpdateTime,
          updateTime: writeUpdateTime ?? existingDoc?.updateTime,
        });
      }
      return { written: true, status: plan.fields.status };
    } catch (err) {
      if (
        (err?.code === "FAILED_PRECONDITION" ||
          err?.code === "ABORTED" ||
          err?.code === "ALREADY_EXISTS") &&
        attempt < 2
      ) {
        continue;
      }
      throw err;
    }
  }
  return { written: false, status: undefined };
}

/** One queue per task in this progress stream. The reader owns the handoffs (crux#679). */
function createTaskUpdates({ endpoint, documentsRoot, cleanCol, options, nowFn, stats, delegateHandoff }) {
  const cleanTasksCol =
    typeof options.tasksCollectionPath === "string" && options.tasksCollectionPath.trim()
      ? cleanCollectionPath(options.tasksCollectionPath)
      : undefined;
  const maxTasks = Math.max(0, Math.floor(options.maxTasks ?? DEFAULT_MAX_TASKS));
  const queues = new Map();
  const drain = () => Promise.all(queues.values());

  const enqueue = (task, event, prelistedDocsById) => {
    if (!task || typeof task !== "object" || Array.isArray(task)) return;
    const parsed = parseTaskIssue(task);
    const entry = {
      docId: parsed?.docId,
      status: normalizeTaskStatus(task.status, "queued"),
      eventIds: extractValidDocIds(task.event_ids ?? task.eventIds),
    };
    // Even without a ledger or a valid issue, the task can delegate a handoff.
    if (!cleanTasksCol || !parsed) return entry;

    const { docId, issue } = parsed;
    const prev = queues.get(docId) ?? Promise.resolve();
    const write = prev.then(async () => {
      try {
        const result = await upsertTaskDoc({
          endpoint,
          documentsRoot,
          cleanCol,
          cleanTasksCol,
          docId,
          issue,
          task,
          event,
          nowFn,
          resolveTaskMeta: options.resolveTaskMeta,
          onError: options.onError,
          fillMissingTaskMeta: options.fillMissingTaskMeta === true,
          prelistedDocsById,
        });
        if (result.written) {
          stats.writesCommitted += 1;
          stats.tasksWritten += 1;
        }
        return result;
      } catch (err) {
        options.onError?.(err, { event });
      }
    });
    const settled = write.then(
      () => undefined,
      () => undefined,
    );
    queues.set(docId, settled);
    settled.finally(() => {
      if (queues.get(docId) === settled) queues.delete(docId);
    });
    return { ...entry, write };
  };

  const prune = async (docs) => {
    const { deleted } = await pruneTasksCollection(endpoint, cleanTasksCol, maxTasks, docs);
    stats.tasksPruned += deleted;
    stats.writesCommitted += deleted;
  };

  const single = async (event) => {
    const entry = enqueue(event.task, event);
    if (!entry) return;
    // A partial update can inherit "done" from the saved task, even on a no-op.
    const result = entry.write ? await entry.write : undefined;
    const status = result?.status ?? entry.status;
    if (status !== "done" && entry.eventIds.length > 0) {
      await Promise.all(entry.eventIds.map((id) => delegateHandoff(id, event)));
    }
    if (result?.written || entry.eventIds.length) stats.eventsApplied += 1;
    if (cleanTasksCol && status === "done") {
      try {
        await prune();
      } catch (err) {
        options.onError?.(err, { event });
      }
    }
  };

  const reconcileTasksSnapshot = async (snapshotDocIds, event, existingDocsById) => {
    if (!cleanTasksCol) return;
    // Successful writes have updated this snapshot's map. Only list again if the first read failed.
    const existing = existingDocsById?.values() ?? await firestoreListDocs(endpoint, cleanTasksCol, [
      "status",
      "closedAt",
      "updatedAt",
      "openedAt",
    ]);
    const offlineClosedAt = parseProgressEventAt(event.at, nowFn());
    const offlineClosedIso = offlineClosedAt.toISOString();
    const writes = [];
    const remainingDocs = [];
    const closed = new Map();
    for (const doc of existing) {
      if (snapshotDocIds.has(doc.id)) {
        remainingDocs.push(doc);
        continue;
      }
      const st = doc.fields.status;
      if (st === "failed") {
        writes.push({ delete: doc.name });
      } else if (st === "queued" || st === "running" || st === "waiting") {
        writes.push({
          update: {
            name: doc.name,
            fields: encodeFields({
              status: "done",
              closedAt: offlineClosedAt,
              outcome: "Finished while offline",
            }),
          },
          updateMask: {
            fieldPaths: ["status", "closedAt", "outcome", "asking", "held"],
          },
          updateTransforms: [{ fieldPath: "updatedAt", setToServerValue: "REQUEST_TIME" }],
          ...(doc.updateTime ? { currentDocument: { updateTime: doc.updateTime } } : {}),
        });
        const nextFields = {
          ...doc.fields,
          status: "done",
          closedAt: offlineClosedIso,
          outcome: "Finished while offline",
        };
        delete nextFields.asking;
        delete nextFields.held;
        const next = { ...doc, fields: nextFields };
        remainingDocs.push(next);
        closed.set(doc.name, next);
      } else {
        remainingDocs.push(doc);
      }
    }

    for (let i = 0; i < writes.length; i += MAX_BATCH_WRITES) {
      const batch = writes.slice(i, i + MAX_BATCH_WRITES);
      const result = await firestoreCommit(endpoint, batch);
      // Pruning can delete a task we just closed. Guard it with its new version.
      batch.forEach((write, index) => {
        if (write.update) closed.get(write.update.name).updateTime = result.writeResults[index].updateTime;
      });
      stats.writesCommitted += batch.length;
      stats.tasksReconciled += batch.length;
    }

    await prune(remainingDocs);
  };

  const snapshot = async (event) => {
    if (!Array.isArray(event.tasks)) return;
    await drain();
    let existingDocsById;
    if (cleanTasksCol) {
      try {
        const docs = await firestoreListDocs(endpoint, cleanTasksCol, []);
        existingDocsById = new Map(docs.map((doc) => [doc.id, doc]));
      } catch (err) {
        options.onError?.(err, { event });
      }
    }

    // Delegate once per handoff from the incoming statuses, alongside the writes.
    const snapshotDocIds = new Set();
    const delegateIds = new Set();
    const writes = [];
    for (const task of event.tasks) {
      const entry = enqueue(task, event, existingDocsById);
      if (!entry) continue;
      if (entry.docId) snapshotDocIds.add(entry.docId);
      if (entry.status !== "done") {
        for (const id of entry.eventIds) delegateIds.add(id);
      }
      if (entry.write) writes.push(entry.write);
    }
    await Promise.all([...writes, ...[...delegateIds].map((id) => delegateHandoff(id, event))]);

    try {
      await reconcileTasksSnapshot(snapshotDocIds, event, existingDocsById);
    } catch (err) {
      options.onError?.(err, { event });
    }
    stats.eventsApplied += 1;
  };

  return { single, snapshot, drain };
}

export {
  createTaskUpdates,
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
  extractValidDocIds,
  extractProgressEventIds,
  parseTaskIssue,
  normalizeTaskStatus,
  upsertTaskDoc,
};
