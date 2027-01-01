// arch: none — emulator-backed store-web collab tests, claims: concurrent claims, heartbeat renewal, and expired-claim
// takeover.
// The shared setup and the prune rule are in collab-setup.test.mts (crux#618).

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { type WaitHandoffEvent, claimHandoff, replyHandoff, waitHandoffs } from "./collab-cli.mjs";
import { COLLECTION, PROJECT_ID } from "./collab-setup.test.mts";
import { env } from "./collab-env.test.mts";

describe("store-web collab: claims", () => {
  it("rejects concurrent claims, supports heartbeat renewal, and wakes on expired-claim takeover", async () => {
    const owner = env.owner();
    await owner.setDoc(`${COLLECTION}/h-race`, {
      roomId: "Lyra",
      authorKind: "person",
      state: "pending",
      text: "Claim race",
    });

    const results = await Promise.allSettled([
      claimHandoff({
        host: env.firestoreHost,
        projectId: PROJECT_ID,
        collectionPath: COLLECTION,
        handoffId: "h-race",
        claimedBy: "agent-a",
        ttlMs: 5_000,
      }),
      claimHandoff({
        host: env.firestoreHost,
        projectId: PROJECT_ID,
        collectionPath: COLLECTION,
        handoffId: "h-race",
        claimedBy: "agent-b",
        ttlMs: 5_000,
      }),
    ]);

    const fulfilled = results.filter((r) => r.status === "fulfilled");
    const rejected = results.filter((r) => r.status === "rejected");
    assert.equal(fulfilled.length, 1, "exactly one concurrent claim must win");
    assert.equal(rejected.length, 1, "losing concurrent claim must be rejected");

    const winner = fulfilled[0]!.value;
    const loserName = winner.claimedBy === "agent-a" ? "agent-b" : "agent-a";

    // Heartbeat renewal extends claimExpiresAt while holding optimistic updateTime.
    const initialExpiry = Date.parse(winner.claimExpiresAt);
    // Waits for the renewal itself rather than for a while, so a busy machine only slows it (crux#589).
    const hb = winner.startHeartbeat({ intervalMs: 25, ttlMs: 10_000 });
    const hbDeadline = Date.now() + 20_000;
    while (Date.parse(winner.claimExpiresAt) <= initialExpiry && Date.now() < hbDeadline) {
      await new Promise((r) => setTimeout(r, 10));
    }
    hb.stop();
    assert.ok(Date.parse(winner.claimExpiresAt) > initialExpiry, "heartbeat must extend claimExpiresAt");

    // Non-expired claim rejects takeover by another agent.
    await assert.rejects(
      () =>
        claimHandoff({
          host: env.firestoreHost,
          projectId: PROJECT_ID,
          collectionPath: COLLECTION,
          handoffId: "h-race",
          claimedBy: loserName,
          ttlMs: 5_000,
        }),
      /already claimed/,
    );

    // Now test expired-claim takeover via waitHandoffs without polling. The claim's lifetime and the
    // stream's wake-up run on one fake clock, so how busy the machine is cannot expire it early (crux#589).
    let clockMs = Date.now();
    const claimedAtMs = clockMs;
    const timers = new Map<number, { fn: () => void; delay: number }>();
    let nextTimerId = 1;
    let onArm: (() => void) | undefined;
    const fakeSetTimeout = ((fn: () => void, delay?: number) => {
      const id = nextTimerId++;
      timers.set(id, { fn, delay: delay ?? 0 });
      onArm?.();
      return id as unknown as ReturnType<typeof setTimeout>;
    }) as typeof globalThis.setTimeout;
    const fakeClearTimeout = ((id: ReturnType<typeof setTimeout>) => {
      timers.delete(id as unknown as number);
    }) as typeof globalThis.clearTimeout;
    let streamTask: Promise<void> | undefined;
    const armed = () =>
      new Promise<{ fn: () => void; delay: number }>((resolve, reject) => {
        const deadline = setTimeout(() => reject(new Error("stream never armed its expiry timer")), 20_000);
        // A stream that ends here emitted before the claim expired.
        void streamTask?.then(
          () => {
            clearTimeout(deadline);
            reject(new Error(`stream emitted before expiry: ${expiredEvents.map((e) => e.id).join(",")}`));
          },
          (error) => {
            clearTimeout(deadline);
            reject(error);
          },
        );
        const check = () => {
          const pending = [...timers.values()];
          if (pending.length === 0) return;
          clearTimeout(deadline);
          onArm = undefined;
          assert.equal(pending.length, 1, "stream must arm exactly one expiry timer");
          resolve(pending[0]!);
        };
        onArm = check;
        check();
      });

    await owner.setDoc(`${COLLECTION}/h-expire`, {
      roomId: "Orin",
      authorKind: "person",
      state: "pending",
      text: "Expiring claim",
    });
    await claimHandoff({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      handoffId: "h-expire",
      claimedBy: "crashed-agent",
      ttlMs: 80,
      now: () => clockMs,
    });

    const ac = new AbortController();
    const expiredEvents: WaitHandoffEvent[] = [];
    streamTask = (async () => {
      for await (const ev of waitHandoffs({
        host: env.firestoreHost,
        projectId: PROJECT_ID,
        collectionPath: COLLECTION,
        stream: true,
        signal: ac.signal,
        now: () => clockMs,
        setTimeout: fakeSetTimeout,
        clearTimeout: fakeClearTimeout,
      })) {
        expiredEvents.push(ev);
        if (ev.id === "h-expire") break;
      }
    })();

    // Aborting on any failure ends the stream, so a broken wake fails at its assertion, not a hang.
    try {
      // The stream sees the live claim and sleeps until exactly its 80 ms expiry, emitting nothing.
      const first = await armed();
      assert.equal(first.delay, 80, "stream must wake exactly at the claim's expiry");
      assert.equal(expiredEvents.length, 0);

      // A wake 1 ms early (a timer firing before the clock reaches expiry) must not emit; it re-arms.
      clockMs = claimedAtMs + 79;
      timers.clear();
      first.fn();
      const second = await armed();
      assert.equal(second.delay, 1, "early wake must re-arm for the remaining 1 ms");
      assert.equal(expiredEvents.length, 0, "claim must not expire before claimExpiresAt");

      // At expiry the timer fires and yields the takeover event, with no new snapshot needed.
      clockMs = claimedAtMs + 80;
      timers.clear();
      second.fn();
      await streamTask;
    } finally {
      ac.abort();
      await streamTask.catch(() => {});
    }
    assert.equal(timers.size, 0, "the stream left an expiry timer armed");
    assert.equal(expiredEvents.length, 1);
    assert.equal(expiredEvents[0]!.id, "h-expire");
    assert.equal(expiredEvents[0]!.claimExpired, true);

    // Another agent can now take over the expired claim and complete it with replyHandoff.
    const takeover = await claimHandoff({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      handoffId: "h-expire",
      claimedBy: "rescue-agent",
      ttlMs: 5_000,
      now: () => clockMs,
    });
    assert.equal(takeover.claimedBy, "rescue-agent");

    const reply = await replyHandoff({
      host: env.firestoreHost,
      projectId: PROJECT_ID,
      collectionPath: COLLECTION,
      handoffId: "h-expire",
      text: "Recovered and finished",
      claimedBy: "rescue-agent",
    });
    assert.equal(reply.roomId, "Orin");

    const handoffAfter = await owner.getDoc(`${COLLECTION}/h-expire`);
    assert.equal(handoffAfter?.state, "done");
    assert.equal(handoffAfter?.replyId, reply.replyId);

    // Stale updateTime collision fails precondition check.
    await assert.rejects(
      () =>
        claimHandoff({
          host: env.firestoreHost,
          projectId: PROJECT_ID,
          collectionPath: COLLECTION,
          handoffId: "h-race",
          claimedBy: winner.claimedBy,
          renew: true,
          expectedUpdateTime: "1970-01-01T00:00:00.000000Z",
        }),
      /precondition/,
    );
  });
});
