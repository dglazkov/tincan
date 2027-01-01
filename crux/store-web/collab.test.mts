// arch: none — emulator-backed store-web collab tests, browser signals: roomThreadSignal, collabTasksSignal and the
// browser handoff writes, against the collab rules.
// The shared setup and the prune rule are in collab-setup.test.mts (crux#618).

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { deleteApp, initializeApp } from "firebase/app";
import { connectFirestoreEmulator, initializeFirestore, terminate } from "firebase/firestore";
import { replyHandoff } from "./collab-cli.mjs";
import {
  type RoomMessage,
  noteHandoff as browserNoteHandoff,
  roomThreadSignal as browserRoomThreadSignal,
  sendHandoff as browserSendHandoff,
} from "./index.ts";
import { assertFails, assertSucceeds } from "./rules-test.mjs";
import {
  COLLECTION,
  PROJECT_ID,
  parseHostPort,
  seedDocsBatch,
  waitForSignalValue,
} from "./collab-setup.test.mts";
import { env } from "./collab-env.test.mts";

describe("store-web collab: browser signals", () => {
  it("browser roomThreadSignal sorts client-side without composite indexes and sendHandoff respects rules", async () => {
    const app = initializeApp(
      { projectId: PROJECT_ID, apiKey: "fake-api-key" },
      `collab-browser-${Date.now()}`,
    );
    const db = initializeFirestore(app, {});
    const { hostname, port } = parseHostPort(env.firestoreHost);
    connectFirestoreEmulator(db, hostname, port, {
      mockUserToken: { user_id: "alice", sub: "alice", email: "alice@example.com" },
    });

    try {
      // Seed messages out of chronological order across two rooms (including same-timestamp tie-break).
      await seedDocsBatch(env, [
        {
          id: "m3",
          roomId: "Lyra",
          authorKind: "agent",
          state: "done",
          text: "third",
          createdAt: new Date("2026-11-27T10:03:00.000Z"),
        },
        {
          id: "m1",
          roomId: "Lyra",
          authorKind: "person",
          state: "done",
          text: "first",
          createdAt: new Date("2026-11-27T10:01:00.000Z"),
        },
        {
          id: "m2-b",
          roomId: "Lyra",
          authorKind: "person",
          state: "done",
          text: "second-b",
          createdAt: new Date("2026-11-27T10:02:00.000Z"),
        },
        {
          id: "m2-a",
          roomId: "Lyra",
          authorKind: "agent",
          state: "done",
          text: "second-a",
          createdAt: new Date("2026-11-27T10:02:00.000Z"),
        },
        {
          id: "other-room",
          roomId: "Orin",
          authorKind: "person",
          state: "pending",
          text: "wrong room",
          createdAt: new Date("2026-11-27T10:00:00.000Z"),
        },
      ]);

      const sig = browserRoomThreadSignal(db, COLLECTION, "Lyra");
      try {
        const initial = await waitForSignalValue(
          sig,
          (rows: RoomMessage[]) => rows.length === 4,
          "initial sorted Lyra thread",
        );
        assert.deepEqual(
          initial.map((r) => r.id),
          ["m1", "m2-a", "m2-b", "m3"],
        );

        // Browser sends a person handoff -> passes security rules and appends reactively at end.
        const sent = await browserSendHandoff(db, COLLECTION, {
          roomId: "Lyra",
          text: "Raise brow arch by 10%",
          context: { browArch: 0.65, starTake: "take-4" },
          authorName: "Dimitri",
          uid: "alice",
        });

        const stored = await env.owner().getDoc(`${COLLECTION}/${sent.id}`);
        assert.equal(stored?.authorKind, "person");
        assert.equal(stored?.state, "pending");
        assert.equal(stored?.uid, "alice");
        assert.equal(stored?.updatedBy, "alice");
        assert.equal(stored?.claimedBy, undefined);

        for (const badId of [".", "..", " . ", " .. ", " padded ", "a/b", "", "   "]) {
          await assert.rejects(
            () =>
              browserSendHandoff(db, COLLECTION, {
                id: badId,
                roomId: "Lyra",
                text: "bad id",
              }),
            /Invalid handoff document id/,
          );
          await assert.rejects(
            () =>
              browserNoteHandoff(db, COLLECTION, {
                id: badId,
                roomId: "Lyra",
                text: "bad id",
              }),
            /Invalid handoff document id/,
          );
        }

        const afterSend = await waitForSignalValue(
          sig,
          (rows: RoomMessage[]) => rows.some((r) => r.id === sent.id),
          "live handoff append",
        );
        assert.equal(afterSend.at(-1)?.id, sent.id);
        assert.equal(afterSend.at(-1)?.text, "Raise brow arch by 10%");

        // Agent replies via Node helper -> browser signal reflects both handoff done and new reply.
        await replyHandoff({
          host: env.firestoreHost,
          projectId: PROJECT_ID,
          collectionPath: COLLECTION,
          handoffId: sent.id,
          text: "Updated brow arch and rendered take-5.",
          authorName: "reverie-collab",
        });

        const afterReply = await waitForSignalValue(
          sig,
          (rows: RoomMessage[]) =>
            rows.length === 6 && rows.find((r) => r.id === sent.id)?.state === "done",
          "live agent reply append",
        );
        assert.equal(afterReply.at(-1)?.authorKind, "agent");
        assert.equal(afterReply.at(-1)?.text, "Updated brow arch and rendered take-5.");

        // Browser user cannot forge agent messages or claims under COLLAB_RULES.
        const aliceCtx = env.google("alice");
        await assertFails(
          aliceCtx.createDoc(`${COLLECTION}/forged-agent`, {
            roomId: "Lyra",
            authorKind: "agent",
            state: "done",
            text: "spoof",
            updatedBy: "alice",
          }),
        );
        await assertFails(
          aliceCtx.createDoc(`${COLLECTION}/forged-claim`, {
            roomId: "Lyra",
            authorKind: "person",
            state: "pending",
            updatedBy: "alice",
            claimedBy: "spoof",
          }),
        );
        await assertSucceeds(
          aliceCtx.createDoc(`${COLLECTION}/valid-rest-handoff`, {
            roomId: "Lyra",
            authorKind: "person",
            state: "pending",
            text: "via rest",
            updatedBy: "alice",
          }),
        );
      } finally {
        sig.dispose();
      }
    } finally {
      await terminate(db);
      await deleteApp(app);
    }
  });
});
