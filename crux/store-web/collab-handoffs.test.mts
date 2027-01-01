// arch: none — emulator-backed store-web collab tests, waiting for handoffs and streaming them: WebChannel live push,
// NDJSON events and cursors, noted messages, and watchCollection backoff.
// The shared setup and the prune rule are in collab-setup.test.mts (crux#618).

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { deleteApp, initializeApp } from "firebase/app";
import { connectFirestoreEmulator, initializeFirestore, terminate } from "firebase/firestore";
import {
  type WaitHandoffEvent,
  claimHandoff,
  replyHandoff,
  toWaitLine,
  waitHandoffs,
  watchCollection,
} from "./collab-cli.mjs";
import { noteHandoff as browserNoteHandoff, sendHandoff as browserSendHandoff } from "./index.ts";
import { COLLECTION, PROJECT_ID, parseHostPort, seedDocsBatch } from "./collab-setup.test.mts";
import { env } from "./collab-env.test.mts";

describe("store-web collab: handoffs", () => {
  it("wakes on WebChannel live push without polling and exits in one-shot mode", async (t) => {
    // Seed an agent reply and a done handoff so the watcher starts with non-eligible docs only.
    await seedDocsBatch(env, [
      {
        id: "old-done",
        roomId: "Lyra",
        authorKind: "person",
        state: "done",
        text: "already done",
        createdAt: new Date("2026-11-27T09:00:00Z"),
      },
      {
        id: "old-agent",
        roomId: "Lyra",
        authorKind: "agent",
        state: "done",
        text: "agent note",
        createdAt: new Date("2026-11-27T09:01:00Z"),
      },
    ]);

    let fetchCount = 0;
    let terminateCalled = false;
    const countingFetch: typeof globalThis.fetch = async (url, init) => {
      fetchCount += 1;
      if (String(url).includes("TYPE=terminate")) {
        terminateCalled = true;
      }
      return globalThis.fetch(url, init);
    };

    const controller = new AbortController();
    const waitPromise = waitHandoffs({
      signal: controller.signal,
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      fetch: countingFetch,
    });
    t.after(async () => {
      controller.abort();
      await Promise.allSettled([waitPromise]);
    });

    // Wait for initial handshake + back-channel GET, then verify zero polling occurs while idle.
    await new Promise((r) => setTimeout(r, 80));
    const settledFetchCount = fetchCount;
    assert.equal(settledFetchCount, 2, "expected only 1 open POST + 1 back-channel GET");
    await new Promise((r) => setTimeout(r, 80));
    assert.equal(fetchCount, settledFetchCount, "must not poll while waiting for push");

    // Trigger a live handoff write -> wakes waitHandoffs immediately.
    const owner = env.owner();
    await owner.setDoc(`${COLLECTION}/h-live-1`, {
      roomId: "Pip",
      authorKind: "person",
      state: "pending",
      text: "Make Pip smile slightly",
      context: { smile: 0.3 },
      authorName: "Dimitri",
    });

    const event = await waitPromise;
    assert.equal(event.id, "h-live-1");
    assert.equal(event.roomId, "Pip");
    assert.equal(event.text, "Make Pip smile slightly");
    assert.ok(event.summary.includes("Pip"));
    assert.ok(event.cursor.length > 0);
    assert.equal(terminateCalled, true, "one-shot wait must terminate its WebChannel session");

    const line = toWaitLine(event);
    assert.deepEqual(Object.keys(line).sort(), ["cursor", "id", "roomId", "summary", "text"]);
  });

  it("streams continuous NDJSON events, excludes agent writes, and resumes cleanly from cursor", async (t) => {
    const controller = new AbortController();
    const events: WaitHandoffEvent[] = [];
    const stream = waitHandoffs({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      stream: true,
      signal: controller.signal,
      // Verify custom JWT token provider also works over WebChannel.
      getToken: async () => env.google("watcher-user").token!,
    });

    const collectTask = (async () => {
      for await (const ev of stream) {
        events.push(ev);
      }
    })();

    t.after(async () => {
      controller.abort();
      await collectTask;
    });

    // Give WebChannel a moment to attach before writes start arriving.
    await new Promise((r) => setTimeout(r, 60));

    const owner = env.owner();
    // Write an agent message first — must be ignored!
    await owner.setDoc(`${COLLECTION}/agent-ignored`, {
      roomId: "Lyra",
      authorKind: "agent",
      state: "done",
      text: "Ignore me",
    });
    // Write two person handoffs including non-ASCII UTF-16 surrogate emoji text.
    await owner.setDoc(`${COLLECTION}/h-stream-1`, {
      roomId: "Lyra",
      authorKind: "person",
      state: "pending",
      text: "First é😀 check",
    });
    await owner.setDoc(`${COLLECTION}/h-stream-2`, {
      roomId: "Orin",
      authorKind: "person",
      state: "pending",
      text: "Second check",
    });

    const deadline = Date.now() + 4_000;
    while (events.length < 2 && Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 20));
    }
    assert.equal(events.length, 2);
    assert.deepEqual(
      events.map((e) => e.id),
      ["h-stream-1", "h-stream-2"],
    );

    // Reply to h-stream-1 -> writes an agent reply and marks h-stream-1 done; must NOT emit any event.
    await replyHandoff({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      handoffId: "h-stream-1",
      text: "Done with first check",
      authorName: "collab-bot",
    });
    await new Promise((r) => setTimeout(r, 80));
    assert.equal(events.length, 2, "agent reply and done transition must not re-trigger wait");

    controller.abort();
    await collectTask;

    // Leave h-stream-2 pending, write h-stream-3, and resume from h-stream-2's cursor:
    // h-stream-1 and h-stream-2 must NOT replay; only h-stream-3 emits.
    await owner.setDoc(`${COLLECTION}/h-stream-3`, {
      roomId: "Kobi",
      authorKind: "person",
      state: "pending",
      text: "After disconnect",
    });

    const resumed = await waitHandoffs({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      cursor: events[1]!.cursor,
    });
    assert.equal(resumed.id, "h-stream-3");
    assert.equal(resumed.roomId, "Kobi");

    // Same-commit batch handoffs share exact updateTime: resuming with first cursor must still emit second.
    const dbBase = `projects/${PROJECT_ID}/databases/(default)/documents`;
    const batchRes = await fetch(`http://${env.firestoreHost}/v1/${dbBase}:commit`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Authorization: "Bearer owner" },
      body: JSON.stringify({
        writes: [
          {
            update: {
              name: `${dbBase}/${COLLECTION}/batch-a`,
              fields: {
                roomId: { stringValue: "Lyra" },
                authorKind: { stringValue: "person" },
                state: { stringValue: "pending" },
                text: { stringValue: "batch a" },
              },
            },
          },
          {
            update: {
              name: `${dbBase}/${COLLECTION}/batch-b`,
              fields: {
                roomId: { stringValue: "Lyra" },
                authorKind: { stringValue: "person" },
                state: { stringValue: "pending" },
                text: { stringValue: "batch b" },
              },
            },
          },
        ],
      }),
    });
    assert.equal(batchRes.status, 200);

    const gotA = await waitHandoffs({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      cursor: resumed.cursor,
    });
    assert.equal(gotA.id, "batch-a");

    const gotB = await waitHandoffs({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      cursor: gotA.cursor,
    });
    assert.equal(gotB.id, "batch-b");

    // Verify roomId filter ignores handoffs in other rooms.
    await owner.setDoc(`${COLLECTION}/other-room-skip`, {
      roomId: "Orin",
      authorKind: "person",
      state: "pending",
      text: "wrong room",
    });
    await owner.setDoc(`${COLLECTION}/target-room-hit`, {
      roomId: "Kobi",
      authorKind: "person",
      state: "pending",
      text: "right room",
    });
    const roomFiltered = await waitHandoffs({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      roomId: "Kobi",
      cursor: gotB.cursor,
    });
    assert.equal(roomFiltered.id, "target-room-hit");
    assert.equal(roomFiltered.roomId, "Kobi");
  });

  it("keeps a noted message from every wait and claim, and emits the handoff that lists it", async () => {
    const app = initializeApp(
      { projectId: PROJECT_ID, apiKey: "fake-api-key" },
      `collab-noted-${Date.now()}`,
    );
    const db = initializeFirestore(app, {});
    const { hostname, port } = parseHostPort(env.firestoreHost);
    connectFirestoreEmulator(db, hostname, port, {
      mockUserToken: { user_id: "alice", sub: "alice", email: "alice@example.com" },
    });

    const controller = new AbortController();
    const signal = controller.signal;
    const deadline = setTimeout(() => controller.abort(), 20_000);
    const endpoint = { host: env.firestoreHost, projectId: PROJECT_ID, collectionPath: COLLECTION };
    const owner = env.owner();
    const everywhere: string[] = [];
    const inRoom: string[] = [];
    const follow = async (seen: string[], roomId?: string): Promise<void> => {
      const stream = waitHandoffs({ ...endpoint, stream: true, signal, roomId });
      for await (const ev of stream) {
        seen.push(ev.id);
        if (ev.id === "last") break;
      }
    };
    const lives: Promise<void>[] = [];

    try {
      const input = {
        roomId: "Lyra",
        text: "The path shines at dusk",
        context: { kind: "note" },
        authorName: "Dimitri",
        uid: "alice",
        summary: "Dusk path",
      };
      // One note is there before the waits open, and one is written while they are open.
      const early = await browserNoteHandoff(db, COLLECTION, { ...input, id: "note-early" });
      assert.equal(early.path, `${COLLECTION}/note-early`);
      const { createdAt, updatedAt, ...fields } = (await owner.getDoc(early.path)) ?? {};
      assert.deepEqual(fields, {
        ...input,
        authorKind: "person",
        state: "noted",
        updatedBy: "alice",
      });
      assert.ok(createdAt && updatedAt);

      lives.push(follow(everywhere), follow(inRoom, "Lyra"));
      const late = await browserNoteHandoff(db, COLLECTION, { ...input, text: "The moon is flat" });
      const sent = await browserSendHandoff(db, COLLECTION, {
        roomId: "Lyra",
        text: "Fix 2 notes",
        context: { kind: "fix", notes: [early.id, late.id] },
        uid: "alice",
      });

      // Opened with all three there, a one-shot wait is given the handoff, not a note before it.
      const one = await waitHandoffs({ ...endpoint, signal });
      assert.equal(one.id, sent.id);
      assert.deepEqual(one.context, { kind: "fix", notes: [early.id, late.id] });
      assert.equal((await waitHandoffs({ ...endpoint, signal, roomId: "Lyra" })).id, sent.id);

      for (const id of [early.id, late.id]) {
        for (const renew of [false, true]) {
          await assert.rejects(
            () => claimHandoff({ ...endpoint, handoffId: id, claimedBy: "agent-a", renew }),
            { code: "FAILED_PRECONDITION", message: /is noted, not handed off/ },
          );
        }
        assert.equal((await owner.getDoc(`${COLLECTION}/${id}`))?.state, "noted");
      }

      // The handoff after them all ends both streams, so whatever came before it was emitted or skipped.
      await browserSendHandoff(db, COLLECTION, { roomId: "Lyra", text: "Last", uid: "alice", id: "last" });
      await Promise.all(lives);
      assert.deepEqual(everywhere, [sent.id, "last"]);
      assert.deepEqual(inRoom, [sent.id, "last"]);
    } finally {
      clearTimeout(deadline);
      controller.abort();
      await Promise.allSettled(lives);
      await terminate(db);
      await deleteApp(app);
    }
  });

  it("reconnects watchCollection with exponential backoff on transient failures and resumes cursor", async (t) => {
    const owner = env.owner();
    await owner.setDoc(`${COLLECTION}/pre-drop`, {
      roomId: "Lyra",
      authorKind: "person",
      state: "pending",
      text: "Before drop",
    });

    const first = await waitHandoffs({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
    });
    assert.equal(first.id, "pre-drop");

    let injectedFailures = 0;
    let tokenCalls = 0;
    const reconnects: Array<{ attempt: number; delayMs: number; error: Error }> = [];
    const flakyFetch: typeof globalThis.fetch = async (url, init) => {
      const urlStr = String(url);
      if (urlStr.includes("Listen/channel") && !urlStr.includes("SID=") && injectedFailures === 0) {
        injectedFailures += 1;
        return new Response(JSON.stringify({ error: { status: "UNAUTHENTICATED", message: "expired" } }), {
          status: 401,
        });
      }
      if (urlStr.includes("RID=rpc") && injectedFailures < 2) {
        injectedFailures += 1;
        return new Response("service unavailable", { status: 503 });
      }
      return globalThis.fetch(url, init);
    };

    await owner.setDoc(`${COLLECTION}/post-drop`, {
      roomId: "Lyra",
      authorKind: "person",
      state: "pending",
      text: "After backoff recovery",
    });

    const recovered = await waitHandoffs({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      cursor: first.cursor,
      initialBackoffMs: 15,
      maxBackoffMs: 100,
      getToken: async () => {
        tokenCalls += 1;
        return "owner";
      },
      fetch: flakyFetch,
      onReconnect: (info) => reconnects.push(info),
    });

    assert.equal(recovered.id, "post-drop");
    assert.equal(reconnects.length, 2);
    assert.equal(reconnects[0]!.attempt, 1);
    assert.equal(reconnects[0]!.delayMs, 15);
    assert.equal(reconnects[1]!.attempt, 2);
    assert.equal(reconnects[1]!.delayMs, 30);
    assert.ok(tokenCalls >= 3, "must re-invoke getToken() across reconnects");

    // Ensure watchCollection generator closes cleanly on abort even after reconnects.
    const ac = new AbortController();
    const iter = watchCollection({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      signal: ac.signal,
    });
    t.after(async () => {
      ac.abort();
      await iter.return();
    });
    const snap = await iter.next();
    assert.equal(snap.done, false);
    assert.equal(snap.value.type, "snapshot");
    ac.abort();
    const ended = await iter.next();
    assert.equal(ended.done, true);
  });
});
