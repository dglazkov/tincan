// arch: none — emulator-backed store-web collab tests, quiet delegation: a handoff delegated, kept from re-emitting,
// and written to the task ledger.
// The shared setup and the prune rule are in collab-setup.test.mts (crux#618).

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { PassThrough } from "node:stream";
import { deleteApp, initializeApp } from "firebase/app";
import { connectFirestoreEmulator, initializeFirestore, terminate } from "firebase/firestore";
import { consumeProgress, replyHandoff, waitHandoffs } from "./collab-cli.mjs";
import {
  type CollabTask,
  type StoreSignal,
  collabTasksSignal as browserCollabTasksSignal,
  dismissCollabTask as browserDismissCollabTask,
  dismissCollabTasks as browserDismissCollabTasks,
  roomThreadSignal as browserRoomThreadSignal,
  sendHandoff as browserSendHandoff,
} from "./index.ts";
import { assertFails } from "./rules-test.mjs";
import {
  COLLECTION,
  PROJECT_ID,
  TASKS_COLLECTION,
  parseHostPort,
  waitForSignalValue,
} from "./collab-setup.test.mts";
import { drainAfter, env } from "./collab-env.test.mts";

describe("store-web collab: delegation", () => {
  it("quiet delegation transitions handoff to delegated, blocks ended/waitHandoffs re-emit, and writes task ledger with immutable meta (emulator)", async (t) => {
    const app = initializeApp(
      { projectId: PROJECT_ID, apiKey: "fake-api-key" },
      `collab-delegated-${Date.now()}`,
    );
    const db = initializeFirestore(app, {});
    const { hostname, port } = parseHostPort(env.firestoreHost);
    connectFirestoreEmulator(db, hostname, port, {
      mockUserToken: { user_id: "alice", sub: "alice", email: "alice@example.com" },
    });

    const owner = env.owner();
    const roomSig = browserRoomThreadSignal(db, COLLECTION, "Lyra");
    const tasksSig: StoreSignal<CollabTask[]> = browserCollabTasksSignal(db, TASKS_COLLECTION);
    const waitAc = new AbortController();
    const seenWaitIds: string[] = [];
    const waitTask = (async () => {
      for await (const ev of waitHandoffs({
        host: env.firestoreHost,
        projectId: PROJECT_ID,
        collectionPath: COLLECTION,
        stream: true,
        signal: waitAc.signal,
      })) {
        seenWaitIds.push(ev.id);
      }
    })();
    t.after(async () => {
      waitAc.abort();
      await waitTask;
    });

    try {
      const hDelegated = await browserSendHandoff(db, COLLECTION, {
        roomId: "Lyra",
        text: "Sculpt pine branch silhouette",
        uid: "alice",
        id: "h-del-1",
      });
      await browserSendHandoff(db, COLLECTION, {
        roomId: "Lyra",
        text: "Another pending ask",
        uid: "alice",
        id: "h-pending-2",
      });

      // Wait until initial pending handoffs arrive on waitHandoffs.
      const waitDeadline = Date.now() + 4_000;
      while (seenWaitIds.length < 2 && Date.now() < waitDeadline) {
        await new Promise((r) => setTimeout(r, 20));
      }
      assert.deepEqual(seenWaitIds.sort(), ["h-del-1", "h-pending-2"]);

      let metaCalls = 0;
      let nowMs = Date.now();
      const stream = new PassThrough();
      const consumer = consumeProgress({
        host: env.firestoreHost,
        projectId: PROJECT_ID,
        collectionPath: COLLECTION,
        tasksCollectionPath: TASKS_COLLECTION,
        input: stream,
        throttleMs: 0,
        now: () => nowMs,
        resolveTaskMeta: async (task) => {
          metaCalls += 1;
          return {
            roomId: "Lyra",
            targetKind: "artifact",
            targetSlug: "pine-branch",
            noteIds: task.event_ids ?? [],
          };
        },
      });
      drainAfter(t, stream, consumer);

      // 1. Collaborator triage starts on h-del-1.
      stream.write(
        `${JSON.stringify({
          type: "started",
          at: new Date(nowMs).toISOString(),
          event_ids: [hDelegated.id],
          agent: "claude",
          model: "claude-sonnet-4",
        })}\n`,
      );
      await waitForSignalValue(
        roomSig,
        (rows) => rows.find((r) => r.id === hDelegated.id)?.state === "claimed",
        "h-del-1 claimed by triage",
      );

      // 2. Non-done task event delegates h-del-1 and creates tasks/451 with immutable metadata.
      nowMs += 1_000;
      stream.write(
        `${JSON.stringify({
          type: "task",
          at: new Date(nowMs).toISOString(),
          task: {
            issue: 451,
            project: "reverie",
            title: "Sculpt pine branch",
            url: "https://nerd.glazkov.ai/#/p/reverie/451",
            event_ids: [hDelegated.id],
            status: "queued",
            opened_at: "2026-12-06T12:00:01.000Z",
          },
        })}\n`,
      );

      await waitForSignalValue(
        roomSig,
        (rows) => rows.find((r) => r.id === hDelegated.id)?.state === "delegated",
        "h-del-1 transitioned to delegated",
      );
      const taskCreated = await waitForSignalValue(
        tasksSig,
        (tasks) => tasks.some((t) => t.issue === 451 && t.status === "queued"),
        "task 451 queued in collabTasksSignal",
      );
      assert.equal(taskCreated[0]!.roomId, "Lyra");
      assert.equal(taskCreated[0]!.targetSlug, "pine-branch");
      assert.deepEqual(taskCreated[0]!.eventIds, [hDelegated.id]);
      assert.equal(metaCalls, 1);

      // Handoff doc must have cleared claim/progress fields and zero task ledger fields.
      const handoffDocAfterTask = await owner.getDoc(`${COLLECTION}/${hDelegated.id}`);
      assert.equal(handoffDocAfterTask?.state, "delegated");
      assert.equal(handoffDocAfterTask?.claimedBy, undefined);
      assert.equal(handoffDocAfterTask?.claimExpiresAt, undefined);
      assert.equal(handoffDocAfterTask?.progressAt, undefined);
      assert.equal(handoffDocAfterTask?.progressError, undefined);
      assert.equal(handoffDocAfterTask?.issue, undefined);
      assert.equal(handoffDocAfterTask?.status, undefined);
      assert.equal(handoffDocAfterTask?.stepKind, undefined);

      // 3. Late turn events (step, heartbeat, failed ended) must NOT revert delegated handoff to pending.
      nowMs += 1_000;
      stream.write(
        `${JSON.stringify({
          type: "step",
          at: new Date(nowMs).toISOString(),
          event_ids: [hDelegated.id],
          kind: "read",
          words: "Late step after delegation",
        })}\n`,
      );
      stream.write(
        `${JSON.stringify({
          type: "ended",
          at: new Date(nowMs + 500).toISOString(),
          event_ids: [hDelegated.id],
          outcome: "failed",
          why: "Triage process exited non-zero",
        })}\n`,
      );

      // 4. Subsequent task updates preserve immutable metadata without calling resolveTaskMeta again.
      nowMs += 2_000;
      stream.write(
        `${JSON.stringify({
          type: "task",
          at: new Date(nowMs).toISOString(),
          task: {
            issue: 451,
            project: "reverie",
            title: "Sculpt pine branch",
            url: "https://nerd.glazkov.ai/#/p/reverie/451",
            event_ids: [hDelegated.id],
            status: "running",
            run: "run-451",
            agent: "claude",
            model: "claude-opus-4",
            effort: "high",
            step: { kind: "edit", words: "Editing branch.ts", at: "2026-12-06T12:00:04.000Z" },
            saying: { words: "Refining needle clusters", at: "2026-12-06T12:00:04.500Z" },
          },
        })}\n`,
      );
      stream.end();

      const summary = await consumer;
      assert.equal(metaCalls, 1, "resolveTaskMeta must only be called once on creation");
      assert.equal(summary.docStatesSize, 0, "settled ended/delegated docStates must be evicted");

      const handoffAfterEnded = await owner.getDoc(`${COLLECTION}/${hDelegated.id}`);
      assert.equal(handoffAfterEnded?.state, "delegated");
      assert.equal(handoffAfterEnded?.progressError, undefined);
      assert.equal(handoffAfterEnded?.progressStep, undefined);

      const runningTasks = await waitForSignalValue(
        tasksSig,
        (tasks) => tasks.find((t) => t.issue === 451)?.status === "running",
        "task 451 running",
      );
      const t451 = runningTasks.find((t) => t.issue === 451)!;
      assert.equal(t451.stepKind, "edit");
      assert.equal(t451.stepWords, "Editing branch.ts");
      assert.equal(t451.sayingWords, "Refining needle clusters");
      assert.equal(t451.roomId, "Lyra", "immutable metadata preserved on subsequent updates");
      assert.equal(t451.targetSlug, "pine-branch");

      // 5. Fresh one-shot waitHandoffs must skip delegated h-del-1 and only emit h-pending-2.
      const nextWait = await waitHandoffs({
        host: env.firestoreHost,
        projectId: PROJECT_ID,
        collectionPath: COLLECTION,
      });
      assert.equal(nextWait.id, "h-pending-2");
      assert.equal(seenWaitIds.filter((id) => id === "h-del-1").length, 1);

      // 6. Browser cannot dismiss non-done task, nor create/update task docs under rules.
      await assertFails(browserDismissCollabTask(db, TASKS_COLLECTION, 451));
      const aliceCtx = env.google("alice");
      await assertFails(aliceCtx.createDoc(`${TASKS_COLLECTION}/999`, { issue: 999, status: "done" }));
      await assertFails(aliceCtx.updateDoc(`${TASKS_COLLECTION}/451`, { status: "done" }));

      // 7. Partial reply with keepOpen: true keeps delegated handoff open until final reply.
      const partial = await replyHandoff({
        host: env.firestoreHost,
        projectId: PROJECT_ID,
        collectionPath: COLLECTION,
        handoffId: hDelegated.id,
        text: "Recipe part landed.",
        authorName: "worker-1",
        keepOpen: true,
        context: { issue: 451, outcomes: { n1: "fixed" } },
      });
      const stillDelegated = await owner.getDoc(`${COLLECTION}/${hDelegated.id}`);
      assert.equal(stillDelegated?.state, "delegated");
      assert.equal(stillDelegated?.replyId, undefined);
      const partialReply = await owner.getDoc(`${COLLECTION}/${partial.replyId}`);
      assert.equal(partialReply?.authorKind, "agent");
      assert.equal(partialReply?.handoffId, hDelegated.id);

      const finalReply = await replyHandoff({
        host: env.firestoreHost,
        projectId: PROJECT_ID,
        collectionPath: COLLECTION,
        handoffId: hDelegated.id,
        text: "Engine part landed.",
        authorName: "worker-2",
      });
      const nowDone = await owner.getDoc(`${COLLECTION}/${hDelegated.id}`);
      assert.equal(nowDone?.state, "done");
      assert.equal(nowDone?.replyId, finalReply.replyId);

      // 8. Mark task 451 done -> browser dismissCollabTask and dismissCollabTasks remove done tasks reactively.
      const doneStream = new PassThrough();
      doneStream.write(
        `${JSON.stringify({
          type: "task",
          at: "2026-12-06T12:05:00.000Z",
          task: {
            issue: 451,
            status: "done",
            outcome: "Sculpted pine branch",
            closed_at: "2026-12-06T12:05:00.000Z",
          },
        })}\n`,
      );
      doneStream.write(
        `${JSON.stringify({
          type: "task",
          at: "2026-12-06T12:05:01.000Z",
          task: {
            issue: 452,
            status: "done",
            outcome: "Second done task",
            closed_at: "2026-12-06T12:05:01.000Z",
          },
        })}\n`,
      );
      doneStream.write(
        `${JSON.stringify({
          type: "task",
          at: "2026-12-06T12:05:02.000Z",
          task: {
            issue: 453,
            status: "done",
            outcome: "Third done task",
            closed_at: "2026-12-06T12:05:02.000Z",
          },
        })}\n`,
      );
      doneStream.end();
      await consumeProgress({
        host: env.firestoreHost,
        projectId: PROJECT_ID,
        collectionPath: COLLECTION,
        tasksCollectionPath: TASKS_COLLECTION,
        input: doneStream,
      });

      await waitForSignalValue(
        tasksSig,
        (tasks) =>
          tasks.find((t) => t.issue === 451)?.status === "done" &&
          tasks.find((t) => t.issue === 452)?.status === "done" &&
          tasks.find((t) => t.issue === 453)?.status === "done",
        "tasks 451..453 done",
      );
      await browserDismissCollabTask(db, TASKS_COLLECTION, 451);
      await waitForSignalValue(
        tasksSig,
        (tasks) => !tasks.some((t) => t.issue === 451) && tasks.some((t) => t.issue === 452),
        "task 451 dismissed",
      );
      await browserDismissCollabTasks(db, TASKS_COLLECTION, [452, 453]);
      await waitForSignalValue(
        tasksSig,
        (tasks) => tasks.length === 0,
        "tasks 452..453 dismissed in batch",
      );
    } finally {
      roomSig.dispose();
      tasksSig.dispose();
      await terminate(db);
      await deleteApp(app);
    }
  });
});
