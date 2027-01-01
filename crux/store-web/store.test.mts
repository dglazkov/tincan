// arch: none — unit and rules-test harness verification suite for store-web.

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { Signal } from "@lit-labs/signals";
import {
  assetPath,
  hashSha256Hex,
  mediaUrlSignal,
  readPageConfig,
  signedUrlResolver,
} from "./index.ts";
import {
  RulesTestError,
  SERVER_TIMESTAMP,
  assertFails,
  assertSucceeds,
  createRulesTestEnv,
  mintCustomJwt,
  mintGoogleJwt,
} from "./rules-test.mjs";

const FIRESTORE_RULES = `rules_version = '2';
service cloud.firestore {
  match /databases/{database}/documents {
    match /users/{uid} {
      allow read: if request.auth != null && request.auth.uid == uid;
      allow create, update: if request.auth != null
        && request.auth.uid == uid
        && request.auth.token.email_verified == true
        && request.resource.data.by == request.auth.uid
        && request.resource.data.at == request.time;
    }
    match /acl/{docId} {
      allow read: if request.auth != null;
      allow write: if request.auth != null && request.auth.token.role == 'editor';
    }
    match /locked/{id} {
      allow read, write: if false;
    }
    match /demos/{id} {
      allow get, list: if resource.data.public == true;
      allow get, list: if request.auth != null && resource.data.owner == request.auth.uid;
      allow write: if request.auth != null;
    }
    match /users/{uid}/notes/{noteId} {
      allow list, write: if request.auth != null && request.auth.uid == uid;
    }
  }
}
`;

const STORAGE_RULES = `rules_version = '2';
service firebase.storage {
  match /b/{bucket}/o {
    match /blobs/{sha256} {
      allow read: if request.auth != null
        && firestore.get(/databases/(default)/documents/acl/shared).data.readers.hasAny([request.auth.uid]);
      allow create: if request.auth != null
        && resource == null
        && firestore.exists(/databases/(default)/documents/acl/shared)
        && firestore.get(/databases/(default)/documents/acl/shared).data.writers.hasAny([request.auth.uid]);
      allow update, delete: if false;
    }
    match /public/{allPaths=**} {
      allow read: if true;
      allow write: if request.auth != null && request.auth.token.role == 'editor';
    }
  }
}
`;

describe("readPageConfig", () => {
  it("reads config from globalThis or process.env and rejects missing projectId", () => {
    const g = globalThis as { FIREBASE_WEBAPP_CONFIG?: unknown };
    const prevGlobal = g.FIREBASE_WEBAPP_CONFIG;
    const prevEnv = process.env.FIREBASE_WEBAPP_CONFIG;
    try {
      delete g.FIREBASE_WEBAPP_CONFIG;
      delete process.env.FIREBASE_WEBAPP_CONFIG;
      assert.throws(() => readPageConfig(), /Missing Firebase page config/);

      g.FIREBASE_WEBAPP_CONFIG = {
        projectId: "p-global",
        storageBucket: "p-global.appspot.com",
        sandboxHost: "p-global-content.web.app",
      };
      assert.equal(readPageConfig().projectId, "p-global");
      assert.equal(readPageConfig().sandboxHost, "p-global-content.web.app");

      delete g.FIREBASE_WEBAPP_CONFIG;
      process.env.FIREBASE_WEBAPP_CONFIG = JSON.stringify({ projectId: "p-env" });
      assert.equal(readPageConfig().projectId, "p-env");
    } finally {
      if (prevGlobal === undefined) delete g.FIREBASE_WEBAPP_CONFIG;
      else g.FIREBASE_WEBAPP_CONFIG = prevGlobal;
      if (prevEnv === undefined) delete process.env.FIREBASE_WEBAPP_CONFIG;
      else process.env.FIREBASE_WEBAPP_CONFIG = prevEnv;
    }
  });
});

describe("mediaUrlSignal", () => {
  it("transitions idle -> loading -> ready, cancels stale resolutions, and refreshes before expiry", async () => {
    const asset = new Signal.State<string | null>(null);
    let nowMs = 1_000_000;
    const scheduled: Array<{ fn: () => void; delay: number }> = [];
    const cleared = new Set<number>();
    let nextTimerId = 1;
    let calls = 0;
    const abortedSignals: boolean[] = [];

    const sig = mediaUrlSignal(
      asset,
      async (path, { signal }) => {
        calls += 1;
        const callId = calls;
        signal.addEventListener("abort", () => {
          abortedSignals.push(true);
        });
        if (path === "blobs/slow") {
          await new Promise((r) => setTimeout(r, 40));
          return `https://storage.example/${path}`;
        }
        return {
          url: `https://signed.example/${path}?v=${callId}`,
          expiresAt: new Date(nowMs + 10_000).toISOString(),
        };
      },
      {
        refreshBeforeMs: 2_000,
        now: () => nowMs,
        setTimeout: ((fn: () => void, delay?: number) => {
          const id = nextTimerId++;
          scheduled.push({ fn, delay: delay ?? 0 });
          return id as unknown as ReturnType<typeof setTimeout>;
        }) as typeof globalThis.setTimeout,
        clearTimeout: ((id: ReturnType<typeof setTimeout>) => {
          cleared.add(id as unknown as number);
        }) as typeof globalThis.clearTimeout,
      },
    );

    assert.equal(sig.get().status, "idle");
    assert.equal(sig.get().url, undefined);

    // Trigger slow request, then supersede immediately to prove AbortSignal cancellation.
    asset.set("blobs/slow");
    await Promise.resolve();
    assert.equal(sig.get().status, "loading");

    asset.set("blobs/fast");
    await new Promise((r) => setTimeout(r, 15));
    assert.ok(abortedSignals.length >= 1);
    assert.equal(sig.get().status, "ready");
    assert.equal(sig.get().url, "https://signed.example/blobs/fast?v=2");
    assert.equal(scheduled.at(-1)?.delay, 8_000);

    // Advance virtual clock and fire pre-expiry refresh.
    nowMs += 8_000;
    scheduled.at(-1)!.fn();
    await new Promise((r) => setTimeout(r, 5));
    assert.equal(sig.get().status, "ready");
    assert.equal(sig.get().url, "https://signed.example/blobs/fast?v=3");

    // Dispose stops future updates and clears pending refresh timers.
    sig.dispose();
    assert.equal(sig.disposed, true);
    assert.ok(cleared.size >= 1);
    asset.set("blobs/after-dispose");
    await new Promise((r) => setTimeout(r, 10));
    assert.equal(sig.get().url, "https://signed.example/blobs/fast?v=3");
  });

  it("signedUrlResolver calls server with bearer token and parses { url, expiresAt }", async () => {
    const server = createServer((req, res) => {
      const url = new URL(req.url!, "http://127.0.0.1");
      if (req.headers.authorization !== "Bearer tok-123") {
        res.writeHead(403);
        res.end("forbidden");
        return;
      }
      const path = url.searchParams.get("path");
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          url: `http://127.0.0.1/signed/${path}`,
          expiresAt: new Date(Date.now() + 60_000).toISOString(),
        }),
      );
    });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const port = (server.address() as { port: number }).port;

    try {
      const resolver = signedUrlResolver(`http://127.0.0.1:${port}/media`, {
        getIdToken: async () => "tok-123",
      });
      const asset = new Signal.State({ path: "blobs/abc" });
      assert.equal(assetPath(asset.get()), "blobs/abc");

      const sig = mediaUrlSignal(asset, resolver);
      try {
        const deadline = Date.now() + 2_000;
        while (sig.get().status === "loading" && Date.now() < deadline) {
          await new Promise((r) => setTimeout(r, 10));
        }
        assert.equal(sig.get().status, "ready");
        assert.equal(sig.get().url, "http://127.0.0.1/signed/blobs/abc");
        assert.equal(typeof sig.get().expiresAt, "number");
      } finally {
        sig.dispose();
      }
    } finally {
      await new Promise<void>((resolve) => server.close(() => resolve()));
    }
  });
});

describe("rules-test.mjs harness", () => {
  it("mints unsigned Google and custom JWTs and enforces Firestore + cross-service Storage rules", async () => {
    const googleJwt = mintGoogleJwt("u-1", {
      email: "u1@example.com",
      projectId: "proj-test",
    });
    const googlePayload = JSON.parse(
      Buffer.from(googleJwt.split(".")[1]!, "base64url").toString("utf8"),
    );
    assert.equal(googlePayload.sub, "u-1");
    assert.equal(googlePayload.email_verified, true);
    assert.equal(googlePayload.firebase.sign_in_provider, "google.com");

    const customJwt = mintCustomJwt("svc-1", { role: "editor" }, { projectId: "proj-test" });
    const customPayload = JSON.parse(
      Buffer.from(customJwt.split(".")[1]!, "base64url").toString("utf8"),
    );
    assert.equal(customPayload.sub, "svc-1");
    assert.equal(customPayload.role, "editor");
    assert.equal(customPayload.firebase.sign_in_provider, "custom");

    const env = await createRulesTestEnv({
      projectId: "rules-unit",
      firestoreRules: FIRESTORE_RULES,
      storageRules: STORAGE_RULES,
    });

    try {
      const anon = env.unauthenticated();
      const alice = env.google("alice", { email: "alice@example.com", emailVerified: true });
      const unverified = env.google("alice", { email: "alice@example.com", emailVerified: false });
      const bob = env.google("bob", { email: "bob@example.com", emailVerified: true });
      const editor = env.custom("editor-1", { role: "editor" });

      // Firestore rules: unauthenticated denied, verified owner with SERVER_TIMESTAMP allowed, unverified denied.
      await assertFails(anon.getDoc("users/alice"));
      await assertFails(anon.setDoc("users/alice", { by: "alice", at: SERVER_TIMESTAMP }));
      await assertFails(unverified.setDoc("users/alice", { by: "alice", at: SERVER_TIMESTAMP }));
      await assertFails(alice.setDoc("users/alice", { by: "alice", at: new Date() }));

      await assertSucceeds(alice.setDoc("users/alice", { by: "alice", at: SERVER_TIMESTAMP, name: "Alice" }));
      const aliceDoc = await assertSucceeds(alice.getDoc<{ name: string; at: Date }>("users/alice"));
      assert.equal(aliceDoc?.name, "Alice");
      assert.ok(aliceDoc?.at instanceof Date);

      await assertFails(bob.getDoc("users/alice"));
      await assertFails(bob.setDoc("users/alice", { by: "bob", at: SERVER_TIMESTAMP }));

      // Cross-service Storage rules reading Firestore ACL document.
      await assertFails(alice.upload("blobs/hash1", "hello", { contentType: "text/plain" }));
      await assertFails(alice.setDoc("acl/shared", { writers: ["alice"], readers: ["alice"] }));
      await assertSucceeds(editor.setDoc("acl/shared", { writers: ["alice"], readers: ["alice"] }));

      // First upload allowed (create); overwrite denied (allow update: if false); bob denied; alice read allowed.
      await assertSucceeds(alice.upload("blobs/hash1", "hello", { contentType: "text/plain" }));
      await assertFails(alice.upload("blobs/hash1", "overwrite", { contentType: "text/plain" }));
      await assertFails(bob.download("blobs/hash1"));
      const downloaded = await assertSucceeds(alice.downloadText("blobs/hash1"));
      assert.equal(downloaded, "hello");

      // assertFails rejects when an operation actually succeeds, or when a non-permission error occurs.
      await assert.rejects(() => assertFails(alice.getDoc("users/alice")), /succeeded/);
      await assert.rejects(() => assertFails(alice.download("blobs/missing")), /unexpected error/);

      // State reset clears Firestore and Storage cleanly between tests.
      await env.clear();
      await env.withSecurityRulesDisabled(async (admin) => {
        assert.equal(await admin.getDoc("users/alice"), undefined);
        const listed = await admin.listStorage();
        assert.equal(listed.items.length, 0);
      });

      // Mutation check: loosening storage.rules makes previously denied upload pass (failing assertFails).
      await env.loadStorageRules(
        STORAGE_RULES.replace(
          "firestore.get(/databases/(default)/documents/acl/shared).data.writers.hasAny([request.auth.uid])",
          "true",
        ),
      );
      await assertSucceeds(editor.setDoc("acl/shared", { writers: [], readers: [] }));
      await assert.rejects(
        () => assertFails(bob.upload("blobs/hash2", "bypassed")),
        /succeeded/,
      );
    } finally {
      await env.close();
    }
  });

  it("binds inline storageRules to a custom bucket, reloads them, and clears its objects (crux#584)", async () => {
    const denyAll = `rules_version = '2';
service firebase.storage { match /b/{b}/o { match /{p=**} { allow read, write: if false; } } }`;
    const allowAll = denyAll.replace("if false", "if true");
    const env = await createRulesTestEnv({
      projectId: "custom-proj",
      bucket: "custom-proj-media",
      storageRules: denyAll,
    });
    try {
      const anon = env.unauthenticated();
      await assertFails(anon.upload("secret.txt", "pwned"));
      await assertFails(anon.download("secret.txt"));

      await env.loadStorageRules(allowAll);
      await assertSucceeds(anon.upload("open.txt", "open"));
      await env.loadStorageRules(denyAll);
      await assertFails(anon.upload("again.txt", "pwned"));

      await assertSucceeds(env.owner().upload("secret.txt", "kept"));
      await env.clearStorage();
      await assert.rejects(() => env.owner().downloadText("secret.txt"));
      assert.equal((await env.owner().listStorage()).items.length, 0);
    } finally {
      await env.close();
    }
  });

  it("judges a custom bucket's storageRulesPath against projectId's Firestore, and reloads them (crux#584)", async () => {
    const env = await createRulesTestEnv({
      projectId: "custom-proj2",
      bucket: "custom-proj2-media",
      forceSpawn: true,
      firestoreRulesPath: new URL("../../scaffold/store/firestore.rules", import.meta.url).pathname,
      storageRulesPath: new URL("../../scaffold/store/storage.rules", import.meta.url).pathname,
    });
    try {
      const alice = env.google("alice", { email: "alice@example.com", emailVerified: true });
      const bob = env.google("bob", { email: "bob@example.com", emailVerified: true });
      const body = "alice's blob";
      const sha = createHash("sha256").update(body).digest("hex");

      await assertFails(alice.upload(`blobs/alice/${sha}`, body));
      await assertSucceeds(env.owner().setDoc("uploads/alice", { allowUpload: true }));
      await assertSucceeds(alice.upload(`blobs/alice/${sha}`, body));
      await assertFails(bob.upload(`blobs/bob/${"0".repeat(64)}`, "bob's blob"));
      await assertFails(bob.upload("anything.txt", "x"));

      await env.loadStorageRules(`rules_version = '2';
service firebase.storage { match /b/{b}/o { match /{p=**} { allow read, write: if true; } } }`);
      await assertSucceeds(bob.upload("anything.txt", "x"));
    } finally {
      await env.close();
    }
  });

  it("judges a custom bucket shared by two projects on one emulator by the last loadStorageRules (crux#607)", async () => {
    const marked = `rules_version = '2';
service firebase.storage { match /b/{b}/o { match /{p=**} {
  allow read, write: if request.auth != null
    && firestore.exists(/databases/(default)/documents/marks/$(request.auth.uid));
} } }`;
    const denyAll = `rules_version = '2';
service firebase.storage { match /b/{b}/o { match /{p=**} { allow read, write: if false; } } }`;
    const first = await createRulesTestEnv({ projectId: "shared-a", bucket: "shared-media", storageRules: denyAll });
    try {
      const host = first.host;
      assert.ok(host);
      // Eight buckets each way, so a pick by map order passes all sixteen once in 65,536 runs.
      for (let i = 0; i < 8; i++) {
        const bucket = `shared-media-${i}`;
        const a = await createRulesTestEnv({ projectId: "shared-a", bucket, host, storageRules: denyAll });
        const b = await createRulesTestEnv({ projectId: "shared-b", bucket, host, storageRules: marked });
        try {
          // A user of each loop's own, as marks outlive close().
          const uid = `bob-${i}`;
          await assertSucceeds(b.owner().setDoc(`marks/${uid}`, {}));
          const bob = b.google(uid, { email: `${uid}@example.com`, emailVerified: true });
          // The second environment's rules judge, reading the second's Firestore.
          await assertSucceeds(bob.upload("probe.txt", "hello"));
          await assertFails(b.unauthenticated().upload("probe.txt", "hello"));
          // Loaded again, the first environment's rules judge, reading the first's Firestore, where bob has no mark.
          await a.loadStorageRules(marked);
          await assertFails(bob.upload("again.txt", "hello"));
          await assertSucceeds(a.owner().setDoc(`marks/${uid}`, {}));
          await assertSucceeds(bob.upload("again.txt", "hello"));
          await a.loadStorageRules(denyAll);
          await assertFails(bob.upload("denied.txt", "hello"));
          await b.loadStorageRules(marked);
          await assertSucceeds(bob.upload("denied.txt", "hello"));
        } finally {
          await b.close();
          await a.close();
        }
      }
    } finally {
      await first.close();
    }
  });

  it("clears a custom bucket's objects even with no Storage rules loaded (crux#584)", async () => {
    const env = await createRulesTestEnv({ projectId: "custom-proj3", bucket: "custom-proj3-media" });
    try {
      await assertSucceeds(env.owner().upload("left.txt", "behind"));
      assert.equal((await env.owner().listStorage()).items.length, 1);
      await env.clear();
      assert.equal((await env.owner().listStorage()).items.length, 0);
    } finally {
      await env.close();
    }
  });

  it("runs structured queries via runQuery and enforces allow list rules", async () => {
    const env = await createRulesTestEnv({
      projectId: "rules-run-query",
      firestoreRules: FIRESTORE_RULES,
    });
    try {
      const anon = env.unauthenticated();
      const alice = env.google("alice", { email: "alice@example.com", emailVerified: true });
      const bob = env.google("bob", { email: "bob@example.com", emailVerified: true });

      await env.withSecurityRulesDisabled(async (admin) => {
        await admin.setDoc("demos/pub-1", {
          public: true,
          owner: "alice",
          title: "Public One",
          count: 1,
          tags: ["a", "b"],
        });
        await admin.setDoc("demos/pub-2", {
          public: true,
          owner: "bob",
          title: "Public Two",
          count: 2,
        });
        await admin.setDoc("demos/priv-1", {
          public: false,
          owner: "alice",
          title: "Alice Private",
          count: 3,
        });
        await admin.setDoc("users/alice/notes/n1", { text: "secret" });
      });

      const publicDocs = await assertSucceeds(
        anon.runQuery<{
          public: boolean;
          owner: string;
          title: string;
          count: number;
          tags?: string[];
        }>({
          from: [{ collectionId: "demos" }],
          where: {
            fieldFilter: {
              field: { fieldPath: "public" },
              op: "EQUAL",
              value: { booleanValue: true },
            },
          },
          orderBy: [{ field: { fieldPath: "count" }, direction: "ASCENDING" }],
        }),
      );
      assert.deepEqual(publicDocs, [
        {
          id: "pub-1",
          path: "demos/pub-1",
          data: {
            public: true,
            owner: "alice",
            title: "Public One",
            count: 1,
            tags: ["a", "b"],
          },
        },
        {
          id: "pub-2",
          path: "demos/pub-2",
          data: {
            public: true,
            owner: "bob",
            title: "Public Two",
            count: 2,
          },
        },
      ]);

      const bobOwned = await assertSucceeds(
        bob.runQuery<{ owner: string; title: string }>({
          from: [{ collectionId: "demos" }],
          where: {
            fieldFilter: {
              field: { fieldPath: "owner" },
              op: "EQUAL",
              value: { stringValue: "bob" },
            },
          },
        }),
      );
      assert.deepEqual(bobOwned.map((doc) => doc.id), ["pub-2"]);

      // Unfiltered and mismatched queries fail with RulesTestError (403 PERMISSION_DENIED).
      for (const deniedCall of [
        () => anon.runQuery({ from: [{ collectionId: "demos" }] }),
        () => bob.runQuery({ from: [{ collectionId: "demos" }] }),
        () =>
          anon.runQuery({
            from: [{ collectionId: "demos" }],
            where: {
              fieldFilter: {
                field: { fieldPath: "public" },
                op: "EQUAL",
                value: { booleanValue: false },
              },
            },
          }),
        () =>
          bob.runQuery({
            from: [{ collectionId: "demos" }],
            where: {
              fieldFilter: {
                field: { fieldPath: "owner" },
                op: "EQUAL",
                value: { stringValue: "alice" },
              },
            },
          }),
      ]) {
        const err = await assertFails(deniedCall());
        assert.ok(err instanceof RulesTestError);
        assert.equal(err.status, 403);
        assert.equal(err.code, "PERMISSION_DENIED");
      }

      // Empty query result ignores the non-document terminator response entry.
      await env.clearFirestore();
      const empty = await assertSucceeds(
        anon.runQuery({
          from: [{ collectionId: "demos" }],
          where: {
            fieldFilter: {
              field: { fieldPath: "public" },
              op: "EQUAL",
              value: { booleanValue: true },
            },
          },
        }),
      );
      assert.deepEqual(empty, []);

      // Subcollection queries with parent document path respect rules.
      await env.withSecurityRulesDisabled(async (admin) => {
        await admin.setDoc("users/alice/notes/n1", { text: "secret" });
      });
      const aliceNotes = await assertSucceeds(
        alice.runQuery<{ text: string }>({ from: [{ collectionId: "notes" }] }, { parent: "users/alice" }),
      );
      assert.deepEqual(aliceNotes, [
        { id: "n1", path: "users/alice/notes/n1", data: { text: "secret" } },
      ]);
      const bobNotesErr = await assertFails(
        bob.runQuery({ from: [{ collectionId: "notes" }] }, { parent: "users/alice" }),
      );
      assert.ok(bobNotesErr instanceof RulesTestError);

      // Non-permission REST errors surface as RulesTestError and are not treated as permission denials.
      await assert.rejects(
        () =>
          assertFails(
            anon.runQuery({
              from: [{ collectionId: "demos" }],
              limit: -1,
            }),
          ),
        /unexpected error/,
      );
      const invalidErr = await assertFails(
        anon.runQuery({ from: [{ collectionId: "demos" }], limit: -1 }),
        { status: 400, code: "INVALID_ARGUMENT" },
      );
      assert.ok(invalidErr instanceof RulesTestError);

      // Broken rule check: loosening allow list makes unfiltered query succeed and assertFails reject.
      await env.loadFirestoreRules(
        FIRESTORE_RULES.replace(
          "allow get, list: if resource.data.public == true;",
          "allow get, list: if true;",
        ),
      );
      await assert.rejects(
        () => assertFails(anon.runQuery({ from: [{ collectionId: "demos" }] })),
        /succeeded/,
      );
    } finally {
      await env.close();
    }
  });

  it("times out stalled emulator HTTP requests with RulesTestError diagnostics", async () => {
    const pending: Array<import("node:http").ServerResponse> = [];
    const server = createServer((_req, res) => {
      pending.push(res);
    });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", () => resolve()));
    const addr = server.address();
    assert.ok(addr && typeof addr === "object");

    const env = await createRulesTestEnv({
      host: `127.0.0.1:${addr.port}`,
      requestTimeoutMs: 50,
    });
    try {
      await assert.rejects(
        () => env.withSecurityRulesDisabled((admin) => admin.getDoc("users/alice")),
        (err: unknown) =>
          err instanceof RulesTestError &&
          err.code === "timeout" &&
          err.message.includes("Firestore getDoc(users/alice)") &&
          err.message.includes("timed out after 50ms"),
      );
      await assert.rejects(
        () => env.clearFirestore(),
        (err: unknown) =>
          err instanceof RulesTestError &&
          err.code === "timeout" &&
          err.message.includes("Clear Firestore emulator"),
      );
    } finally {
      await env.close();
      for (const res of pending) res.destroy();
      server.closeAllConnections?.();
      await new Promise<void>((resolve) => server.close(() => resolve()));
    }
  });

  it("surfaces post-startup premature emulator exit status and stderr on subsequent requests", async () => {
    const dir = mkdtempSync(join(tmpdir(), "crux-rules-exit-"));
    const fakeBin = join(dir, "fake-emulator.mjs");
    writeFileSync(
      fakeBin,
      [
        "#!/usr/bin/env node",
        'import { createServer } from "node:http";',
        "const server = createServer((req, res) => {",
        '  if (req.url?.includes("/trigger/exit")) {',
        '    process.stderr.write("simulated emulator crash\\n");',
        "    req.socket.destroy();",
        "    server.close();",
        "    process.exit(42);",
        "  }",
        "  res.writeHead(404).end();",
        "});",
        'server.listen(0, "127.0.0.1", () => {',
        "  const addr = server.address();",
        '  process.stdout.write(`API endpoint: http://127.0.0.1:${addr.port}\\n`);',
        "});",
        "",
      ].join("\n"),
      "utf8",
    );
    chmodSync(fakeBin, 0o755);

    const env = await createRulesTestEnv({
      forceSpawn: true,
      bin: fakeBin,
      requestTimeoutMs: 2_000,
    });
    try {
      await assert.rejects(
        () => env.withSecurityRulesDisabled((admin) => admin.getDoc("trigger/exit")),
        (err: unknown) => err instanceof RulesTestError,
      );
      // Wait briefly for the child's exit event to deliver code and stderr if ECONNRESET arrived first.
      await new Promise((resolve) => setTimeout(resolve, 100));
      await assert.rejects(
        () => env.withSecurityRulesDisabled((admin) => admin.getDoc("users/alice")),
        (err: unknown) =>
          err instanceof RulesTestError &&
          err.code === "emulator-exited" &&
          err.message.includes("code=42") &&
          err.message.includes("simulated emulator crash"),
      );
    } finally {
      await env.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  // Each case is a process of its own, as a project's rules test is: it catches the error, has no env to close, and must
  // end by itself. Only what still runs keeps the unref'd timer alive to say so, and its exit stops the emulator.
  const LOAD_AND_END = `
    import { readFileSync } from "node:fs";
    import { createRulesTestEnv } from ${JSON.stringify(new URL("./rules-test.mjs", import.meta.url).href)};
    setTimeout(() => {
      console.log("STILL RUNNING " + process.getActiveResourcesInfo());
      process.exit(1);
    }, 30_000).unref();
    try {
      await createRulesTestEnv({ forceSpawn: true, ...JSON.parse(process.argv[1]) });
      console.log("LOADED");
    } catch (err) {
      console.log("FAILED " + err.message);
      console.log("LEFT " + readFileSync("/proc/self/task/" + process.pid + "/children", "utf8").trim());
      console.log("GUARDS " + process.listenerCount("exit"));
    }
  `;

  function assertEndsAfterFailedLoad(options: Record<string, unknown>, expected: RegExp) {
    const run = spawnSync(process.execPath, ["--input-type=module", "-e", LOAD_AND_END, JSON.stringify(options)], {
      encoding: "utf8",
    });
    const said = `${run.stdout}${run.stderr}`;
    assert.match(said, expected);
    assert.match(said, /^LEFT $/m, "the emulator was still running as the error came");
    assert.match(said, /^GUARDS 0$/m, "the exit guard of a stopped emulator was left");
    assert.doesNotMatch(said, /STILL RUNNING/);
    assert.equal(run.status, 0, said);
  }

  it("ends the process when the emulator refuses firestore.rules", () => {
    assertEndsAfterFailedLoad({ firestoreRules: "not rules" }, /^FAILED Failed to load firestore\.rules/m);
  });

  it("ends the process when the emulator refuses storage.rules", () => {
    assertEndsAfterFailedLoad(
      { firestoreRules: FIRESTORE_RULES, storageRules: "not rules" },
      /^FAILED Failed to load storage\.rules/m,
    );
  });

  it("ends the process when the emulator stands still as the rules load", (t) => {
    const dir = mkdtempSync(join(tmpdir(), "crux-rules-stall-"));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const bin = join(dir, "stalled-emulator.mjs");
    // Stopped by SIGSTOP, as on a machine that stalls, so that SIGTERM alone does not end it.
    writeFileSync(
      bin,
      `#!/usr/bin/env node
import { createServer } from "node:http";
const server = createServer(() => process.kill(process.pid, "SIGSTOP"));
server.listen(0, "127.0.0.1", () => console.log("API endpoint: http://127.0.0.1:" + server.address().port));
`,
    );
    chmodSync(bin, 0o755);
    assertEndsAfterFailedLoad(
      { bin, firestoreRules: FIRESTORE_RULES, requestTimeoutMs: 200 },
      /^FAILED Load firestore\.rules failed \(timed out after 200ms\)$/m,
    );
  });

  it("leaves an emulator it did not start running when the rules fail to load", async () => {
    const first = await createRulesTestEnv({ forceSpawn: true, projectId: "load-shared" });
    try {
      await assert.rejects(
        createRulesTestEnv({ host: first.host, projectId: "load-shared", firestoreRules: "not rules" }),
        /Failed to load firestore\.rules/,
      );
      await first.owner().setDoc("users/alice", { by: "alice" });
      assert.deepEqual(await first.owner().getDoc("users/alice"), { by: "alice" });
    } finally {
      await first.close();
    }
  });

  it("gives the emulator 30 s to start, unless told otherwise", async (t) => {
    const dir = mkdtempSync(join(tmpdir(), "crux-rules-silent-"));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const bin = join(dir, "silent-emulator.sh");
    writeFileSync(bin, "#!/bin/sh\nexec sleep 30\n");
    chmodSync(bin, 0o755);
    t.mock.timers.enable({ apis: ["setTimeout"] });
    for (const [options, limit] of [
      [{}, 30_000],
      [{ startupTimeoutMs: 700 }, 700],
    ] as const) {
      const failures: string[] = [];
      void createRulesTestEnv({ forceSpawn: true, bin, ...options }).catch((err: Error) => {
        failures.push(err.message);
      });
      t.mock.timers.tick(limit - 1);
      await new Promise((resolve) => setImmediate(resolve));
      assert.deepEqual(failures, [], `gave up before ${limit} ms`);
      t.mock.timers.tick(1);
      await new Promise((resolve) => setImmediate(resolve));
      assert.equal(failures.length, 1, `did not give up at ${limit} ms`);
      assert.match(failures[0] ?? "", new RegExp(`did not print API endpoint within ${limit}ms`));
    }
  });

  it("gives each request 30 s, unless told otherwise", async (t) => {
    const timeout = t.mock.method(AbortSignal, "timeout", () =>
      AbortSignal.abort(new DOMException("timed out", "TimeoutError")),
    );
    const host = "127.0.0.1:9";
    await assert.rejects((await createRulesTestEnv({ host })).clearFirestore(), /timed out after 30000ms/);
    await assert.rejects(
      (await createRulesTestEnv({ host, requestTimeoutMs: 700 })).clearFirestore(),
      /timed out after 700ms/,
    );
    assert.deepEqual(timeout.mock.calls.map((call) => call.arguments), [[30_000], [700]]);
  });
});

describe("hashSha256Hex", () => {
  it("matches SHA-256 across padding boundaries and hashes Blobs via chunks without full arrayBuffer()", async () => {
    const cases = [
      new Uint8Array(0),
      new TextEncoder().encode("abc"),
      new Uint8Array(55).fill(0x61),
      new Uint8Array(56).fill(0x62),
      new Uint8Array(63).fill(0x63),
      new Uint8Array(64).fill(0x64),
      new Uint8Array(65).fill(0x65),
      new Uint8Array(128).map((_, i) => i & 0xff),
      new Uint8Array(150_000).map((_, i) => (i * 131 + 17) & 0xff),
    ];

    for (const data of cases) {
      const expected = createHash("sha256").update(data).digest("hex");
      const gotUint8 = await hashSha256Hex(data, 16_384);
      assert.equal(gotUint8.sha256, expected);
      assert.equal(gotUint8.size, data.byteLength);

      const gotBuffer = await hashSha256Hex(data.buffer.slice(0), 16_384);
      assert.equal(gotBuffer.sha256, expected);
    }

    // Prove Blob input is hashed strictly through slice() chunks and never calls whole-blob arrayBuffer().
    const payload = new Uint8Array(100_000).map((_, i) => (i * 37) & 0xff);
    const sliceCalls: Array<[number, number]> = [];
    const chunkOnlyBlob = {
      size: payload.byteLength,
      type: "application/octet-stream",
      arrayBuffer() {
        throw new Error("whole blob arrayBuffer() must not be called");
      },
      slice(start = 0, end = payload.byteLength) {
        sliceCalls.push([start, end]);
        return new Blob([payload.subarray(start, end)]);
      },
    } as unknown as Blob;

    const hashed = await hashSha256Hex(chunkOnlyBlob, 32_768);
    assert.equal(hashed.sha256, createHash("sha256").update(payload).digest("hex"));
    assert.equal(hashed.contentType, "application/octet-stream");
    assert.equal(hashed.size, payload.byteLength);
    assert.deepEqual(sliceCalls, [
      [0, 32_768],
      [32_768, 65_536],
      [65_536, 98_304],
      [98_304, 100_000],
    ]);
  });
});

describe("ready.sh", () => {
  it("skips npm ci when lockfile mtime bumps with identical bytes and reinstalls on lockfile or marker changes", (t) => {
    const root = mkdtempSync(join(tmpdir(), "store-ready-"));
    t.after(() => rmSync(root, { recursive: true, force: true }));
    const part = join(root, "crux/store-web");
    const bin = join(root, "bin");
    mkdirSync(part, { recursive: true });
    mkdirSync(bin);
    copyFileSync(join(import.meta.dirname, "ready.sh"), join(part, "ready.sh"));
    writeFileSync(join(part, "package-lock.json"), "{}\n");
    const runsFile = join(root, "runs");
    const brokenFile = join(root, "broken");
    const npm = join(bin, "npm");
    writeFileSync(
      npm,
      `#!/bin/sh
echo "$*" >> ${runsFile}
echo "added 1 package in 1s"
[ ! -e ${brokenFile} ] || { echo "npm failed" >&2; exit 7; }
mkdir -p node_modules && touch node_modules/.package-lock.json
`,
    );
    chmodSync(npm, 0o755);

    const run = () =>
      spawnSync("sh", ["crux/store-web/ready.sh"], {
        cwd: root,
        env: { ...process.env, PATH: `${bin}:${process.env.PATH}` },
        encoding: "utf8",
      });
    const runs = () => (existsSync(runsFile) ? readFileSync(runsFile, "utf8").trim().split("\n") : []);

    const first = run();
    assert.equal(first.status, 0);
    assert.equal(first.stdout, "");
    assert.equal(runs().length, 1);
    assert.ok(existsSync(join(part, "node_modules/.package-lock.sha256")));

    const later = new Date(Date.now() + 60_000);
    utimesSync(join(part, "package-lock.json"), later, later);
    utimesSync(join(part, "node_modules/.package-lock.json"), new Date(0), new Date(0));
    assert.equal(run().status, 0);
    assert.equal(runs().length, 1, "mtime bump with identical bytes must skip npm ci");

    writeFileSync(join(part, "package-lock.json"), '{"updated":true}\n');
    utimesSync(join(part, "package-lock.json"), new Date(0), new Date(0));
    assert.equal(run().status, 0);
    assert.equal(runs().length, 2, "changed lockfile bytes must trigger npm ci");

    rmSync(join(part, "node_modules/.package-lock.json"));
    assert.equal(run().status, 0);
    assert.equal(runs().length, 3, "missing .package-lock.json must trigger npm ci");

    writeFileSync(join(part, "package-lock.json"), '{"v":3}\n');
    writeFileSync(brokenFile, "");
    assert.equal(run().status, 7);
    rmSync(brokenFile);
    writeFileSync(join(part, "package-lock.json"), '{"updated":true}\n');
    assert.equal(run().status, 0);
    assert.equal(runs().length, 5, "reverted lockfile after failed install must still run npm ci");
  });
});
