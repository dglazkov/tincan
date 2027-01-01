// arch: client
// Room and done-task pruning. Part of collab-cli.mjs, the zero-dependency plain-Node collaborator helper (crux#594).

import {
  DEFAULT_MAX_PER_ROOM,
  DEFAULT_MAX_TOTAL,
  DEFAULT_MAX_TASKS,
  MAX_BATCH_WRITES,
  CollabCliError,
  cleanCollectionPath,
  pctEncodePath,
  resolveEndpoint,
  buildCollectionContext,
  decodeFields,
  extractDocId,
  parseTimestampNanos,
  parseErrorResponse,
  firestoreCommit,
} from "./collab-cli-firestore.mjs";

async function firestoreListDocs(endpoint, cleanCol, maskFieldPaths) {
  const docs = [];
  let pageToken = undefined;
  do {
    const params = new URLSearchParams({ pageSize: "1000" });
    for (const fieldPath of maskFieldPaths) {
      params.append("mask.fieldPaths", fieldPath);
    }
    if (pageToken) {
      params.set("pageToken", pageToken);
    }
    const url = `${endpoint.origin}/v1/${endpoint.databaseName}/documents/${pctEncodePath(
      cleanCol,
    )}?${params.toString()}`;
    const token = await endpoint.getToken();
    const res = await endpoint.fetchFn(url, {
      method: "GET",
      headers: { Authorization: `Bearer ${token}` },
    });
    if (!res.ok) {
      throw await parseErrorResponse(res, `Firestore list ${cleanCol} failed`);
    }
    const body = await res.json();
    for (const raw of body.documents ?? []) {
      docs.push({
        name: raw.name,
        id: extractDocId(raw.name),
        fields: decodeFields(raw.fields ?? {}),
        createTime: raw.createTime,
        updateTime: raw.updateTime,
      });
    }
    pageToken =
      typeof body.nextPageToken === "string" && body.nextPageToken ? body.nextPageToken : undefined;
  } while (pageToken);
  return docs;
}

async function firestoreRunQueryDocs(
  endpoint,
  parent,
  collectionId,
  where,
  maskFieldPaths,
  { orderBy, startAt, limit, transaction } = {},
) {
  const url = `${endpoint.origin}/v1/${pctEncodePath(parent)}:runQuery`;
  const token = await endpoint.getToken();
  const structuredQuery = {
    from: [{ collectionId }],
    ...(where ? { where } : {}),
    ...(maskFieldPaths && maskFieldPaths.length > 0
      ? {
          select: {
            fields: maskFieldPaths.map((fieldPath) => ({ fieldPath })),
          },
        }
      : {}),
    ...(orderBy ? { orderBy } : {}),
    ...(startAt ? { startAt } : {}),
    ...(limit !== undefined ? { limit } : {}),
  };
  const res = await endpoint.fetchFn(url, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      Authorization: `Bearer ${token}`,
    },
    body: JSON.stringify({
      structuredQuery,
      ...(transaction ? { newTransaction: { readWrite: { concurrencyMode: "OPTIMISTIC" } } } : {}),
    }),
  });
  if (!res.ok) {
    throw await parseErrorResponse(res, `Firestore query ${collectionId} failed`);
  }
  const rows = await res.json();
  if (!Array.isArray(rows)) return [];
  if (transaction) transaction.id = rows[0]?.transaction;
  const docs = [];
  for (const row of rows) {
    const raw = row?.document;
    if (!raw) continue;
    docs.push({
      name: raw.name,
      id: extractDocId(raw.name),
      fields: decodeFields(raw.fields ?? {}),
      createTime: raw.createTime,
      updateTime: raw.updateTime,
    });
  }
  return docs;
}

async function firestoreCountDocs(endpoint, parent, collectionId, where, transaction) {
  const url = `${endpoint.origin}/v1/${pctEncodePath(parent)}:runAggregationQuery`;
  const token = await endpoint.getToken();
  const structuredQuery = {
    from: [{ collectionId }],
    ...(where ? { where } : {}),
  };
  const res = await endpoint.fetchFn(url, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      Authorization: `Bearer ${token}`,
    },
    body: JSON.stringify({
      transaction,
      structuredAggregationQuery: {
        structuredQuery,
        aggregations: [{ alias: "count", count: {} }],
      },
    }),
  });
  if (!res.ok) {
    throw await parseErrorResponse(res, `Firestore count ${collectionId} failed`);
  }
  const rows = await res.json();
  if (!Array.isArray(rows)) {
    throw new CollabCliError(`Unexpected Firestore count response for ${collectionId}`, {
      code: "INTERNAL",
      body: rows,
    });
  }
  for (const row of rows) {
    const rawCount = row?.result?.aggregateFields?.count?.integerValue;
    if (rawCount !== undefined) {
      const parsed = Number(rawCount);
      if (Number.isFinite(parsed) && parsed >= 0) {
        return parsed;
      }
    }
  }
  return 0;
}

function compareTaskIds(aId, bId) {
  const aInt = /^\d+$/.test(aId) ? Number(aId) : NaN;
  const bInt = /^\d+$/.test(bId) ? Number(bId) : NaN;
  if (Number.isInteger(aInt) && Number.isInteger(bInt) && aInt !== bInt) {
    return aInt - bInt;
  }
  return aId < bId ? -1 : aId > bId ? 1 : 0;
}

const DONE_TASKS_WHERE = {
  fieldFilter: {
    field: { fieldPath: "status" },
    op: "EQUAL",
    value: { stringValue: "done" },
  },
};

function taskSortNanos(doc) {
  return (
    parseTimestampNanos(doc.fields.closedAt) ??
    parseTimestampNanos(doc.fields.updatedAt) ??
    parseTimestampNanos(doc.updateTime) ??
    parseTimestampNanos(doc.fields.openedAt) ??
    parseTimestampNanos(doc.createTime) ??
    0n
  );
}

function oldestTasks(docs, keep) {
  const done = [];
  for (const doc of docs) {
    if (doc.fields?.status !== "done") continue;
    done.push({ name: doc.name, id: doc.id, updateTime: doc.updateTime, sortNs: taskSortNanos(doc) });
  }
  if (done.length <= keep) return [];
  done.sort((a, b) => {
    if (a.sortNs !== b.sortNs) return a.sortNs < b.sortNs ? -1 : 1;
    return compareTaskIds(a.id, b.id);
  });
  return done.slice(0, done.length - keep);
}

function taskConflict(err) {
  return err?.code === "FAILED_PRECONDITION" || err?.code === "ABORTED";
}

async function deleteTasks(endpoint, docs, transaction) {
  const writes = docs.map(({ name, updateTime }) => {
    if (!updateTime) throw new CollabCliError(`Missing task version for ${name}`, { code: "INTERNAL" });
    return { delete: name, currentDocument: { updateTime } };
  });
  await firestoreCommit(endpoint, writes, transaction);
}

// The first count only sizes the query. Check the total and the timestamp count in the
// deletion's transaction: a writer can change the total, and ordering misses undated tasks.
// Firestore orders equal dates by name ("10" before "2"). One extra row shows whether
// that tie spans the cutoff. If so, use the original whole-list comparison (crux#683).
async function pruneDatedTasks(endpoint, parent, collectionId, count, excess) {
  const timed = allOf(DONE_TASKS_WHERE, timestampFilter("closedAt"));
  const transaction = {};
  try {
    const docs = await firestoreRunQueryDocs(endpoint, parent, collectionId, timed, ["status", "closedAt"], {
      orderBy: [{ field: { fieldPath: "closedAt" }, direction: "ASCENDING" }],
      limit: excess + 1,
      transaction,
    });
    if (!transaction.id || docs.length !== excess + 1) return;
    if (taskSortNanos(docs[excess - 1]) === taskSortNanos(docs[excess])) return;
    for (const where of [DONE_TASKS_WHERE, timed]) {
      if (await firestoreCountDocs(endpoint, parent, collectionId, where, transaction.id) !== count) return;
    }
    const oldest = oldestTasks(docs, 1);
    if (oldest.length !== excess) return;
    await deleteTasks(endpoint, oldest, transaction.id);
    transaction.id = undefined;
    return oldest;
  } catch (err) {
    // Missing composite index, or a conflict. Read all done tasks afresh.
    if (!taskConflict(err) && err?.code !== "UNIMPLEMENTED") throw err;
  } finally {
    // End an unused transaction without writing anything. A conflict may have ended it already.
    if (transaction.id) {
      try {
        await firestoreCommit(endpoint, [], transaction.id);
      } catch (err) {
        if (err?.code !== "ABORTED") throw err;
      }
    }
  }
}

async function pruneTasksCollection(endpoint, cleanTasksCol, maxTasks, prelistedDocs) {
  const { collectionId, parent } = buildCollectionContext(endpoint, cleanTasksCol);
  const deletedIds = [];
  let docs = prelistedDocs;
  if (!Array.isArray(docs)) {
    let count = await firestoreCountDocs(endpoint, parent, collectionId, DONE_TASKS_WHERE);
    // The extra row and two counts save nothing when we keep three or fewer.
    while (count > maxTasks && maxTasks > 3) {
      const excess = Math.min(count - maxTasks, MAX_BATCH_WRITES);
      const deleted = await pruneDatedTasks(endpoint, parent, collectionId, count, excess);
      if (!deleted) break;
      deletedIds.push(...deleted.map((doc) => doc.id));
      count -= deleted.length;
    }
    if (count <= maxTasks) return { deleted: deletedIds.length, deletedIds };
  }

  for (let attempt = 0; ; attempt++) {
    docs ??= await firestoreRunQueryDocs(endpoint, parent, collectionId, DONE_TASKS_WHERE, [
      "status", "closedAt", "updatedAt", "openedAt",
    ]);
    const oldest = oldestTasks(docs, maxTasks);
    try {
      for (let i = 0; i < oldest.length; i += MAX_BATCH_WRITES) {
        const batch = oldest.slice(i, i + MAX_BATCH_WRITES);
        await deleteTasks(endpoint, batch);
        deletedIds.push(...batch.map((doc) => doc.id));
      }
      return { deleted: deletedIds.length, deletedIds };
    } catch (err) {
      if (attempt >= 2 || !taskConflict(err)) throw err;
      // A candidate changed or reopened. Choose again from the tasks still done.
      docs = undefined;
    }
  }
}

function toRoomPruneEntry(raw) {
  const sortNs =
    parseTimestampNanos(raw.fields.createdAt) ??
    parseTimestampNanos(raw.createTime) ??
    parseTimestampNanos(raw.fields.updatedAt) ??
    parseTimestampNanos(raw.updateTime) ??
    0n;
  return {
    name: raw.name,
    id: raw.id,
    roomId: typeof raw.fields.roomId === "string" ? raw.fields.roomId : "",
    sortNs,
  };
}

function compareOldestRoomDocFirst(a, b) {
  if (a.sortNs !== b.sortNs) return a.sortNs < b.sortNs ? -1 : 1;
  return a.id < b.id ? -1 : a.id > b.id ? 1 : 0;
}

// A prune over maxTotal trims the collection to this share of it, not to maxTotal itself, so the
// replies after it find the total under the cap and count, rather than walk every room to delete
// one document each (crux#604).
const TOTAL_PRUNE_MARK = 0.9;

function totalPruneMark(maxTotal) {
  return Math.floor(maxTotal * TOTAL_PRUNE_MARK);
}

function collectRoomPrunes(docs, maxPerRoom, maxTotal) {
  const byRoom = new Map();
  for (const doc of docs) {
    let list = byRoom.get(doc.roomId);
    if (!list) {
      list = [];
      byRoom.set(doc.roomId, list);
    }
    list.push(doc);
  }

  const toDelete = [];
  const remaining = [];
  let roomsPruned = 0;

  for (const roomDocs of byRoom.values()) {
    if (roomDocs.length <= maxPerRoom) {
      remaining.push(...roomDocs);
      continue;
    }
    roomsPruned += 1;
    roomDocs.sort(compareOldestRoomDocFirst);
    const excess = roomDocs.length - maxPerRoom;
    for (let i = 0; i < excess; i++) {
      toDelete.push(roomDocs[i]);
    }
    for (let i = excess; i < roomDocs.length; i++) {
      remaining.push(roomDocs[i]);
    }
  }

  if (remaining.length > maxTotal) {
    remaining.sort(compareOldestRoomDocFirst);
    const excess = remaining.length - totalPruneMark(maxTotal);
    for (let i = 0; i < excess; i++) {
      toDelete.push(remaining[i]);
    }
  }

  return { toDelete, roomsPruned };
}

const ROOM_PRUNE_FIELDS = ["roomId", "createdAt", "updatedAt"];

// Only timestamp fields can match this lower bound (crux#603, crux#683).
function timestampFilter(fieldPath) {
  return {
    fieldFilter: {
      field: { fieldPath },
      op: "GREATER_THAN_OR_EQUAL",
      value: { timestampValue: "0001-01-01T00:00:00Z" },
    },
  };
}

const OLDEST_FIRST = [
  { field: { fieldPath: "createdAt" }, direction: "ASCENDING" },
  { field: { fieldPath: "__name__" }, direction: "ASCENDING" },
];

function roomIdEquals(roomId) {
  return {
    fieldFilter: {
      field: { fieldPath: "roomId" },
      op: "EQUAL",
      value: { stringValue: roomId },
    },
  };
}

function allOf(...filters) {
  const present = filters.filter(Boolean);
  if (present.length === 0) return undefined;
  if (present.length === 1) return present[0];
  return { compositeFilter: { op: "AND", filters: present } };
}

/**
 * Reads the `limit` oldest of the `count` documents `where` finds, by createdAt, so a prune reads what
 * it deletes and not the rest (crux#603). Returns undefined where it cannot order them as
 * compareOldestRoomDocFirst does: a document without a timestamp createdAt, or a missing index
 * (FAILED_PRECONDITION, as live Firestore answers one), so the caller reads them all as before.
 */
async function readOldest(endpoint, parent, collectionId, where, count, limit) {
  const timed = allOf(where, timestampFilter("createdAt"));
  try {
    const timedCount = await firestoreCountDocs(endpoint, parent, collectionId, timed);
    if (timedCount !== count) return undefined;
    const docs = await firestoreRunQueryDocs(endpoint, parent, collectionId, timed, ROOM_PRUNE_FIELDS, {
      orderBy: OLDEST_FIRST,
      limit,
    });
    return docs.map(toRoomPruneEntry);
  } catch (err) {
    if (err?.code === "FAILED_PRECONDITION") return undefined;
    throw err;
  }
}

/**
 * Names every room of the collection, one document read for each, where that costs less than
 * listing them all: each room is then counted. Undefined where listing is as cheap, or a roomId is
 * not a string, as toRoomPruneEntry groups those under "" (crux#603).
 */
async function readRoomIds(endpoint, parent, collectionId, totalCount) {
  const rooms = [];
  let after;
  while (true) {
    // A room costs a read to find and one to count: listing reads totalCount.
    if ((rooms.length + 1) * 2 > totalCount) return undefined;
    const docs = await firestoreRunQueryDocs(endpoint, parent, collectionId, undefined, ["roomId"], {
      orderBy: [{ field: { fieldPath: "roomId" }, direction: "ASCENDING" }],
      ...(after !== undefined
        ? { startAt: { values: [{ stringValue: after }], before: false } }
        : {}),
      limit: 1,
    });
    if (docs.length === 0) return rooms;
    const roomId = docs[0].fields.roomId;
    if (typeof roomId !== "string") return undefined;
    rooms.push(roomId);
    after = roomId;
  }
}

async function deleteRoomDocs(endpoint, docs) {
  for (let i = 0; i < docs.length; i += MAX_BATCH_WRITES) {
    const batch = docs.slice(i, i + MAX_BATCH_WRITES).map((d) => ({ delete: d.name }));
    await firestoreCommit(endpoint, batch);
  }
}

/**
 * Bounds collection history by deleting oldest entries beyond `maxPerRoom` (default 200) per room
 * and, once the entire collection is over `maxTotal` (default 2000), down to 90% of it, so the
 * next tenth of `maxTotal` replies prune by COUNT alone (crux#604), plus optional `done` tasks
 * beyond `maxTasks` (default 100) in `tasksCollectionPath`. Reads by COUNT, and then only the
 * documents it deletes, with one read for each room where a room may be over (crux#603); it lists
 * the collection only where it cannot order by createdAt or that would read no more.
 */
export async function pruneRooms(options) {
  const endpoint = resolveEndpoint(options);
  const { cleanCol, collectionId, parent } = buildCollectionContext(
    endpoint,
    options.collectionPath,
  );
  const maxPerRoom = Math.max(0, Math.floor(options.maxPerRoom ?? DEFAULT_MAX_PER_ROOM));
  const maxTotal = Math.max(0, Math.floor(options.maxTotal ?? DEFAULT_MAX_TOTAL));
  const scopedRoomId =
    typeof options.roomId === "string" && options.roomId.trim() ? options.roomId.trim() : undefined;

  const deleted = [];
  let roomsPruned = 0;
  let totalBefore = 0;

  // Deletes as the whole list says, of what is there now.
  const pruneFromList = async () => {
    const listed = await firestoreListDocs(endpoint, cleanCol, ROOM_PRUNE_FIELDS);
    const docs = listed.map(toRoomPruneEntry);
    const found = collectRoomPrunes(docs, maxPerRoom, maxTotal);
    await deleteRoomDocs(endpoint, found.toDelete);
    deleted.push(...found.toDelete);
    roomsPruned += found.roomsPruned;
    return docs.length;
  };

  // The oldest beyond maxPerRoom in one room of roomCount, as compareOldestRoomDocFirst orders them.
  const pruneRoom = async (roomId, roomCount) => {
    const where = roomIdEquals(roomId);
    let oldest = await readOldest(
      endpoint,
      parent,
      collectionId,
      where,
      roomCount,
      roomCount - maxPerRoom,
    );
    let seen = roomCount;
    if (!oldest) {
      const roomDocs = (
        await firestoreRunQueryDocs(endpoint, parent, collectionId, where, ROOM_PRUNE_FIELDS)
      ).map(toRoomPruneEntry);
      roomDocs.sort(compareOldestRoomDocFirst);
      seen = roomDocs.length;
      oldest = roomDocs.slice(0, Math.max(0, roomDocs.length - maxPerRoom));
    }
    if (oldest.length > 0) {
      await deleteRoomDocs(endpoint, oldest);
      deleted.push(...oldest);
      roomsPruned += 1;
    }
    return seen;
  };

  // Every room, then the collection's total, as collectRoomPrunes judges a whole list.
  const pruneAll = async (totalCount) => {
    if (totalCount > maxPerRoom) {
      const roomIds = await readRoomIds(endpoint, parent, collectionId, totalCount);
      if (!roomIds) {
        await pruneFromList();
        return;
      }
      const counts = await Promise.all(
        roomIds.map((roomId) =>
          firestoreCountDocs(endpoint, parent, collectionId, roomIdEquals(roomId)),
        ),
      );
      const counted = counts.reduce((sum, n) => sum + n, 0);
      // Documents with no roomId join the "" room in collectRoomPrunes.
      const roomless = totalCount - counted;
      const emptyRoom = roomIds.indexOf("");
      if (roomless > 0 && roomless + (emptyRoom >= 0 ? counts[emptyRoom] : 0) > maxPerRoom) {
        await pruneFromList();
        return;
      }
      for (let i = 0; i < roomIds.length; i++) {
        if (counts[i] > maxPerRoom) {
          await pruneRoom(roomIds[i], counts[i]);
        }
      }
    }
    const remaining = totalCount - deleted.length;
    if (remaining > maxTotal) {
      const oldest = await readOldest(
        endpoint,
        parent,
        collectionId,
        undefined,
        remaining,
        remaining - totalPruneMark(maxTotal),
      );
      if (!oldest) {
        await pruneFromList();
        return;
      }
      await deleteRoomDocs(endpoint, oldest);
      deleted.push(...oldest);
    }
  };

  if (scopedRoomId) {
    const [roomCount, totalCount] = await Promise.all([
      firestoreCountDocs(endpoint, parent, collectionId, roomIdEquals(scopedRoomId)),
      firestoreCountDocs(endpoint, parent, collectionId),
    ]);
    totalBefore = totalCount;
    const projectedRoomExcess = Math.max(0, roomCount - maxPerRoom);
    if (totalCount - projectedRoomExcess > maxTotal) {
      await pruneAll(totalCount);
    } else if (projectedRoomExcess > 0) {
      const seen = await pruneRoom(scopedRoomId, roomCount);
      totalBefore = Math.max(totalCount, seen);
    }
  } else {
    const totalCount = await firestoreCountDocs(endpoint, parent, collectionId);
    totalBefore = totalCount;
    if (totalCount > maxPerRoom || totalCount > maxTotal) {
      await pruneAll(totalCount);
    }
  }

  let tasksPruned;
  if (typeof options.tasksCollectionPath === "string" && options.tasksCollectionPath.trim()) {
    const cleanTasksCol = cleanCollectionPath(options.tasksCollectionPath);
    const maxTasks = Math.max(0, Math.floor(options.maxTasks ?? DEFAULT_MAX_TASKS));
    tasksPruned = await pruneTasksCollection(endpoint, cleanTasksCol, maxTasks);
  }

  return {
    deleted: deleted.length,
    deletedIds: deleted.map((d) => d.id),
    totalBefore,
    totalAfter: Math.max(0, totalBefore - deleted.length),
    roomsPruned,
    ...(tasksPruned
      ? { tasksDeleted: tasksPruned.deleted, tasksDeletedIds: tasksPruned.deletedIds }
      : {}),
  };
}

export {
  firestoreListDocs,
  pruneTasksCollection,
};
