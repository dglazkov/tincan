// arch: none — emulator-backed test that the collab command line reads only what its work needs (crux#603):
// a prune reads what it deletes, a wait reads what it emits, and a run of progress writes reads its handoff once.

import assert from "node:assert/strict";
import { after, before, beforeEach, describe, it } from "node:test";
import { PassThrough } from "node:stream";
import { type ProgressEvent, consumeProgress, pruneRooms, replyHandoff, waitHandoffs } from "./collab-cli.mjs";
import { type RulesTestEnv, createRulesTestEnv } from "./rules-test.mjs";
import { TASKS_COLLECTION, expectedPrunes } from "./collab-setup.test.mts";

const PROJECT_ID = "collab-reads-test";
const COLLECTION = "collab_rooms";

const RULES = `rules_version = '2';
service cloud.firestore {
  match /databases/{database}/documents {
    match /{document=**} {
      allow read: if true;
      allow write: if false;
    }
  }
}
`;

interface Seed {
  id: string;
  roomId?: string;
  authorKind?: string;
  state?: string;
  createdAt?: Date;
}

async function seedBatch<T extends { id: string }>(
  env: RulesTestEnv, collection: string, docs: T[], encode: (d: T) => Record<string, unknown>,
): Promise<void> {
  const dbBase = `projects/${env.projectId}/databases/(default)/documents`;
  for (let i = 0; i < docs.length; i += 500) {
    const writes = docs.slice(i, i + 500).map((d) => ({
      update: { name: `${dbBase}/${collection}/${d.id}`, fields: encode(d) },
    }));
    const res = await fetch(`http://${env.firestoreHost}/v1/${dbBase}:commit`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Authorization: "Bearer owner" },
      body: JSON.stringify({ writes }),
    });
    if (!res.ok) throw new Error(`seed failed: HTTP ${res.status} ${await res.text()}`);
  }
}

function seed(env: RulesTestEnv, docs: Seed[]) {
  return seedBatch(env, COLLECTION, docs, (d) => ({
    authorKind: { stringValue: d.authorKind ?? "person" },
    state: { stringValue: d.state ?? "done" },
    text: { stringValue: `msg ${d.id}` },
    ...(d.roomId !== undefined ? { roomId: { stringValue: d.roomId } } : {}),
    ...(d.createdAt ? { createdAt: { timestampValue: d.createdAt.toISOString() } } : {}),
  }));
}

/**
 * Count responses locally, apart from requests. A lookup can miss, and a COUNT returns no documents.
 */
function readCounter(refuse?: (body: string) => boolean) {
  const counts = {
    docsRead: 0,
    gets: 0,
    lists: 0,
    queries: 0,
    queryBytes: 0,
    aggregates: 0,
    commits: 0,
    updates: 0,
    deleted: [] as string[],
    listened: 0,
  };
  let listenText = "";
  const fetchFn: typeof globalThis.fetch = async (url, init) => {
    const parsed = new URL(String(url));
    const path = parsed.pathname;
    const method = init?.method ?? "GET";
    const body = typeof init?.body === "string" ? init.body : "";
    if (refuse?.(body)) {
      return new Response(
        JSON.stringify({ error: { code: 400, message: "The query requires an index.", status: "FAILED_PRECONDITION" } }),
        { status: 400, headers: { "Content-Type": "application/json" } },
      );
    }
    const res = await globalThis.fetch(url, init);
    if (path.includes("/Listen/channel") && method === "GET" && res.body) {
      const decoder = new TextDecoder();
      const counted = res.body.pipeThrough(
        new TransformStream<Uint8Array, Uint8Array>({
          transform(chunk, controller) {
            listenText += decoder.decode(chunk, { stream: true });
            counts.listened = listenText.split('"documentChange"').length - 1;
            controller.enqueue(chunk);
          },
        }),
      );
      return new Response(counted, { status: res.status, headers: res.headers });
    }
    if (path.includes("/Listen/channel")) return res;
    if (path.endsWith(":commit")) {
      counts.commits += 1;
      if (res.ok) {
        for (const write of JSON.parse(body).writes) {
          if (write.update) counts.updates += 1;
          if (write.delete) counts.deleted.push(write.delete.split("/").pop());
        }
      }
      return res;
    }
    if (path.endsWith(":runAggregationQuery")) {
      counts.aggregates += 1;
      return res;
    }
    const list = [COLLECTION, TASKS_COLLECTION].some((col) => path.endsWith(`/documents/${col}`));
    if (method === "GET" && !list) counts.gets += 1;
    if (!res.ok) return res;
    const text = await res.clone().text();
    const json = JSON.parse(text);
    if (path.endsWith(":runQuery")) {
      counts.queries += 1;
      counts.queryBytes += Buffer.byteLength(text);
      counts.docsRead += (json as Array<{ document?: unknown }>).filter((row) => row.document).length;
    } else if (method === "GET" && list) {
      counts.lists += 1;
      counts.docsRead += (json.documents ?? []).length;
    } else if (method === "GET") {
      counts.docsRead += 1;
    }
    return res;
  };
  return { counts, fetch: fetchFn };
}

async function until(pred: () => boolean, label: string): Promise<void> {
  const deadline = Date.now() + 10_000;
  while (!pred()) {
    if (Date.now() > deadline) throw new Error(`Timed out waiting for ${label}`);
    await new Promise((r) => setTimeout(r, 10));
  }
}

describe("the collab command line reads only what its work needs (crux#603)", () => {
  let env: RulesTestEnv;
  const baseMs = Date.parse("2026-01-01T00:00:00.000Z");

  before(async () => {
    env = await createRulesTestEnv({ projectId: PROJECT_ID, firestoreRules: RULES });
  });

  beforeEach(async () => {
    await env.clear();
  });

  after(async () => {
    await env?.close();
  });

  const closed = (issue: number) => new Date(baseMs + issue * 1_000).toISOString();
  const ids = (n: number, first = 1) => Array.from({ length: n }, (_, i) => String(first + i));
  const seedDone = (n: number) => seedBatch(env, TASKS_COLLECTION, ids(n).map((id) => ({ id })), ({ id }) => ({
    status: { stringValue: "done" },
    closedAt: { timestampValue: closed(Number(id)) },
  }));

  for (const limit of [10, 100, 250]) {
    it(`ten completions at ${limit} read at most two tasks per deletion (crux#683)`, async (t) => {
      await seedDone(limit);
      const spy = readCounter();
      const errors: unknown[] = [];
      const input = new PassThrough();
      for (let issue = limit + 1; issue <= limit + 10; issue++) {
        input.write(`${JSON.stringify({ type: "task", at: closed(issue), task: { issue, status: "done" } })}\n`);
      }
      input.end();
      const stats = await consumeProgress({
        host: env.firestoreHost, projectId: PROJECT_ID, collectionPath: COLLECTION, tasksCollectionPath: TASKS_COLLECTION,
        ...(limit === 100 ? {} : { maxTasks: limit }),
        input, fetch: spy.fetch, onError: (err) => errors.push(err),
      });
      const { counts } = spy;
      t.diagnostic(JSON.stringify(counts));
      assert.deepEqual(errors, []);
      assert.equal(stats.tasksWritten, 10);
      assert.equal(stats.tasksPruned, 10);
      assert.equal(counts.updates, 10);
      assert.deepEqual(counts.deleted, ids(10));
      const kept = await env.owner().listDocs(TASKS_COLLECTION);
      assert.deepEqual(kept.map((doc) => doc.id).sort(), ids(limit, 11).sort());
      assert.equal(counts.gets, 10);
      assert.equal(counts.lists, 0);
      assert.ok(counts.docsRead <= 2 * stats.tasksPruned, `${counts.docsRead} documents for 10 deletions`);
    });
  }

  const pruneTasks = (maxTasks: number, fetch = globalThis.fetch) => pruneRooms({
    host: env.firestoreHost, projectId: PROJECT_ID, collectionPath: COLLECTION,
    tasksCollectionPath: TASKS_COLLECTION, maxTasks, fetch,
  });

  for (const excess of [1, 7, 501]) {
    it(`keeps ten tasks with ${excess} to delete, reading at most one extra per batch`, async () => {
      await seedDone(10 + excess);
      const spy = readCounter();
      const pruned = await pruneTasks(10, spy.fetch);
      assert.deepEqual(pruned.tasksDeletedIds, ids(excess));
      assert.ok(spy.counts.docsRead <= excess + Math.ceil(excess / 500), JSON.stringify(spy.counts));
      assert.equal((await env.owner().listDocs(TASKS_COLLECTION)).length, 10);
    });
  }

  it("breaks a tie at the cutoff by task number, including numbers outside the ordered result", async () => {
    await seedDone(7);
    const owner = env.owner();
    for (const id of ["2", "10", "11"]) {
      await owner.setDoc(`${TASKS_COLLECTION}/${id}`, { status: "done", closedAt: new Date(baseMs) });
    }
    assert.deepEqual((await pruneTasks(8)).tasksDeletedIds, ["2"]);
    assert.deepEqual((await pruneTasks(6)).tasksDeletedIds, ["10", "11"]);
  });

  it("orders old tasks by a missing date's fallback and by dates stored as text", async () => {
    await seedDone(10);
    const owner = env.owner();
    await owner.setDoc(`${TASKS_COLLECTION}/old`, { status: "done", updatedAt: new Date(baseMs - 1000) });
    await owner.setDoc(`${TASKS_COLLECTION}/text`, { status: "done", closedAt: closed(0) });
    await owner.setDoc(`${TASKS_COLLECTION}/open`, { status: "running", closedAt: new Date(baseMs - 2000) });
    assert.deepEqual((await pruneTasks(9)).tasksDeletedIds, ["old", "text", "1"]);
    assert.equal((await owner.getDoc(`${TASKS_COLLECTION}/open`))?.status, "running");
  });

  for (const refused of ["orderBy", "structuredAggregationQuery"]) {
    it(`keeps the newest tasks without the index for ${refused}`, async () => {
      await seedDone(12);
      const spy = readCounter((body) => body.includes('"closedAt"') && body.includes(`"${refused}"`));
      assert.deepEqual((await pruneTasks(10, spy.fetch)).tasksDeletedIds, ["1", "2"]);
      assert.ok(spy.counts.docsRead >= 12, "reads all done tasks when the index is missing");
    });
  }

  it("discards a stale count when another writer removes a task before selection", async () => {
    await seedDone(11);
    let changed = false;
    const result = await pruneTasks(10, async (url, init) => {
      if (!changed && String(url).endsWith(":runQuery")) {
        changed = true;
        await env.owner().deleteDoc(`${TASKS_COLLECTION}/11`);
      }
      return fetch(url, init);
    });
    assert.ok(changed);
    assert.deepEqual(result.tasksDeletedIds, []);
    assert.equal((await env.owner().listDocs(TASKS_COLLECTION)).length, 10);
  });

  it("notices an undated addition even when the ordered count still matches the first count", async () => {
    await seedDone(11);
    let added = false;
    const result = await pruneTasks(10, async (url, init) => {
      if (!added && String(url).endsWith(":runQuery")) {
        added = true;
        await env.owner().setDoc(`${TASKS_COLLECTION}/old`, { status: "done", updatedAt: new Date(baseMs) });
      }
      return fetch(url, init);
    });
    assert.deepEqual(result.tasksDeletedIds, ["old", "1"]);
  });

  it("selects again after a conflict at commit without counting the refused deletion", async () => {
    await seedDone(11);
    let refused = false;
    const result = await pruneTasks(10, async (url, init) => {
      if (!refused && String(url).endsWith(":commit")) {
        refused = true;
        return new Response(JSON.stringify({ error: { status: "ABORTED" } }), { status: 409 });
      }
      return fetch(url, init);
    });
    assert.ok(refused);
    assert.deepEqual(result.tasksDeletedIds, ["1"]);
    assert.equal((await env.owner().listDocs(TASKS_COLLECTION)).length, 10);
  });

  it("rechecks a reopened task before deleting from the full list", async () => {
    await seedDone(3);
    const path = `${TASKS_COLLECTION}/1`;
    let changed = false;
    const result = await pruneTasks(1, async (url, init) => {
      if (!changed && String(url).endsWith(":commit")) {
        changed = true;
        await env.owner().updateDoc(path, { status: "running" });
      }
      return fetch(url, init);
    });
    assert.deepEqual(result.tasksDeletedIds, ["2"]);
    assert.equal((await env.owner().getDoc(path))?.status, "running");
  });

  it("reuses the snapshot even when it prunes a task it just closed offline", async () => {
    await env.owner().setDoc(`${TASKS_COLLECTION}/1`, { status: "waiting" });
    const spy = readCounter();
    const input = new PassThrough();
    input.end(JSON.stringify({ type: "tasks", tasks: [] }));
    const stats = await consumeProgress({
      host: env.firestoreHost, projectId: PROJECT_ID, collectionPath: COLLECTION,
      tasksCollectionPath: TASKS_COLLECTION, input, fetch: spy.fetch, maxTasks: 0,
    });
    assert.equal(stats.tasksReconciled, 1);
    assert.equal(stats.tasksPruned, 1);
    assert.equal(spy.counts.lists, 1);
    assert.equal(spy.counts.queries, 0);
    assert.equal(spy.counts.gets, 0);
    assert.equal(spy.counts.commits, 2);
  });

  it("a prune with no room and 300 documents in 3 rooms under their limits lists none", async () => {
    const docs: Seed[] = [];
    for (let i = 0; i < 300; i++) {
      docs.push({ id: `d-${String(i).padStart(3, "0")}`, roomId: `room-${i % 3}`, createdAt: new Date(baseMs + i * 1_000) });
    }
    await seed(env, docs);

    const spy = readCounter();
    const res = await pruneRooms({ host: env.firestoreHost, projectId: PROJECT_ID, collectionPath: COLLECTION, fetch: spy.fetch });
    assert.equal(res.deleted, 0);
    assert.equal(res.totalBefore, 300);
    assert.equal(spy.counts.lists, 0, "nothing over a limit lists nothing");
    assert.equal(spy.counts.commits, 0);
    // One document names each room; the counts read none.
    assert.equal(spy.counts.docsRead, 3, JSON.stringify(spy.counts));
  });

  it("a prune deletes what the whole list judged, reading only those it deletes and a document for each room", async () => {
    // Room a is over 200; the total is over 400 once it is pruned, and goes down to 360. Ties on createdAt break by id.
    const docs: Seed[] = [];
    const rooms: Array<[string, number]> = [["a", 230], ["b", 150], ["c", 140]];
    let seq = 0;
    for (const [roomId, n] of rooms) {
      for (let i = 0; i < n; i++, seq++) {
        docs.push({
          id: `${roomId}-${String(i).padStart(3, "0")}`,
          roomId,
          createdAt: new Date(baseMs + ((seq * 7919) % 520) * 1_000 - (i % 5 === 0 ? 1_000 : 0)),
        });
      }
    }
    await seed(env, docs);
    const expected = expectedPrunes(docs, 200, 400);
    assert.equal(expected.length, 160);

    const spy = readCounter();
    const res = await pruneRooms({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      maxTotal: 400,
      fetch: spy.fetch,
    });
    assert.deepEqual([...res.deletedIds].sort(), expected);
    assert.equal(res.roomsPruned, 1);
    assert.equal(res.totalAfter, docs.length - expected.length);
    assert.equal(spy.counts.lists, 0);
    assert.equal(spy.counts.docsRead, 3 + expected.length, JSON.stringify(spy.counts));
    assert.equal((await env.owner().listDocs(COLLECTION)).length, docs.length - expected.length);
  });

  it("ten replies in a row at the cap: the first trims to 1,800, reading a document per room and those it deletes; the next nine read none (crux#604)", async () => {
    // 2,000 messages in 20 rooms of 100, each under its room's limit of 200: the collection is at its cap.
    const docs: Seed[] = [];
    for (let i = 0; i < 2000; i++) {
      docs.push({ id: `m-${String(i).padStart(4, "0")}`, roomId: `room-${i % 20}`, createdAt: new Date(baseMs + i * 1_000) });
    }
    await seed(env, docs);
    // What the first reply's prune deletes: the seeds and that reply, which is newer than every seed.
    const judged: Seed[] = [...docs, { id: "reply-0", roomId: "room-0" }];
    const expected = expectedPrunes(judged, 200, 2000);

    const reads: number[] = [];
    const deletes: number[] = [];
    for (let n = 0; n < 10; n++) {
      const spy = readCounter();
      const res = await replyHandoff({
        host: env.firestoreHost,
        projectId: PROJECT_ID,
        collectionPath: COLLECTION,
        roomId: "room-0",
        replyId: `reply-${n}`,
        text: `reply ${n}`,
        fetch: spy.fetch,
      });
      assert.equal(spy.counts.lists, 0, `reply ${n} lists nothing`);
      reads.push(spy.counts.docsRead);
      deletes.push(res.pruned?.deleted ?? -1);
      if (n === 0) {
        assert.equal(res.pruned?.totalBefore, 2001);
        assert.equal(res.pruned?.totalAfter, judged.length - expected.length);
        // The oldest, all seeds: each reply's createdAt is the server's time, after every seed's.
        assert.deepEqual([...(res.pruned?.deletedIds ?? [])].sort(), expected);
      }
    }
    // The first reads a document naming each of 20 rooms, and those it deletes; the rest count, and read none.
    assert.deepEqual(reads, [20 + expected.length, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert.deepEqual(deletes, [expected.length, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert.equal((await env.owner().listDocs(COLLECTION)).length, judged.length - expected.length + 9);
  });

  it("a prune that cannot order by createdAt reads the whole list, and deletes the same", async () => {
    const docs: Seed[] = [];
    for (let i = 0; i < 205; i++) {
      docs.push({ id: `x-${String(i).padStart(3, "0")}`, roomId: "x", createdAt: new Date(baseMs + i * 1_000) });
    }
    // Its createTime, now, is newer than every createdAt: it is kept.
    docs.push({ id: "x-none", roomId: "x" });
    await seed(env, docs);
    const expected = expectedPrunes(docs, 200, 2000);
    assert.equal(expected.length, 6);

    const spy = readCounter();
    const res = await pruneRooms({ host: env.firestoreHost, projectId: PROJECT_ID, collectionPath: COLLECTION, roomId: "x", fetch: spy.fetch });
    assert.deepEqual([...res.deletedIds].sort(), expected);
    assert.equal(spy.counts.docsRead, 206, "the room is read whole, as before");
  });

  it("a prune whose ordered query lacks an index reads as before, and deletes the same", async () => {
    const docs: Seed[] = [];
    for (let i = 0; i < 2010; i++) {
      docs.push({ id: `y-${String(i).padStart(4, "0")}`, roomId: `y${i % 20}`, createdAt: new Date(baseMs + i * 1_000) });
    }
    await seed(env, docs);
    const expected = expectedPrunes(docs, 200, 2000);
    assert.equal(expected.length, 210);

    // Live Firestore answers a query it has no index for with FAILED_PRECONDITION.
    const spy = readCounter((body) => body.includes('"createdAt"') && body.includes('"orderBy"'));
    const res = await pruneRooms({ host: env.firestoreHost, projectId: PROJECT_ID, collectionPath: COLLECTION, roomId: "y3", fetch: spy.fetch });
    assert.deepEqual([...res.deletedIds].sort(), expected);
    assert.ok(spy.counts.lists > 0, "the whole list, in pages");
    assert.equal(spy.counts.docsRead, 20 + 2010, "a document names each of 20 rooms, then the list");
  });

  it("a wait with 300 done documents and 2 pending reads the 2, and no write it does not emit", async () => {
    const docs: Seed[] = [];
    for (let i = 0; i < 300; i++) {
      docs.push({
        id: `done-${String(i).padStart(3, "0")}`,
        roomId: `room-${i % 3}`,
        authorKind: i % 2 === 0 ? "person" : "agent",
        state: i % 10 === 0 ? "noted" : "done",
        createdAt: new Date(baseMs + i * 1_000),
      });
    }
    docs.push({ id: "p-1", roomId: "room-0", state: "pending", createdAt: new Date(baseMs + 400_000) });
    docs.push({ id: "p-2", roomId: "room-1", state: "pending", createdAt: new Date(baseMs + 401_000) });
    await seed(env, docs);

    const spy = readCounter();
    const controller = new AbortController();
    const stream = waitHandoffs({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      stream: true,
      signal: controller.signal,
      fetch: spy.fetch,
    }) as AsyncGenerator<{ id: string }>;
    try {
      const first = await stream.next();
      const second = await stream.next();
      assert.deepEqual([first.value?.id, second.value?.id].sort(), ["p-1", "p-2"]);
      assert.equal(spy.counts.listened, 2, "the listen read the 2 pending alone");

      // Replies and notes written while it waits are not its. This emulator, as Google's, answers a commit to
      // the collection with RESET and the query's documents again: the 3 pending, not the 300 others. Live
      // Firestore sends the one changed.
      await seed(env, [
        { id: "reply-1", roomId: "room-0", authorKind: "agent", state: "done" },
        { id: "note-1", roomId: "room-0", state: "noted" },
        { id: "p-3", roomId: "room-2", state: "pending" },
      ]);
      const third = await stream.next();
      assert.equal(third.value?.id, "p-3");
      assert.equal(spy.counts.listened, 2 + 3);
    } finally {
      controller.abort();
      await stream.return(undefined);
    }
  });

  it("fills missing details once for a task alone or in a list, reading each task once per update", async () => {
    const owner = env.owner();
    const path = `${TASKS_COLLECTION}/7`;
    const initial = { issue: 7, status: "running", roomId: "Lyra", targetSlug: "pine" };
    const task = { issue: 7, status: "running" };
    const snapshot = { type: "tasks", tasks: [task] };
    const send = async (event: ProgressEvent, writes: number) => {
      const spy = readCounter();
      const errors: unknown[] = [];
      const input = new PassThrough();
      input.end(JSON.stringify(event));
      const stats = await consumeProgress({
        host: env.firestoreHost,
        projectId: PROJECT_ID,
        collectionPath: COLLECTION,
        tasksCollectionPath: TASKS_COLLECTION,
        input,
        fetch: spy.fetch,
        fillMissingTaskMeta: true,
        resolveTaskMeta: () => ({ roomId: "elsewhere", targetSlug: "oak", targetLabel: "Pine branch" }),
        onError: (err) => errors.push(err),
      });
      assert.deepEqual(errors, []);
      assert.equal(stats.tasksWritten, writes);
      assert.equal(stats.writesCommitted, writes);
      assert.equal(spy.counts.commits, writes);
      assert.equal(spy.counts.lists, event.type === "tasks" ? 1 : 0);
      assert.equal(spy.counts.gets, event.type === "task" ? 1 : 0);
      assert.equal(spy.counts.docsRead, 1);
      assert.equal(spy.counts.queries, 0);
      assert.equal(spy.counts.aggregates, 0);
      const saved = await owner.getDoc(path);
      assert.ok(saved?.updatedAt);
      const { updatedAt, ...fields } = saved;
      return fields;
    };

    await owner.setDoc(path, initial);
    const alone = await send({ type: "task", task }, 1);
    assert.deepEqual(alone, { ...initial, targetLabel: "Pine branch" });
    await owner.setDoc(path, initial);
    assert.deepEqual(await send(snapshot, 1), alone);
    assert.deepEqual(await send(snapshot, 0), alone);

    // The second entry must see the first write in list order. Against the original record it would do nothing.
    const resumed = { type: "tasks", tasks: [{ ...task, status: "waiting" }, task] };
    assert.deepEqual(await send(resumed, 2), alone);
  });

  it("ten progress writes to one handoff read it once, and a stale write is still refused", async () => {
    await seed(env, [{ id: "h-1", roomId: "room-0", state: "pending", createdAt: new Date(baseMs) }]);
    const spy = readCounter();
    const input = new PassThrough();
    let nowMs = baseMs + 60_000;
    const errors: unknown[] = [];
    const running = consumeProgress({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      input,
      throttleMs: 0,
      now: () => nowMs,
      fetch: spy.fetch,
      onError: (err) => errors.push(err),
    });
    for (let i = 0; i < 10; i++) {
      nowMs += 1_000;
      input.write(`${JSON.stringify({ type: "step", at: new Date(nowMs).toISOString(), event_ids: ["h-1"], agent: "codex", words: `step ${i}` })}\n`);
    }
    await until(() => spy.counts.commits === 10, "10 progress commits");
    const mid = await env.owner().getDoc(`${COLLECTION}/h-1`);
    assert.equal(mid?.progressStep, "step 9");
    assert.equal(mid?.state, "claimed");
    assert.equal(spy.counts.gets, 1, "ten writes read the handoff once");

    // Another writer marks it done: the next progress write, made against the updateTime it knew, is refused.
    await replyHandoff({ host: env.firestoreHost, projectId: PROJECT_ID, collectionPath: COLLECTION, handoffId: "h-1", text: "done", prune: false });
    input.write(`${JSON.stringify({ type: "step", event_ids: ["h-1"], agent: "codex", words: "late step" })}\n`);
    input.end();
    const stats = await running;

    assert.deepEqual(errors, []);
    assert.equal(stats.writesCommitted, 10);
    assert.equal(stats.handoffsProtected, 1, "the done handoff stays protected");
    assert.equal(spy.counts.commits, 11, "the stale write was sent and refused");
    assert.equal(spy.counts.gets, 2, "read again only once a write was refused");
    const done = await env.owner().getDoc(`${COLLECTION}/h-1`);
    assert.equal(done?.state, "done");
    assert.equal(done?.progressStep, undefined);
  });
});
