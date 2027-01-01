// arch: none — emulator-backed store-web collab tests, consumeProgress: throttled writes, live RoomMessage progress,
// progress errors, event ids, and bounded docStates.
// The shared setup and the prune rule are in collab-setup.test.mts (crux#618).

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { PassThrough } from "node:stream";
import { deleteApp, initializeApp } from "firebase/app";
import { connectFirestoreEmulator, initializeFirestore, terminate } from "firebase/firestore";
import { consumeProgress, replyHandoff } from "./collab-cli.mjs";
import {
  roomThreadSignal as browserRoomThreadSignal,
  sendHandoff as browserSendHandoff,
} from "./index.ts";
import {
  COLLECTION,
  PROJECT_ID,
  parseHostPort,
  seedDocsBatch,
  waitForSignalValue,
} from "./collab-setup.test.mts";
import { drainAfter, env } from "./collab-env.test.mts";

describe("store-web collab: progress", () => {
  it("consumeProgress throttles step/saying writes, handles chunked UTF-8, and skips malformed lines (unit)", async (t) => {
    let nowMs = Date.parse("2026-12-04T18:00:00.000Z");
    let updateTimeSeq = 1;
    const commits: Array<{ fieldPaths: string[]; fields: Record<string, unknown> }> = [];
    const docState: Record<string, unknown> = {
      roomId: { stringValue: "Lyra" },
      authorKind: { stringValue: "person" },
      state: { stringValue: "pending" },
      text: { stringValue: "Fix lighting" },
    };

    const mockFetch: typeof globalThis.fetch = async (url, init) => {
      const urlStr = String(url);
      if (urlStr.endsWith(":commit")) {
        const body = JSON.parse(String(init?.body ?? "{}")) as {
          writes: Array<{
            update: { fields: Record<string, unknown> };
            updateMask: { fieldPaths: string[] };
          }>;
        };
        const write = body.writes[0]!;
        const mask = write.updateMask.fieldPaths;
        commits.push({ fieldPaths: mask, fields: write.update.fields });
        for (const p of mask) {
          if (p in write.update.fields) {
            docState[p] = write.update.fields[p];
          } else {
            delete docState[p];
          }
        }
        updateTimeSeq += 1;
        return new Response(
          JSON.stringify({
            writeResults: [{ updateTime: `2026-12-04T18:00:0${updateTimeSeq}.000000Z` }],
          }),
          { status: 200 },
        );
      }
      if (init?.method === "GET") {
        return new Response(
          JSON.stringify({
            name: `projects/${PROJECT_ID}/databases/(default)/documents/${COLLECTION}/h-unit`,
            fields: docState,
            createTime: "2026-12-04T18:00:00.000000Z",
            updateTime: `2026-12-04T18:00:0${updateTimeSeq}.000000Z`,
          }),
          { status: 200 },
        );
      }
      return new Response("not found", { status: 404 });
    };

    const timers = new Map<number, { fn: () => void; delay: number }>();
    let nextTimerId = 1;
    const fakeSetTimeout = ((fn: () => void, delay?: number) => {
      const id = nextTimerId++;
      timers.set(id, { fn, delay: delay ?? 0 });
      return id as unknown as ReturnType<typeof setTimeout>;
    }) as typeof globalThis.setTimeout;
    const fakeClearTimeout = ((id: ReturnType<typeof setTimeout>) => {
      timers.delete(id as unknown as number);
    }) as typeof globalThis.clearTimeout;

    const stream = new PassThrough();
    const errors: Array<{ line?: string; error: unknown }> = [];
    const donePromise = consumeProgress({
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      token: "test-token",
      fetch: mockFetch,
      input: stream,
      throttleMs: 2_000,
      ttlMs: 60_000,
      now: () => nowMs,
      setTimeout: fakeSetTimeout,
      clearTimeout: fakeClearTimeout,
      onError: (error, ctx) => errors.push({ error, line: ctx.line }),
    });
    drainAfter(t, stream, donePromise);

    const waitMicro = () => new Promise((r) => setTimeout(r, 10));

    // Malformed lines, non-objects, missing type, and unknown event types must not crash.
    stream.write("{broken json\n");
    stream.write("null\n");
    stream.write("123\n");
    stream.write('{"at":"2026-12-04T18:00:00Z"}\n');
    stream.write('{"type":"unknown_debug","event_ids":["h-unit"],"extra":true}\n');
    await waitMicro();
    assert.equal(commits.length, 0);

    // Split a valid started event across UTF-8 chunks -> claims immediately.
    const startedBytes = Buffer.from(
      `${JSON.stringify({
        type: "started",
        at: new Date(nowMs).toISOString(),
        event_ids: ["h-unit"],
        agent: "claude",
        model: "claude-sonnet-4",
        extraField: "ignored",
      })}\n`,
      "utf8",
    );
    stream.write(startedBytes.subarray(0, 18));
    stream.write(startedBytes.subarray(18));
    await waitMicro();
    assert.equal(commits.length, 1);
    assert.equal((commits[0]!.fields.claimedBy as { stringValue: string }).stringValue, "claude/claude-sonnet-4");

    // Step #1 writes immediately (leading edge).
    nowMs += 100;
    stream.write(
      `${JSON.stringify({
        type: "step",
        at: new Date(nowMs).toISOString(),
        event_ids: ["h-unit"],
        kind: "read",
        words: "Reading scene.ts",
      })}\n`,
    );
    await waitMicro();
    assert.equal(commits.length, 2);
    assert.equal((commits[1]!.fields.progressKind as { stringValue: string }).stringValue, "read");
    assert.equal((commits[1]!.fields.progressStep as { stringValue: string }).stringValue, "Reading scene.ts");

    // Rapid step + saying within throttleMs (2000ms) are throttled and coalesced (0 new commits yet).
    nowMs += 300;
    stream.write(
      `${JSON.stringify({
        type: "step",
        at: new Date(nowMs).toISOString(),
        event_ids: ["h-unit"],
        kind: "edit",
        words: "Editing lights.ts",
      })}\n`,
    );
    nowMs += 300;
    stream.write(
      `${JSON.stringify({
        type: "saying",
        at: new Date(nowMs).toISOString(),
        event_ids: ["h-unit"],
        words: "Found shadow bias 😀",
      })}\n`,
    );
    await waitMicro();
    assert.equal(commits.length, 2, "rapid step and saying within throttleMs must not write immediately");
    assert.equal(timers.size, 1, "trailing flush timer should be scheduled");

    // Fire trailing flush timer after window -> coalesces both progressStep and progressMessage into 1 commit.
    nowMs += 1_400;
    const [timerEntry] = [...timers.values()];
    timers.clear();
    timerEntry!.fn();
    await waitMicro();
    assert.equal(commits.length, 3);
    assert.equal((commits[2]!.fields.progressKind as { stringValue: string }).stringValue, "saying");
    assert.equal((commits[2]!.fields.progressStep as { stringValue: string }).stringValue, "Editing lights.ts");
    assert.equal(
      (commits[2]!.fields.progressMessage as { stringValue: string }).stringValue,
      "Found shadow bias 😀",
    );

    // Burst followed immediately by ended cancels pending flush timer and cleans up.
    nowMs += 100;
    stream.write(
      `${JSON.stringify({
        type: "step",
        at: new Date(nowMs).toISOString(),
        event_ids: ["h-unit"],
        kind: "test",
        words: "Running tests",
      })}\n`,
    );
    await waitMicro();
    assert.equal(commits.length, 3);
    assert.equal(timers.size, 1);

    nowMs += 100;
    stream.write(
      `${JSON.stringify({
        type: "ended",
        at: new Date(nowMs).toISOString(),
        event_ids: ["h-unit"],
        outcome: "failed",
        why: "Command exited 1",
      })}\n`,
    );
    stream.end();

    const summary = await donePromise;
    assert.equal(timers.size, 0, "ended must cancel pending throttled flush timer");
    assert.equal(commits.length, 4, "throttled step before ended must not flush separately");
    assert.equal(
      (commits[3]!.fields.progressError as { stringValue: string }).stringValue,
      "Command exited 1",
    );
    assert.equal((commits[3]!.fields.state as { stringValue: string }).stringValue, "pending");
    assert.ok(summary.linesSkipped >= 4);
    assert.equal(summary.eventsRead, 7);
    assert.equal(summary.writesCommitted, 4);
    assert.equal(errors.length, 1);
  });

  it("consumeProgress drives live reactive RoomMessage progress, renews claims, and protects done handoffs (emulator)", async (t) => {
    const app = initializeApp(
      { projectId: PROJECT_ID, apiKey: "fake-api-key" },
      `collab-progress-${Date.now()}`,
    );
    const db = initializeFirestore(app, {});
    const { hostname, port } = parseHostPort(env.firestoreHost);
    connectFirestoreEmulator(db, hostname, port, {
      mockUserToken: { user_id: "alice", sub: "alice", email: "alice@example.com" },
    });

    const sig = browserRoomThreadSignal(db, COLLECTION, "Lyra");
    const owner = env.owner();

    try {
      await seedDocsBatch(env, [
        {
          id: "h-done",
          roomId: "Lyra",
          authorKind: "person",
          state: "done",
          text: "Already finished",
          createdAt: new Date("2026-12-04T17:00:00.000Z"),
        },
        {
          id: "h-noted",
          roomId: "Lyra",
          authorKind: "person",
          state: "noted",
          text: "Queued note",
          createdAt: new Date("2026-12-04T17:00:30.000Z"),
        },
      ]);

      const h1 = await browserSendHandoff(db, COLLECTION, {
        roomId: "Lyra",
        text: "Adjust key light",
        uid: "alice",
        id: "h-prog-1",
      });
      const h2 = await browserSendHandoff(db, COLLECTION, {
        roomId: "Lyra",
        text: "Check shadows",
        uid: "alice",
        id: "h-prog-2",
      });

      await waitForSignalValue(
        sig,
        (rows) => rows.length === 4,
        "initial 4 docs in Lyra room",
      );

      let nowMs = Date.parse("2026-12-04T18:10:00.000Z");
      const stream = new PassThrough();
      const consumerPromise = consumeProgress({
        host: env.firestoreHost,
        projectId: PROJECT_ID,
        collectionPath: COLLECTION,
        input: stream,
        ttlMs: 30_000,
        throttleMs: 0,
        now: () => nowMs,
      });
      drainAfter(t, stream, consumerPromise);

      // 1. started claims pending handoffs immediately and skips done/noted docs.
      stream.write(
        `${JSON.stringify({
          type: "started",
          at: new Date(nowMs).toISOString(),
          event_ids: [h1.id, h2.id, "h-done", "h-noted", "missing-doc"],
          run: "run-1",
          agent: "codex",
          model: "gpt-5.3-codex",
          effort: "high",
        })}\n`,
      );

      const afterStart = await waitForSignalValue(
        sig,
        (rows) =>
          rows.find((r) => r.id === h1.id)?.state === "claimed" &&
          rows.find((r) => r.id === h2.id)?.state === "claimed",
        "reactive claimed state after started",
      );
      const startedH1 = afterStart.find((r) => r.id === h1.id)!;
      assert.equal(startedH1.claimedBy, "codex/gpt-5.3-codex");
      const firstExpiryMs = Date.parse(String(await owner.getDoc(`${COLLECTION}/${h1.id}`).then((d) => d?.claimExpiresAt)));
      assert.equal(firstExpiryMs, nowMs + 30_000);
      assert.equal(afterStart.find((r) => r.id === "h-done")?.claimedBy, undefined);
      assert.equal(afterStart.find((r) => r.id === "h-noted")?.state, "noted");

      // 2. step and saying update live progress fields in place without adding chat messages.
      nowMs += 5_000;
      stream.write(
        `${JSON.stringify({
          type: "step",
          at: new Date(nowMs).toISOString(),
          event_ids: [h1.id, h2.id, "h-done"],
          kind: "search",
          words: "Searching shaders",
        })}\n`,
      );
      nowMs += 3_000;
      stream.write(
        `${JSON.stringify({
          type: "saying",
          at: new Date(nowMs).toISOString(),
          event_ids: [h1.id, h2.id],
          words: "Updating directional light rig",
        })}\n`,
      );

      const afterProgress = await waitForSignalValue(
        sig,
        (rows) => {
          const r = rows.find((x) => x.id === h1.id);
          return r?.progressKind === "saying" && r?.progressStep === "Searching shaders";
        },
        "reactive step and saying progress fields",
      );
      assert.equal(afterProgress.length, 4, "progress events must not append temporary chat messages");
      assert.equal(afterProgress.find((r) => r.id === h1.id)?.progressMessage, "Updating directional light rig");
      assert.equal(afterProgress.find((r) => r.id === "h-done")?.progressKind, undefined);

      // 3. heartbeat extends claimExpiresAt and updates progressAt.
      nowMs += 20_000;
      const hbIso = new Date(nowMs).toISOString();
      stream.write(
        `${JSON.stringify({
          type: "heartbeat",
          at: hbIso,
          event_ids: [h1.id, h2.id],
        })}\n`,
      );

      await waitForSignalValue(
        sig,
        (rows) => {
          const r = rows.find((x) => x.id === h1.id);
          return r?.progressAt != null && Date.parse(String((r.progressAt as { toDate?: () => Date }).toDate?.() ?? r.progressAt)) === nowMs;
        },
        "heartbeat progressAt update",
      );
      const hbDoc = await owner.getDoc(`${COLLECTION}/${h1.id}`);
      assert.equal(Date.parse(String(hbDoc?.claimExpiresAt)), nowMs + 30_000);

      // 4. Mark h1 done via replyHandoff before ended -> reply clears progress, and ended never overwrites h1.
      const reply = await replyHandoff({
        host: env.firestoreHost,
        projectId: PROJECT_ID,
        collectionPath: COLLECTION,
        handoffId: h1.id,
        text: "Adjusted key light.",
        authorName: "codex/gpt-5.3-codex",
      });

      const h1Done = await owner.getDoc(`${COLLECTION}/${h1.id}`);
      assert.equal(h1Done?.state, "done");
      assert.equal(h1Done?.replyId, reply.replyId);
      assert.equal(h1Done?.progressKind, undefined);
      assert.equal(h1Done?.progressStep, undefined);
      assert.equal(h1Done?.progressMessage, undefined);

      // 5. ended arrives with outcome "completed" for [h1, h2]: h1 stays done untouched, h2 clears active progress and claim.
      nowMs += 2_000;
      stream.write(
        `${JSON.stringify({
          type: "ended",
          at: new Date(nowMs).toISOString(),
          event_ids: [h1.id, h2.id],
          outcome: "completed",
        })}\n`,
      );
      stream.end();

      const result = await consumerPromise;
      assert.ok(result.handoffsProtected >= 2, "h-done, h-noted, and h1 after reply must be protected");

      const h1Final = await owner.getDoc(`${COLLECTION}/${h1.id}`);
      assert.equal(h1Final?.state, "done");
      assert.equal(h1Final?.replyId, reply.replyId);
      assert.equal(h1Final?.progressError, undefined);

      const h2Final = await owner.getDoc(`${COLLECTION}/${h2.id}`);
      assert.equal(h2Final?.state, "pending");
      assert.equal(h2Final?.claimedBy, undefined);
      assert.equal(h2Final?.claimExpiresAt, undefined);
      assert.equal(h2Final?.progressKind, undefined);
      assert.equal(h2Final?.progressStep, undefined);
      assert.equal(h2Final?.progressMessage, undefined);
      assert.equal(h2Final?.progressAt, undefined);
      assert.equal(h2Final?.progressError, undefined);
    } finally {
      sig.dispose();
      await terminate(db);
      await deleteApp(app);
    }
  });

  it("consumeProgress records progressError and clears claim on failure/stop, then clears error on restart", async (t) => {
    const app = initializeApp(
      { projectId: PROJECT_ID, apiKey: "fake-api-key" },
      `collab-fail-${Date.now()}`,
    );
    const db = initializeFirestore(app, {});
    const { hostname, port } = parseHostPort(env.firestoreHost);
    connectFirestoreEmulator(db, hostname, port, {
      mockUserToken: { user_id: "alice", sub: "alice", email: "alice@example.com" },
    });

    const sig = browserRoomThreadSignal(db, COLLECTION, "Orin");
    const owner = env.owner();

    try {
      await seedDocsBatch(env, [
        {
          id: "h-fail",
          roomId: "Orin",
          authorKind: "person",
          state: "pending",
          text: "Run failing build",
          createdAt: new Date("2026-12-04T18:20:00.000Z"),
        },
        {
          id: "h-stop",
          roomId: "Orin",
          authorKind: "person",
          state: "pending",
          text: "Stopped halfway",
          createdAt: new Date("2026-12-04T18:20:10.000Z"),
        },
      ]);

      const stream1 = new PassThrough();
      const p1 = consumeProgress({
        host: env.firestoreHost,
        projectId: PROJECT_ID,
        collectionPath: COLLECTION,
        input: stream1,
        throttleMs: 0,
      });
      drainAfter(t, stream1, p1);

      stream1.write(
        `${JSON.stringify({
          type: "started",
          at: "2026-12-04T18:20:15Z",
          event_ids: ["h-fail", "h-stop"],
          agent: "claude",
        })}\n`,
      );
      stream1.write(
        `${JSON.stringify({
          type: "step",
          at: "2026-12-04T18:20:16Z",
          event_ids: ["h-fail", "h-stop"],
          kind: "command",
          words: "cargo test",
        })}\n`,
      );
      stream1.write(
        `${JSON.stringify({
          type: "ended",
          at: "2026-12-04T18:20:20Z",
          event_ids: ["h-fail"],
          outcome: "failed",
          why: "cargo test failed with exit code 101",
        })}\n`,
      );
      stream1.write(
        `${JSON.stringify({
          type: "ended",
          at: "2026-12-04T18:20:21Z",
          event_ids: ["h-stop"],
          outcome: "stopped",
        })}\n`,
      );
      stream1.end();
      await p1;

      const afterFailure = await waitForSignalValue(
        sig,
        (rows) =>
          rows.find((r) => r.id === "h-fail")?.progressError === "cargo test failed with exit code 101" &&
          rows.find((r) => r.id === "h-stop")?.progressError === "Collaborator turn stopped before finishing",
        "reactive failure cleanup",
      );

      for (const id of ["h-fail", "h-stop"]) {
        const msg = afterFailure.find((r) => r.id === id)!;
        assert.equal(msg.state, "pending");
        assert.equal(msg.claimedBy, undefined);
        assert.equal(msg.claimExpiresAt, undefined);
        assert.equal(msg.progressKind, undefined);
        assert.equal(msg.progressStep, undefined);
        assert.equal(msg.progressMessage, undefined);
        assert.equal(msg.progressAt, undefined);
      }

      // Starting a new turn on h-fail clears the previous progressError cleanly.
      const stream2 = new PassThrough();
      stream2.end(
        `${JSON.stringify({
          type: "started",
          at: "2026-12-04T18:21:00Z",
          event_ids: ["h-fail"],
          agent: "claude",
          model: "claude-opus-4",
        })}\n`,
      );
      await consumeProgress({
        host: env.firestoreHost,
        projectId: PROJECT_ID,
        collectionPath: COLLECTION,
        input: stream2,
      });

      const restarted = await owner.getDoc(`${COLLECTION}/h-fail`);
      assert.equal(restarted?.state, "claimed");
      assert.equal(restarted?.claimedBy, "claude/claude-opus-4");
      assert.equal(restarted?.progressError, undefined);
    } finally {
      sig.dispose();
      await terminate(db);
      await deleteApp(app);
    }
  });

  it("consumeProgress ignores dot-segment traversal event_ids", async () => {
    const requestedUrls: string[] = [];
    const mockFetch: typeof fetch = async (input) => {
      requestedUrls.push(String(input));
      return new Response(JSON.stringify({}), { status: 200 });
    };
    const stream = new PassThrough();
    stream.end(
      `${JSON.stringify({
        type: "started",
        at: "2026-12-05T03:00:00Z",
        event_ids: [".", "..", "nested/id", "valid-id"],
        agent: "claude",
      })}\n`,
    );
    await consumeProgress({
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      host: "127.0.0.1:1",
      input: stream,
      fetch: mockFetch,
    });
    assert.equal(requestedUrls.length, 1);
    assert.ok(requestedUrls[0]!.endsWith("/valid-id"), `unexpected URL: ${requestedUrls[0]}`);
  });

  it("bounds consumeProgress docStates with settled eviction and LRU cap (unit)", async () => {
    const docs = new Map<string, Record<string, unknown>>();
    const mockFetch: typeof globalThis.fetch = async (url, init) => {
      const urlStr = String(url);
      if (urlStr.endsWith(":commit")) {
        const body = JSON.parse(String(init?.body ?? "{}")) as {
          writes: Array<{ update?: { name: string } }>;
        };
        return new Response(
          JSON.stringify({
            writeResults: body.writes.map(() => ({ updateTime: "2026-12-06T14:00:01.000000Z" })),
          }),
          { status: 200 },
        );
      }
      if (init?.method === "GET") {
        const id = urlStr.split("/").pop() ?? "";
        if (!docs.has(id)) {
          docs.set(id, {
            roomId: { stringValue: "Lyra" },
            authorKind: { stringValue: "person" },
            state: { stringValue: "pending" },
          });
        }
        return new Response(
          JSON.stringify({
            name: `projects/${PROJECT_ID}/databases/(default)/documents/${COLLECTION}/${id}`,
            fields: docs.get(id),
            createTime: "2026-12-06T14:00:00.000000Z",
            updateTime: "2026-12-06T14:00:00.000000Z",
          }),
          { status: 200 },
        );
      }
      return new Response("not found", { status: 404 });
    };

    // 1. Settled entries are evicted after ended drains.
    const settledStream = new PassThrough();
    for (let i = 0; i < 6; i++) {
      settledStream.write(
        `${JSON.stringify({ type: "started", at: "2026-12-06T14:00:00Z", event_ids: [`s-${i}`], agent: "a" })}\n`,
      );
      settledStream.write(
        `${JSON.stringify({ type: "ended", at: "2026-12-06T14:00:01Z", event_ids: [`s-${i}`], outcome: "completed" })}\n`,
      );
    }
    settledStream.end();
    const settledSummary = await consumeProgress({
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      host: "127.0.0.1:1",
      input: settledStream,
      maxDocStates: 4,
      fetch: mockFetch,
    });
    assert.equal(settledSummary.docStatesSize, 0);
    assert.equal(settledSummary.docStatesEvicted, 6);
    assert.equal(settledSummary.peakDocStates, 1);

    // 2. Long-lived turns without ended stay bounded by LRU cap maxDocStates.
    const lruStream = new PassThrough();
    for (let i = 0; i < 12; i++) {
      lruStream.write(
        `${JSON.stringify({ type: "started", at: "2026-12-06T14:00:00Z", event_ids: [`open-${i}`], agent: "a" })}\n`,
      );
    }
    lruStream.end();
    const lruSummary = await consumeProgress({
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      host: "127.0.0.1:1",
      input: lruStream,
      maxDocStates: 4,
      fetch: mockFetch,
    });
    assert.equal(lruSummary.peakDocStates, 4);
    assert.equal(lruSummary.docStatesSize, 4);
    assert.equal(lruSummary.docStatesEvicted, 8);
  });
});
