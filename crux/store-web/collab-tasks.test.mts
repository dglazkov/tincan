// arch: none — emulator-backed store-web collab tests, the task ledger: reconciling snapshots, pruning done tasks,
// filling missing task details, and skipping no-op writes.
// The shared setup and the prune rule are in collab-setup.test.mts (crux#618).

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { PassThrough } from "node:stream";
import { consumeProgress, pruneRooms } from "./collab-cli.mjs";
import { COLLECTION, PROJECT_ID, TASKS_COLLECTION } from "./collab-setup.test.mts";
import { env } from "./collab-env.test.mts";

describe("store-web collab: tasks", () => {
  it("reconciles tasks snapshot (deletes absent failed, closes absent open) and prunes oldest done tasks past maxTasks", async () => {
    const owner = env.owner();

    // Seed handoff and pre-existing tasks before startup snapshot.
    await owner.setDoc(`${COLLECTION}/h-snap`, {
      roomId: "Orin",
      authorKind: "person",
      state: "pending",
      text: "Snapshot handoff",
    });
    await owner.setDoc(`${TASKS_COLLECTION}/10`, {
      issue: 10,
      status: "failed",
      why: "Old failure",
    });
    await owner.setDoc(`${TASKS_COLLECTION}/11`, {
      issue: 11,
      status: "queued",
      title: "Offline queued",
    });
    await owner.setDoc(`${TASKS_COLLECTION}/12`, {
      issue: 12,
      status: "running",
      title: "Offline running",
    });
    await owner.setDoc(`${TASKS_COLLECTION}/13`, {
      issue: 13,
      status: "waiting",
      asking: "Which shader?",
      title: "Offline waiting",
    });
    // Seed 2 older done tasks; with 3 newly reconciled done tasks (11,12,13) and maxTasks=3,
    // oldest done tasks 1 and 2 must be pruned while open tasks stay untouched.
    await owner.setDoc(`${TASKS_COLLECTION}/1`, {
      issue: 1,
      status: "done",
      closedAt: new Date("2026-12-01T00:00:00Z"),
    });
    await owner.setDoc(`${TASKS_COLLECTION}/2`, {
      issue: 2,
      status: "done",
      closedAt: new Date("2026-12-02T00:00:00Z"),
    });

    const stream = new PassThrough();
    stream.write(
      `${JSON.stringify({
        type: "tasks",
        at: "2026-12-06T13:00:00.000Z",
        tasks: [
          {
            issue: 20,
            project: "reverie",
            title: "Active waiting task",
            status: "waiting",
            asking: "Approve palette?",
            event_ids: ["h-snap"],
          },
          {
            issue: 21,
            project: "reverie",
            title: "Open failed task",
            status: "failed",
            why: "Build failed",
          },
        ],
      })}\n`,
    );
    stream.end();

    const res = await consumeProgress({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      tasksCollectionPath: TASKS_COLLECTION,
      maxTasks: 3,
      input: stream,
    });
    assert.equal(res.tasksWritten, 2);
    assert.equal(res.tasksReconciled, 4);
    assert.equal(res.tasksPruned, 2);

    // Snapshot delegated h-snap.
    assert.equal((await owner.getDoc(`${COLLECTION}/h-snap`))?.state, "delegated");

    // Absent failed task #10 was deleted (never turned into done).
    assert.equal(await owner.getDoc(`${TASKS_COLLECTION}/10`), undefined);

    // Oldest done tasks #1 and #2 were pruned; #11, #12, #13 transitioned to done with offline outcome.
    assert.equal(await owner.getDoc(`${TASKS_COLLECTION}/1`), undefined);
    assert.equal(await owner.getDoc(`${TASKS_COLLECTION}/2`), undefined);
    for (const id of ["11", "12", "13"]) {
      const doc = await owner.getDoc(`${TASKS_COLLECTION}/${id}`);
      assert.equal(doc?.status, "done");
      assert.equal(doc?.outcome, "Finished while offline");
      assert.equal(doc?.asking, undefined);
      assert.ok(doc?.closedAt);
    }

    // Live open tasks #20 (waiting) and #21 (failed) remain untouched by pruning.
    const t20 = await owner.getDoc(`${TASKS_COLLECTION}/20`);
    assert.equal(t20?.status, "waiting");
    assert.equal(t20?.asking, "Approve palette?");
    const t21 = await owner.getDoc(`${TASKS_COLLECTION}/21`);
    assert.equal(t21?.status, "failed");
    assert.equal(t21?.why, "Build failed");

    // Closing #20 via incremental done event also triggers maxTasks pruning (keeps newest 3 done, open #21 untouched).
    const stream2 = new PassThrough();
    stream2.end(
      `${JSON.stringify({
        type: "task",
        at: "2026-12-06T13:05:00.000Z",
        task: { issue: 20, status: "done", outcome: "Approved" },
      })}\n`,
    );
    const res2 = await consumeProgress({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      tasksCollectionPath: TASKS_COLLECTION,
      maxTasks: 3,
      input: stream2,
    });
    assert.equal(res2.tasksPruned, 1);
    assert.equal(await owner.getDoc(`${TASKS_COLLECTION}/11`), undefined);
    assert.equal((await owner.getDoc(`${TASKS_COLLECTION}/20`))?.status, "done");
    assert.equal((await owner.getDoc(`${TASKS_COLLECTION}/21`))?.status, "failed");

    // pruneRooms({ tasksCollectionPath, maxTasks }) also prunes done tasks while keeping open tasks.
    const pruned = await pruneRooms({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      tasksCollectionPath: TASKS_COLLECTION,
      maxTasks: 1,
    });
    assert.equal(pruned.tasksDeleted, 2);
    assert.deepEqual(pruned.tasksDeletedIds, ["12", "13"]);
    assert.equal((await owner.getDoc(`${TASKS_COLLECTION}/20`))?.status, "done");
    assert.equal((await owner.getDoc(`${TASKS_COLLECTION}/21`))?.status, "failed");
  });

  it("fillMissingTaskMeta retries missing task details on later task and tasks updates without overwriting links (crux#588, emulator)", async () => {
    const owner = env.owner();
    const at = "2026-12-16T04:00:00.000Z";
    const task = (issue: number, extra: Record<string, unknown> = {}) => ({
      issue,
      project: "reverie",
      title: `Task ${issue}`,
      url: `https://nerd.glazkov.ai/#/p/reverie/${issue}`,
      status: "running",
      step: { kind: "read", words: "Reading", at },
      opened_at: at,
      ...extra,
    });
    const line = (event: Record<string, unknown>) => `${JSON.stringify({ at, ...event })}\n`;
    type Ctx = { existing?: Record<string, unknown> };
    const run = async (
      lines: string[],
      resolveTaskMeta: (t: Record<string, unknown>, ctx: Ctx) => unknown,
      fillMissingTaskMeta?: boolean,
    ) => {
      const errors: unknown[] = [];
      const input = new PassThrough();
      input.end(lines.join(""));
      const stats = await consumeProgress({
        host: env.firestoreHost,
        projectId: PROJECT_ID,
        collectionPath: COLLECTION,
        tasksCollectionPath: TASKS_COLLECTION,
        input,
        throttleMs: 0,
        now: () => Date.parse(at),
        resolveTaskMeta: resolveTaskMeta as never,
        ...(fillMissingTaskMeta === undefined ? {} : { fillMissingTaskMeta }),
        onError: (err) => errors.push(err),
      });
      return { stats, errors };
    };
    const expired = () => {
      throw new Error("sign-in expired");
    };
    // A product's resolver: skips linked tasks, and reads saved source message IDs when the update omits them.
    const calls: Ctx[] = [];
    const product = (t: Record<string, unknown>, ctx: Ctx) => {
      calls.push(ctx);
      if (ctx.existing?.roomId !== undefined) return undefined;
      const ids = (t.event_ids ?? ctx.existing?.eventIds ?? []) as string[];
      return ids.length ? { roomId: `room-of-${ids[0]}`, targetSlug: "pine" } : undefined;
    };

    // 1. The first lookup fails: progress still lands, without details.
    const first = await run([line({ type: "task", task: task(1, { event_ids: ["h-1"] }) })], expired, true);
    assert.equal(first.errors.length, 1);
    assert.equal(first.stats.tasksWritten, 1);
    assert.equal((await owner.getDoc(`${TASKS_COLLECTION}/1`))?.roomId, undefined);

    // 2. Without the opt-in, a later update never retries (current behavior for other callers).
    calls.length = 0;
    const off = await run([line({ type: "task", task: task(1) })], product);
    assert.equal(calls.length, 0);
    assert.equal(off.stats.tasksWritten, 0);
    assert.equal((await owner.getDoc(`${TASKS_COLLECTION}/1`))?.roomId, undefined);

    // 3. With it, unchanged progress that omits event_ids recovers the details from saved eventIds.
    const recovered = await run([line({ type: "task", task: task(1) })], product, true);
    assert.equal(calls.length, 1);
    assert.deepEqual(calls[0]!.existing?.eventIds, ["h-1"]);
    assert.equal(calls[0]!.existing?.stepWords, "Reading");
    assert.equal(recovered.stats.tasksWritten, 1, "details write even when progress is unchanged");
    const t1 = await owner.getDoc(`${TASKS_COLLECTION}/1`);
    assert.equal(t1?.roomId, "room-of-h-1");
    assert.equal(t1?.targetSlug, "pine");
    assert.equal(t1?.stepWords, "Reading");
    assert.equal(t1?.status, "running");

    // 4. A linked task with unchanged progress writes nothing, and a resolver's other answer never overwrites a link.
    calls.length = 0;
    const linked = await run([line({ type: "task", task: task(1, { event_ids: ["h-1"] }) })], product, true);
    assert.equal(calls.length, 1);
    assert.equal(linked.stats.tasksWritten, 0);
    const stubborn = await run(
      [line({ type: "task", task: task(1, { step: { kind: "edit", words: "Editing", at } }) })],
      () => ({ roomId: "elsewhere", targetSlug: "elsewhere", targetLabel: "Pine branch" }),
      true,
    );
    assert.equal(stubborn.stats.tasksWritten, 1);
    const t1b = await owner.getDoc(`${TASKS_COLLECTION}/1`);
    assert.equal(t1b?.roomId, "room-of-h-1");
    assert.equal(t1b?.targetSlug, "pine");
    assert.equal(t1b?.targetLabel, "Pine branch", "only the missing key is filled");
    assert.equal(t1b?.stepWords, "Editing");

    // 5. A link written concurrently, between the read and the write, is kept; progress still lands.
    await run([line({ type: "task", task: task(2, { event_ids: ["h-2"] }) })], expired, true);
    let raced = 0;
    const racing = await run(
      [line({ type: "task", task: task(2, { step: { kind: "edit", words: "Racing", at } }) })],
      async () => {
        raced += 1;
        await owner.updateDoc(`${TASKS_COLLECTION}/2`, { roomId: "concurrent" });
        return { roomId: "room-of-h-2" };
      },
      true,
    );
    assert.equal(raced, 1);
    assert.deepEqual(racing.errors, []);
    const t2 = await owner.getDoc(`${TASKS_COLLECTION}/2`);
    assert.equal(t2?.roomId, "concurrent");
    assert.equal(t2?.stepWords, "Racing");

    // 6. A full snapshot fills missing details too, alongside a linked task it leaves alone.
    await run([line({ type: "task", task: task(3, { event_ids: ["h-3"] }) })], expired, true);
    calls.length = 0;
    const snap = await run(
      [line({ type: "tasks", tasks: [task(1), task(2), task(3)] })],
      product,
      true,
    );
    assert.deepEqual(snap.errors, []);
    assert.equal(calls.length, 3);
    assert.equal((await owner.getDoc(`${TASKS_COLLECTION}/3`))?.roomId, "room-of-h-3");
    assert.equal((await owner.getDoc(`${TASKS_COLLECTION}/2`))?.roomId, "concurrent");
    assert.equal((await owner.getDoc(`${TASKS_COLLECTION}/1`))?.roomId, "room-of-h-1");
  });

  it("delegates by saved status for a single update and incoming status for a list", async () => {
    const owner = env.owner();
    const handoff = `${COLLECTION}/h-status`;
    await owner.setDoc(handoff, { authorKind: "person", state: "pending" });
    const task = { issue: 7, event_ids: ["h-status"] };
    await owner.setDoc(`${TASKS_COLLECTION}/7`, {
      issue: 7, eventIds: task.event_ids, status: "done", closedAt: new Date("2026-12-01"),
    });
    const send = async (event: object) => {
      const input = new PassThrough();
      input.end(JSON.stringify(event));
      const stats = await consumeProgress({
        host: env.firestoreHost,
        projectId: PROJECT_ID,
        collectionPath: COLLECTION,
        tasksCollectionPath: TASKS_COLLECTION,
        input,
      });
      assert.equal(stats.eventsApplied, 1);
      assert.equal(stats.tasksWritten, 0);
      return (await owner.getDoc(handoff))?.state;
    };

    // With status omitted, only the single update waits for the saved "done" before deciding.
    assert.equal(await send({ type: "task", task }), "pending");
    assert.equal(await send({ type: "tasks", tasks: [{ ...task, status: "done" }] }), "pending");
    assert.equal(await send({ type: "tasks", tasks: [task] }), "delegated");
  });

  it("shares snapshot list across tasks upsert/reconcile/prune and skips no-op task writes (emulator)", async () => {
    const owner = env.owner();
    await owner.setDoc(`${COLLECTION}/h-noop`, {
      roomId: "Lyra",
      authorKind: "person",
      state: "delegated",
      text: "Already delegated",
    });
    await owner.setDoc(`${TASKS_COLLECTION}/1`, {
      issue: 1,
      status: "done",
      closedAt: new Date("2026-12-01T00:00:00.000Z"),
    });
    await owner.setDoc(`${TASKS_COLLECTION}/2`, {
      issue: 2,
      status: "failed",
      why: "Old failure",
    });
    await owner.setDoc(`${TASKS_COLLECTION}/3`, {
      issue: 3,
      status: "running",
      title: "Offline running",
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
          path.endsWith(`/documents/${TASKS_COLLECTION}`)
        ) {
          counts.lists += 1;
        } else if (!init?.method || init.method === "GET") {
          counts.gets += 1;
        }
        return globalThis.fetch(url, init);
      };
      return { counts, fetch: spyFetch };
    };

    const snapshotTasks = [
      {
        issue: 10,
        project: "crux",
        title: "Active task",
        url: "https://nerd.glazkov.ai/#/p/crux/10",
        status: "running",
        step: { kind: "read", words: "Reading collab-cli.mjs" },
        saying: { words: "Checking reads" },
        event_ids: ["h-noop"],
        opened_at: "2026-12-07T01:00:00.000Z",
      },
      {
        issue: 11,
        project: "crux",
        title: "Completed snapshot task",
        url: "https://nerd.glazkov.ai/#/p/crux/11",
        status: "done",
        outcome: "Landed",
        opened_at: "2026-12-07T01:00:00.000Z",
        closed_at: "2026-12-07T01:04:00.000Z",
      },
    ];

    // 1. Initial snapshot: at most 1 list scan across upsert + reconcile + maxTasks prune.
    const spyInit = createSpy();
    const s1 = new PassThrough();
    s1.end(
      `${JSON.stringify({
        type: "tasks",
        at: "2026-12-07T01:05:00.000Z",
        tasks: snapshotTasks,
      })}\n`,
    );
    const res1 = await consumeProgress({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      tasksCollectionPath: TASKS_COLLECTION,
      maxTasks: 2,
      input: s1,
      fetch: spyInit.fetch,
    });
    assert.equal(res1.tasksWritten, 2);
    assert.equal(res1.tasksReconciled, 2);
    assert.equal(res1.tasksPruned, 1, "oldest done task 1 must be pruned (1, 3-closed, 11 -> keep 2)");
    assert.equal(spyInit.counts.lists, 1, "tasks snapshot must list tasks collection at most once");
    assert.equal(spyInit.counts.queries, 0, "prune step must reuse in-memory reconciled docs");
    assert.equal(await owner.getDoc(`${TASKS_COLLECTION}/1`), undefined);
    assert.equal(await owner.getDoc(`${TASKS_COLLECTION}/2`), undefined);
    assert.equal((await owner.getDoc(`${TASKS_COLLECTION}/3`))?.status, "done");
    assert.equal((await owner.getDoc(`${TASKS_COLLECTION}/11`))?.status, "done");

    // 2. Replaying identical snapshot even with newer event.at performs 0 Firestore writes.
    const spyReplay = createSpy();
    const s2 = new PassThrough();
    s2.end(
      `${JSON.stringify({
        type: "tasks",
        at: "2026-12-07T01:10:00.000Z",
        tasks: snapshotTasks,
      })}\n`,
    );
    const res2 = await consumeProgress({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      tasksCollectionPath: TASKS_COLLECTION,
      maxTasks: 2,
      input: s2,
      fetch: spyReplay.fetch,
    });
    assert.equal(res2.tasksWritten, 0);
    assert.equal(res2.tasksReconciled, 0);
    assert.equal(res2.tasksPruned, 0);
    assert.equal(res2.writesCommitted, 0);
    assert.equal(spyReplay.counts.lists, 1);
    assert.equal(spyReplay.counts.queries, 0);
    assert.equal(spyReplay.counts.commits, 0, "replaying identical tasks snapshot must do 0 writes");

    // 3. Replaying an unchanged single done task event skips commit and checks COUNT instead of list.
    const spyDoneReplay = createSpy();
    const sDone = new PassThrough();
    sDone.end(
      `${JSON.stringify({
        type: "task",
        at: "2026-12-07T01:11:00.000Z",
        task: snapshotTasks[1],
      })}\n`,
    );
    const resDone = await consumeProgress({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      tasksCollectionPath: TASKS_COLLECTION,
      maxTasks: 5,
      input: sDone,
      fetch: spyDoneReplay.fetch,
    });
    assert.equal(resDone.tasksWritten, 0);
    assert.equal(resDone.tasksPruned, 0);
    assert.equal(spyDoneReplay.counts.commits, 0);
    assert.equal(spyDoneReplay.counts.lists, 0);
    assert.equal(spyDoneReplay.counts.aggregates, 1, "done prune check uses COUNT query first");

    // 4. Changing one field on task 10 writes only that single changed task.
    const spyChanged = createSpy();
    const sChanged = new PassThrough();
    sChanged.end(
      `${JSON.stringify({
        type: "tasks",
        at: "2026-12-07T01:12:00.000Z",
        tasks: [
          {
            ...snapshotTasks[0],
            step: { kind: "edit", words: "Updating collab-cli.mjs" },
          },
          snapshotTasks[1],
        ],
      })}\n`,
    );
    const resChanged = await consumeProgress({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      tasksCollectionPath: TASKS_COLLECTION,
      maxTasks: 2,
      input: sChanged,
      fetch: spyChanged.fetch,
    });
    assert.equal(resChanged.tasksWritten, 1);
    assert.equal(spyChanged.counts.commits, 1);
    assert.equal(spyChanged.counts.lists, 1);

    // 5. Incremental done task exceeding maxTasks runs 1 COUNT + 1 done runQuery (0 list scans) and deletes oldest done task.
    const spyDoneOver = createSpy();
    const sDoneOver = new PassThrough();
    sDoneOver.end(
      `${JSON.stringify({
        type: "task",
        at: "2026-12-07T01:13:00.000Z",
        task: { issue: 10, status: "done", outcome: "Done now", closed_at: "2026-12-07T01:13:00.000Z" },
      })}\n`,
    );
    const resDoneOver = await consumeProgress({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      tasksCollectionPath: TASKS_COLLECTION,
      maxTasks: 2,
      input: sDoneOver,
      fetch: spyDoneOver.fetch,
    });
    assert.equal(resDoneOver.tasksWritten, 1);
    assert.equal(resDoneOver.tasksPruned, 1);
    assert.equal(spyDoneOver.counts.aggregates, 1);
    assert.equal(spyDoneOver.counts.queries, 1);
    assert.equal(spyDoneOver.counts.lists, 0);
    assert.equal(await owner.getDoc(`${TASKS_COLLECTION}/11`), undefined, "oldest done task 11 must be pruned");
    assert.equal((await owner.getDoc(`${TASKS_COLLECTION}/3`))?.status, "done");
    assert.equal((await owner.getDoc(`${TASKS_COLLECTION}/10`))?.status, "done");
  });
});
