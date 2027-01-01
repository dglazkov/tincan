// arch: none — emulator-backed store-web collab tests, pruning rooms: the per-room and global limits, judged by
// expectedPrunes, and the COUNT-bounded scans.
// The shared setup and the prune rule are in collab-setup.test.mts (crux#618).

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { pruneRooms, replyHandoff } from "./collab-cli.mjs";
import {
  COLLECTION,
  PROJECT_ID,
  TASKS_COLLECTION,
  type SeedDoc,
  expectedPrunes,
  seedDocsBatch,
} from "./collab-setup.test.mts";
import { env } from "./collab-env.test.mts";

describe("store-web collab: prune", () => {
  it("prunes rooms at default 200 per-room and 2000 global limits", async () => {
    const baseMs = Date.parse("2026-11-27T00:00:00.000Z");

    // 1. Per-room pruning: 215 docs in one room -> bounded to newest 200.
    const perRoomDocs: SeedDoc[] = [];
    for (let i = 0; i < 215; i++) {
      perRoomDocs.push({
        id: `r1-${String(i).padStart(4, "0")}`,
        roomId: "RoomOverflow",
        authorKind: "person",
        state: i % 2 === 0 ? "pending" : "done",
        createdAt: new Date(baseMs + i * 1000),
      });
    }
    await seedDocsBatch(env, perRoomDocs);

    // What the rule deletes: the oldest past the room's limit of 200.
    const roomExpected = expectedPrunes(perRoomDocs, 200, 2000);
    const roomKept = perRoomDocs.map((d) => d.id).filter((id) => !roomExpected.includes(id));

    const roomPrune = await pruneRooms({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
    });
    assert.equal(roomPrune.totalBefore, 215);
    assert.equal(roomPrune.deleted, roomExpected.length);
    assert.equal(roomPrune.totalAfter, perRoomDocs.length - roomExpected.length);
    assert.equal(roomPrune.roomsPruned, 1);
    assert.ok(roomExpected.length > 0, "the room is over its limit");
    assert.deepEqual([...roomPrune.deletedIds].sort(), roomExpected);

    const remainingRoomDocs = await env.owner().listDocs(COLLECTION);
    assert.equal(remainingRoomDocs.length, roomKept.length);
    assert.equal(
      remainingRoomDocs.some((d) => d.id === roomExpected[0] || d.id === roomExpected[roomExpected.length - 1]),
      false,
      "the oldest docs past the room's limit must be pruned",
    );
    assert.equal(
      remainingRoomDocs.some((d) => d.id === roomKept[0]),
      true,
      "the newest docs, up to the room's limit, must remain",
    );

    // 2. Global pruning: clear and seed 2080 docs across 16 rooms (130 each, all < 200/room).
    await env.clearFirestore();
    const globalDocs: SeedDoc[] = [];
    for (let roomIdx = 0; roomIdx < 16; roomIdx++) {
      const roomId = `room-${String(roomIdx).padStart(2, "0")}`;
      for (let i = 0; i < 130; i++) {
        const seq = roomIdx * 130 + i;
        globalDocs.push({
          id: `g-${String(seq).padStart(4, "0")}`,
          roomId,
          authorKind: i % 3 === 0 ? "person" : "agent",
          state: i % 3 === 0 ? "pending" : "done",
          createdAt: new Date(baseMs + seq * 1000),
        });
      }
    }
    await seedDocsBatch(env, globalDocs);

    // What the rule deletes: over the cap of 2000, the oldest, down to the share of it a prune keeps.
    const globalExpected = expectedPrunes(globalDocs, 200, 2000);
    const globalKept = globalDocs.map((d) => d.id).filter((id) => !globalExpected.includes(id));

    const globalPrune = await pruneRooms({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
    });
    assert.equal(globalPrune.totalBefore, 2080);
    // Over the cap of 2000, the collection is trimmed as expectedPrunes says (crux#604, crux#618).
    assert.equal(globalPrune.deleted, globalExpected.length);
    assert.equal(globalPrune.totalAfter, globalDocs.length - globalExpected.length);
    assert.equal(globalPrune.roomsPruned, 0, "no single room exceeded 200");
    assert.ok(globalExpected.length > 0, "the collection is over its cap");
    assert.deepEqual([...globalPrune.deletedIds].sort(), globalExpected);

    // The oldest docs, across rooms, were evicted first.
    const oldestDoc = await env.owner().getDoc(`${COLLECTION}/${globalExpected[0]}`);
    const boundaryOld = await env.owner().getDoc(`${COLLECTION}/${globalExpected[globalExpected.length - 1]}`);
    const boundaryKept = await env.owner().getDoc(`${COLLECTION}/${globalKept[0]}`);
    assert.equal(oldestDoc, undefined);
    assert.equal(boundaryOld, undefined);
    assert.ok(boundaryKept);

    // 3. replyHandoff automatically invokes pruneRooms when maxPerRoom is exceeded.
    await env.clearFirestore();
    await seedDocsBatch(env, [
      {
        id: "auto-1",
        roomId: "AutoRoom",
        authorKind: "person",
        state: "done",
        createdAt: new Date(baseMs + 1_000),
      },
      {
        id: "auto-2",
        roomId: "AutoRoom",
        authorKind: "agent",
        state: "done",
        createdAt: new Date(baseMs + 2_000),
      },
      {
        id: "auto-3",
        roomId: "AutoRoom",
        authorKind: "person",
        state: "pending",
        createdAt: new Date(baseMs + 3_000),
      },
    ]);

    const autoReply = await replyHandoff({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      handoffId: "auto-3",
      text: "Triggered prune",
      maxPerRoom: 3,
      maxTotal: 100,
    });
    assert.equal(autoReply.pruned?.deleted, 1);
    assert.equal(await env.owner().getDoc(`${COLLECTION}/auto-1`), undefined);
    assert.ok(await env.owner().getDoc(`${COLLECTION}/auto-2`));
    assert.ok(await env.owner().getDoc(`${COLLECTION}/auto-3`));
    assert.ok(await env.owner().getDoc(`${COLLECTION}/${autoReply.replyId}`));
  });

  it("bounds pruneRooms/replyHandoff scans via COUNT and scopes single-room overflow queries (emulator)", async () => {
    const baseMs = Date.parse("2026-12-07T00:00:00.000Z");
    const docs: SeedDoc[] = [];
    for (let i = 0; i < 25; i++) {
      docs.push({
        id: `ra-${String(i).padStart(2, "0")}`,
        roomId: "room-alpha",
        authorKind: i === 24 ? "person" : "agent",
        state: i === 24 ? "pending" : "done",
        createdAt: new Date(baseMs + i * 1_000),
      });
    }
    for (let i = 0; i < 20; i++) {
      docs.push({
        id: `rb-${String(i).padStart(2, "0")}`,
        roomId: "room-beta",
        authorKind: i === 19 ? "person" : "agent",
        state: i === 19 ? "pending" : "done",
        createdAt: new Date(baseMs + i * 1_000),
      });
    }
    await seedDocsBatch(env, docs);

    const owner = env.owner();
    await owner.setDoc(`${TASKS_COLLECTION}/1`, {
      issue: 1,
      status: "done",
      closedAt: new Date("2026-12-07T00:01:00Z"),
    });
    await owner.setDoc(`${TASKS_COLLECTION}/2`, {
      issue: 2,
      status: "done",
      closedAt: new Date("2026-12-07T00:02:00Z"),
    });

    const createSpy = () => {
      const counts = { aggregates: 0, queries: 0, lists: 0, gets: 0, commits: 0 };
      const spyFetch: typeof globalThis.fetch = async (url, init) => {
        const parsed = new URL(String(url));
        const path = parsed.pathname;
        if (path.endsWith(":runAggregationQuery")) counts.aggregates += 1;
        else if (path.endsWith(":runQuery")) counts.queries += 1;
        else if (path.endsWith(":commit")) counts.commits += 1;
        else if (
          (!init?.method || init.method === "GET") &&
          (path.endsWith(`/documents/${COLLECTION}`) || path.endsWith(`/documents/${TASKS_COLLECTION}`))
        ) {
          counts.lists += 1;
        } else if (!init?.method || init.method === "GET") {
          counts.gets += 1;
        }
        return globalThis.fetch(url, init);
      };
      return { counts, fetch: spyFetch };
    };

    // 1. Under maxPerRoom & maxTotal & maxTasks: O(1) COUNT aggregations only, 0 list/query scans.
    const spyUnder = createSpy();
    const underReply = await replyHandoff({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      handoffId: "rb-19",
      text: "Under limits reply",
      maxPerRoom: 50,
      maxTotal: 200,
      tasksCollectionPath: TASKS_COLLECTION,
      maxTasks: 10,
      fetch: spyUnder.fetch,
    });
    assert.equal(underReply.pruned?.deleted, 0);
    assert.equal(underReply.pruned?.totalBefore, 46);
    assert.equal(underReply.pruned?.totalAfter, 46);
    assert.equal(underReply.pruned?.tasksDeleted, 0);
    assert.equal(spyUnder.counts.lists, 0, "replyHandoff under limits must not list collection");
    assert.equal(spyUnder.counts.queries, 0, "replyHandoff under limits must not runQuery");
    assert.equal(spyUnder.counts.aggregates, 3, "room count + total count + done tasks count");
    assert.equal(spyUnder.counts.commits, 1, "only reply+handoff commit");

    // 2. Unscoped pruneRooms when total <= min(maxPerRoom, maxTotal): 1 COUNT, 0 list scans.
    const spyUnscopedUnder = createSpy();
    const unscopedRes = await pruneRooms({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      maxPerRoom: 50,
      maxTotal: 200,
      fetch: spyUnscopedUnder.fetch,
    });
    assert.equal(unscopedRes.deleted, 0);
    assert.equal(unscopedRes.totalBefore, 46);
    assert.equal(spyUnscopedUnder.counts.aggregates, 1);
    assert.equal(spyUnscopedUnder.counts.lists, 0);
    assert.equal(spyUnscopedUnder.counts.queries, 0);

    // 3. Only replied room exceeds maxPerRoom (26 > 22) while remaining total <= maxTotal (47 - 4 <= 200):
    // scopes query to room-alpha instead of scanning all rooms.
    const spyRoomOver = createSpy();
    const roomOverReply = await replyHandoff({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      handoffId: "ra-24",
      text: "Trigger single-room prune",
      maxPerRoom: 22,
      maxTotal: 200,
      fetch: spyRoomOver.fetch,
    });
    assert.equal(roomOverReply.pruned?.deleted, 4);
    assert.deepEqual(roomOverReply.pruned?.deletedIds, ["ra-00", "ra-01", "ra-02", "ra-03"]);
    assert.equal(roomOverReply.pruned?.roomsPruned, 1);
    assert.equal(roomOverReply.pruned?.totalBefore, 47);
    assert.equal(roomOverReply.pruned?.totalAfter, 43);
    assert.equal(spyRoomOver.counts.lists, 0, "single-room overflow must query roomId, not list all");
    assert.equal(spyRoomOver.counts.queries, 1, "must run exactly 1 scoped runQuery");
    // Room count, total count, and the room's createdAt count that lets it read the 4 oldest alone (crux#603).
    assert.equal(spyRoomOver.counts.aggregates, 3);
    assert.equal(await owner.getDoc(`${COLLECTION}/ra-00`), undefined);
    assert.ok(await owner.getDoc(`${COLLECTION}/ra-04`));
    assert.ok(await owner.getDoc(`${COLLECTION}/rb-00`), "other rooms stay untouched");
  });
});
