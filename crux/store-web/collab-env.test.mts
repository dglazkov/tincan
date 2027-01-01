// arch: none — the seven topics import this module once, together or run by file (crux#686).
// collab-reads imports the helpers in collab-setup, never these hooks.

import assert from "node:assert/strict";
import type { PassThrough } from "node:stream";
import { after, afterEach, before, beforeEach, type TestContext } from "node:test";
import { getApps } from "firebase/app";
import { COLLAB_RULES, PROJECT_ID } from "./collab-setup.test.mts";
import { type RulesTestEnv, createRulesTestEnv } from "./rules-test.mjs";

// Only the fixture can change rules or close the emulator. Keep the handle even if loading rules fails.
let emulator: RulesTestEnv;
export let env: Pick<RulesTestEnv, "projectId" | "firestoreHost" | "owner" | "google" | "clearFirestore">;

before(async () => {
  emulator = await createRulesTestEnv({ projectId: PROJECT_ID, forceSpawn: true });
  await emulator.loadFirestoreRules(COLLAB_RULES);
  const { projectId, firestoreHost, owner, google, clearFirestore } = emulator;
  env = Object.freeze({ projectId, firestoreHost, owner, google, clearFirestore });
});

beforeEach(async () => {
  await emulator.clear();
});

afterEach(() => {
  assert.deepEqual(getApps().map((app) => app.name), [], "a collaborator case left a Firebase app open");
});

after(async () => {
  await emulator?.close();
});

// A failed assertion can skip the end of the input. Let the consumer cancel its timers and
// drain its queued writes before another case clears the database.
export function drainAfter(t: TestContext, input: PassThrough, consumer: Promise<unknown>): void {
  t.after(async () => {
    if (!input.writableEnded) input.end();
    await consumer;
  });
}
