// arch: none — emulator-free tests of the collab-cli.mjs entry: its exports against collab-cli.d.mts, and the injected clock.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";
import * as entry from "./collab-cli.mjs";
import { type WaitHandoffEvent, waitHandoffs } from "./collab-cli.mjs";

/** Value names `collab-cli.d.mts` declares; throws on an `export` line it cannot classify. */
function declaredValueNames(text: string): string[] {
  const names: string[] = [];
  for (const line of text.split("\n")) {
    if (!/^\s*export\b/.test(line)) continue;
    const value = /^export (?:declare )?(?:const|let|var|class|function|async function) ([A-Za-z_$][\w$]*)/.exec(line);
    if (value) {
      names.push(value[1]);
      continue;
    }
    if (/^export (?:declare )?(?:interface|type) [A-Za-z_$]/.test(line)) continue;
    throw new Error(`collab-cli.d.mts: an export line this test cannot read: ${line}`);
  }
  return [...new Set(names)];
}

/** The names products import from `crux/store-web/collab-cli.mjs` (crux#594 keeps them). */
const PRODUCT_NAMES = [
  "DEFAULT_MAX_PER_ROOM",
  "DEFAULT_MAX_TOTAL",
  "DEFAULT_MAX_TASKS",
  "DEFAULT_MAX_DOC_STATES",
  "DEFAULT_CLAIM_TTL_MS",
  "DEFAULT_HEARTBEAT_INTERVAL_MS",
  "DEFAULT_PROGRESS_THROTTLE_MS",
  "DEFAULT_INITIAL_BACKOFF_MS",
  "DEFAULT_MAX_BACKOFF_MS",
  "CollabCliError",
  "watchCollection",
  "encodeCursor",
  "decodeCursor",
  "toWaitLine",
  "waitHandoffs",
  "claimHandoff",
  "renewClaim",
  "replyHandoff",
  "pruneRooms",
  "consumeProgress",
];

describe("collab-cli.mjs exports", () => {
  it("declares in collab-cli.d.mts every name collab-cli.mjs exports, and no other", () => {
    const declared = declaredValueNames(
      readFileSync(new URL("./collab-cli.d.mts", import.meta.url), "utf8"),
    ).sort();
    const exported = Object.keys(entry).sort();
    assert.ok(exported.length > 0 && declared.length > 0, "read no exports or no declarations");
    assert.deepEqual(
      exported.filter((n) => !declared.includes(n)),
      [],
      "exported by collab-cli.mjs with no declaration in collab-cli.d.mts",
    );
    assert.deepEqual(
      declared.filter((n) => !exported.includes(n)),
      [],
      "declared in collab-cli.d.mts but not exported by collab-cli.mjs",
    );
  });

  it("keeps the 20 names products import", () => {
    assert.deepEqual(Object.keys(entry).sort(), [...PRODUCT_NAMES].sort());
  });

  it("reads value declarations and refuses export lines it cannot classify", () => {
    assert.deepEqual(
      declaredValueNames(
        "export const A: number;\nexport class B {}\nexport function c(): void;\nexport function c(x: 1): void;\nexport interface D {}\nexport type E = 1;\n",
      ),
      ["A", "B", "c"],
    );
    assert.throws(() => declaredValueNames("export { a } from './x.mjs';\n"), /cannot read/);
    assert.throws(() => declaredValueNames("export default 1;\n"), /cannot read/);
  });
});

/** A clock whose timers fire only when the test says, recording every wait asked of it. */
function fakeClock() {
  let next = 1;
  const pending = new Map<number, { fn: () => void; ms: number }>();
  const asked: number[] = [];
  const cleared: number[] = [];
  const setTimeout = ((fn: () => void, ms?: number) => {
    const id = next++;
    pending.set(id, { fn, ms: ms ?? 0 });
    asked.push(ms ?? 0);
    return id;
  }) as unknown as typeof globalThis.setTimeout;
  const clearTimeout = ((id?: number) => {
    if (id !== undefined && pending.delete(id)) cleared.push(id);
  }) as unknown as typeof globalThis.clearTimeout;
  const fire = (ms: number) => {
    for (const [id, timer] of pending) {
      if (timer.ms === ms) {
        pending.delete(id);
        timer.fn();
        return;
      }
    }
    throw new Error(`no pending ${ms} ms timer; pending: ${[...pending.values()].map((t) => t.ms).join(", ")}`);
  };
  return { setTimeout, clearTimeout, asked, cleared, pending, fire };
}

/** Lets every settled promise and queued I/O callback run, on no clock. */
async function settle() {
  for (let i = 0; i < 20; i++) await new Promise((r) => setImmediate(r));
}

function webChannelFrame(payload: unknown): string {
  const json = JSON.stringify(payload);
  return `${json.length}\n${json}`;
}

describe("streamHandoffs waits on the clock it is given", () => {
  it("backs off, ends its session and reconnects on the given setTimeout, with no real timer", async () => {
    const BACKOFF_MS = 3_600_000;
    const clock = fakeClock();
    const calls: string[] = [];
    const fetch = (async (input: string | URL, init?: RequestInit) => {
      const url = String(input);
      const kind = url.includes("TYPE=terminate")
        ? "terminate"
        : init?.method === "GET"
          ? "back"
          : "open";
      calls.push(kind);
      if (kind === "open") {
        return new Response(webChannelFrame([[0, ["c", "SID-1", "", 8]]]), { status: 200 });
      }
      if (kind === "back") {
        return new Response(JSON.stringify({ error: { status: "UNAVAILABLE", message: "busy" } }), { status: 503 });
      }
      return new Response("", { status: 200 });
    }) as typeof globalThis.fetch;

    const reconnects: number[] = [];
    let reconnected: () => void = () => {};
    const controller = new AbortController();
    const stream = waitHandoffs({
      stream: true,
      projectId: "clock-test",
      collectionPath: "collab_rooms",
      baseUrl: "http://127.0.0.1:9",
      fetch,
      signal: controller.signal,
      initialBackoffMs: BACKOFF_MS,
      maxBackoffMs: BACKOFF_MS,
      setTimeout: clock.setTimeout,
      clearTimeout: clock.clearTimeout,
      onReconnect: (info) => {
        reconnects.push(info.delayMs);
        reconnected();
      },
    }) as AsyncGenerator<WaitHandoffEvent>;
    const first = stream.next();
    first.catch(() => {});

    try {
      await new Promise<void>((r) => {
        reconnected = r;
      });
      await settle();
      assert.deepEqual(calls, ["open", "back", "terminate"]);
      assert.deepEqual(reconnects, [BACKOFF_MS]);
      // The session's end is bounded by a 1 s timer on the given clock, set and then cleared.
      assert.ok(clock.asked.includes(1_000), `asked of the given clock: ${clock.asked.join(", ")}`);
      // The backoff waits on the given clock: nothing more is fetched until the test fires it.
      assert.deepEqual(
        [...clock.pending.values()].map((t) => t.ms),
        [BACKOFF_MS],
        "the reconnect backoff is not waiting on the given setTimeout",
      );
      await settle();
      assert.equal(calls.length, 3);

      const second = new Promise<void>((r) => {
        reconnected = r;
      });
      clock.fire(BACKOFF_MS);
      await second;
      assert.deepEqual(calls, ["open", "back", "terminate", "open", "back", "terminate"]);
      assert.deepEqual(reconnects, [BACKOFF_MS, BACKOFF_MS]);
    } finally {
      controller.abort();
      await stream.return(undefined);
    }
    assert.equal(clock.pending.size, 0, "abort clears the pending backoff on the given clock");
  });
});
