// arch: none — Chrome end-to-end integration test for store-web against firestore-emulator.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, beforeEach, describe, it } from "node:test";
import { launch } from "../chrome/launch.ts";
import { createRulesTestEnv } from "./rules-test.mjs";

const here = import.meta.dirname;

const FIRESTORE_RULES = `rules_version = '2';
service cloud.firestore {
  match /databases/{database}/documents {
    match /items/{id} {
      allow read, write: if request.auth != null;
    }
    match /acl/{uid} {
      allow read, write: if request.auth != null && request.auth.uid == uid;
    }
    match /assets/{id} {
      allow read, write: if request.auth != null;
    }
    match /collab_tasks/{issueId} {
      allow read: if request.auth != null;
      allow create, update: if false;
      allow delete: if request.auth != null && resource.data.status == 'done';
    }
  }
}
`;

const STORAGE_RULES = `rules_version = '2';
service firebase.storage {
  match /b/{bucket}/o {
    match /blobs/{sha256} {
      allow read: if request.auth != null
        && firestore.get(/databases/(default)/documents/acl/$(request.auth.uid)).data.allowRead == true;
      allow create: if request.auth != null
        && resource == null
        && firestore.get(/databases/(default)/documents/acl/$(request.auth.uid)).data.allowUpload == true;
      allow update, delete: if false;
    }
    match /public/{sha256} {
      allow read: if true;
      allow create: if request.auth != null;
      allow update, delete: if false;
    }
    match /writeonly/{sha256} {
      allow read: if false;
      allow create: if request.auth != null && resource == null;
      allow update, delete: if false;
    }
    match /locked/{sha256} {
      allow read, write: if false;
    }
  }
}
`;

async function waitFor(fn: () => Promise<boolean>, label: string, timeoutMs = 8_000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (await fn()) return;
    await new Promise((r) => setTimeout(r, 40));
  }
  throw new Error(`Timed out waiting for: ${label}`);
}

describe("store-web in Chrome", () => {
  let env: Awaited<ReturnType<typeof createRulesTestEnv>>;
  let server: ReturnType<typeof createServer>;
  let origin: string;
  let browser: Awaited<ReturnType<typeof launch>>;
  let signedUrlCalls = 0;
  let verifyMode: "ok" | "delayed-ok" | "403" | "500" = "ok";
  let verifyStartedResolve: (() => void) | null = null;
  let verifyReleaseResolve: (() => void) | null = null;
  const issuedTokens = new Map<string, { path: string; expiresAtMs: number }>();

  before(async () => {
    const bundle = execFileSync(
      join(here, "node_modules/.bin/esbuild"),
      ["tests/page-app.ts", "--bundle", "--format=esm", "--target=es2022", "--log-level=error"],
      { cwd: here, encoding: "utf8", maxBuffer: 16 << 20 },
    );
    const signinBundle = execFileSync(
      join(here, "node_modules/.bin/esbuild"),
      ["tests/signin-app.ts", "--bundle", "--format=esm", "--target=es2022", "--log-level=error"],
      { cwd: here, encoding: "utf8", maxBuffer: 16 << 20 },
    );

    env = await createRulesTestEnv({
      projectId: "chrome-store-test",
      firestoreRules: FIRESTORE_RULES,
      storageRules: STORAGE_RULES,
    });

    server = createServer(async (req, res) => {
      const url = new URL(req.url!, "http://127.0.0.1");
      if (url.pathname === "/" || url.pathname === "/signin") {
        const cfg = JSON.stringify(
          env.clientConfig({
            authDomain: "chrome-store-test.firebaseapp.com",
            sandboxHost: "chrome-store-test-content.web.app",
          }),
        );
        const scriptSrc = url.pathname === "/signin" ? "/signin.js" : "/app.js";
        res.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
        res.end(
          `<!doctype html><meta charset="utf-8">` +
            `<script id="firebase-webapp-config" type="application/json">${cfg}</script>` +
            `<script type="module" src="${scriptSrc}"></script>`,
        );
        return;
      }
      if (url.pathname === "/favicon.ico") {
        res.writeHead(204);
        res.end();
        return;
      }
      if (url.pathname === "/app.js") {
        res.writeHead(200, { "Content-Type": "text/javascript; charset=utf-8" });
        res.end(bundle);
        return;
      }
      if (url.pathname === "/signin.js") {
        res.writeHead(200, { "Content-Type": "text/javascript; charset=utf-8" });
        res.end(signinBundle);
        return;
      }
      if (url.pathname === "/auth/verify") {
        if (verifyMode === "delayed-ok") {
          verifyStartedResolve?.();
          await new Promise<void>((resolve) => {
            verifyReleaseResolve = resolve;
          });
          res.writeHead(200, { "Content-Type": "application/json" });
          res.end(JSON.stringify({ ok: true }));
          return;
        }
        if (verifyMode === "403") {
          res.writeHead(403, { "Content-Type": "text/plain" });
          res.end("forbidden");
          return;
        }
        if (verifyMode === "500") {
          res.writeHead(500, { "Content-Type": "text/plain" });
          res.end("server error");
          return;
        }
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ ok: true }));
        return;
      }
      if (url.pathname === "/api/media-url") {
        const authHeader = req.headers.authorization ?? "";
        const token = authHeader.replace(/^Bearer\s+/i, "");
        const payloadRaw = token.split(".")[1];
        if (!payloadRaw) {
          res.writeHead(401);
          res.end("missing token");
          return;
        }
        const claims = JSON.parse(Buffer.from(payloadRaw, "base64url").toString("utf8"));
        const uid = claims.sub as string;
        const path = url.searchParams.get("path") ?? "";
        const acl = await env.owner().getDoc<{ allowRead?: boolean }>(`acl/${uid}`);
        if (!acl?.allowRead) {
          res.writeHead(403);
          res.end("acl denied");
          return;
        }
        signedUrlCalls += 1;
        const ttlMs = signedUrlCalls === 1 ? 1_800 : 60_000;
        const expiresAtMs = Date.now() + ttlMs;
        const ticket = `t${signedUrlCalls}`;
        issuedTokens.set(ticket, { path, expiresAtMs });
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(
          JSON.stringify({
            url: `${origin}/signed-media/${ticket}`,
            expiresAt: new Date(expiresAtMs).toISOString(),
          }),
        );
        return;
      }
      if (url.pathname.startsWith("/signed-media/")) {
        const ticket = url.pathname.slice("/signed-media/".length);
        const entry = issuedTokens.get(ticket);
        if (!entry || Date.now() > entry.expiresAtMs) {
          res.writeHead(403);
          res.end("expired");
          return;
        }
        const bytes = await env.owner().download(entry.path);
        res.writeHead(200, { "Content-Type": "text/plain" });
        res.end(bytes);
        return;
      }
      res.writeHead(404);
      res.end();
    });

    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    origin = `http://127.0.0.1:${(server.address() as { port: number }).port}`;
    browser = await launch();
  });

  beforeEach(async () => {
    signedUrlCalls = 0;
    verifyMode = "ok";
    verifyStartedResolve = null;
    verifyReleaseResolve = null;
    issuedTokens.clear();
    await env.clear();
  });

  after(async () => {
    await browser?.close();
    if (server) {
      await new Promise<void>((resolve) => server.close(() => resolve()));
    }
    await env?.close();
  });

  it("runs store-web live signals, offline optimistic writes, SHA-256 uploads, cross-service rules, and signed-URL refresh in Chrome", async () => {
    const context = await browser.newContext();
    try {
      const page = await context.newPage();
      const pageErrors: string[] = [];
      const consoleErrors: string[] = [];
      page.on("pageerror", (err) => pageErrors.push(err.message));
      page.on("console", (msg) => {
        if (msg.type() === "error") consoleErrors.push(msg.text());
      });

      await page.goto(origin, { waitUntil: "domcontentloaded" });
      await page.waitForFunction(() => Boolean((window as { __storeTest?: unknown }).__storeTest));

      const booted = await page.evaluate(() => window.__storeTest.boot());
      assert.ok(booted.uid);
      assert.equal(booted.iframeCount, 0, "Auth must not eagerly load popup iframe");
      assert.equal(booted.sandboxHost, "chrome-store-test-content.web.app");

      // Seed initial document via external owner writer before starting signals, then mutate externally.
      await env.owner().setDoc("items/live", { title: "v1", n: 1 });
      await page.evaluate(() => window.__storeTest.startSignals());

      await waitFor(async () => {
        const dom = await page.evaluate(() => window.__storeTest.getDom());
        return dom.docStatus === "ready" && dom.docTitle === "v1" && dom.docCache === "false";
      }, "initial live docSignal ready");

      // External writer mutates Firestore -> SignalWatcher UI updates immediately.
      await env.owner().setDoc("items/live", { title: "v2-external", n: 2 });
      await env.owner().setDoc("items/extra", { title: "second", n: 3 });
      await waitFor(async () => {
        const dom = await page.evaluate(() => window.__storeTest.getDom());
        return (
          dom.docTitle === "v2-external" &&
          dom.listItems === "live:v2-external:2|extra:second:3"
        );
      }, "external writer live update on docSignal and querySignal");

      // Dispose docSignal -> subsequent external mutation no longer updates docTitle, while querySignal still updates.
      await page.evaluate(() => window.__storeTest.disposeDocSignal());
      await env.owner().setDoc("items/live", { title: "v3-after-dispose", n: 2 });
      await waitFor(async () => {
        const dom = await page.evaluate(() => window.__storeTest.getDom());
        return dom.listItems.includes("v3-after-dispose");
      }, "querySignal updates after docSignal disposed");
      const afterDispose = await page.evaluate(() => window.__storeTest.getDom());
      assert.equal(afterDispose.docTitle, "v2-external", "disposed docSignal must stay frozen");

      const sigErrors = await page.evaluate(() => window.__storeTest.testSignalErrors());
      assert.equal(sigErrors.parseErrorMessage, "parse boom");
      assert.ok(sigErrors.permissionErrorMessage.length > 0);

      // Offline optimistic write -> immediate local cache update while offline, then synced to server.
      const offline = await page.evaluate(() => window.__storeTest.testOfflineOptimistic());
      assert.equal(offline.immediateTitle, "offline-draft");
      assert.equal(offline.immediateFromCache, true);
      await waitFor(async () => {
        const dom = await page.evaluate(() => window.__storeTest.getDom());
        return dom.offlineTitle === "offline-draft" && dom.offlineCache === "false";
      }, "offline optimistic write synced to server");
      const serverOfflineDoc = await env.owner().getDoc<{ title: string; n: number }>("items/offline");
      assert.deepEqual(serverOfflineDoc, { title: "offline-draft", n: 42 });

      // SHA-256 Storage upload + cross-service rules deny/allow + deduplication + signed-URL media loading.
      const errorsBeforeStorage = consoleErrors.length;
      const storageResult = await page.evaluate(() => window.__storeTest.testStorageAndMedia());
      assert.equal(errorsBeforeStorage, 0, `Unexpected console errors before storage check: ${consoleErrors.join("; ")}`);
      assert.equal(storageResult.deniedBeforeAcl, true);
      // Only the intentional 403 deny check and write-once deduplication probe emit HTTP 403 logs.
      assert.ok(
        consoleErrors.every((msg) => msg.includes("403 (Forbidden)")),
        `Unexpected non-403 console errors: ${consoleErrors.join("; ")}`,
      );
      const expectedSha = createHash("sha256")
        .update("crux reactive media payload")
        .digest("hex");
      assert.equal(storageResult.asset.sha256, expectedSha);
      assert.equal(storageResult.asset.path, `blobs/${expectedSha}`);
      assert.equal(storageResult.asset.contentType, "text/plain");
      assert.equal(storageResult.asset.size, Buffer.byteLength("crux reactive media payload"));
      assert.deepEqual(storageResult.dedupAsset, storageResult.asset);
      assert.equal(storageResult.fetchedText, "crux reactive media payload");
      assert.equal(storageResult.publicFetchedText, "public hello");

      const largeExpectedBytes = new Uint8Array(260_000);
      for (let i = 0; i < largeExpectedBytes.length; i++) {
        largeExpectedBytes[i] = (i * 73 + 11) & 0xff;
      }
      const largeExpectedSha = createHash("sha256").update(largeExpectedBytes).digest("hex");
      assert.equal(storageResult.chunkedAsset.sha256, largeExpectedSha);
      assert.equal(storageResult.chunkedAsset.path, `writeonly/${largeExpectedSha}`);
      assert.equal(storageResult.chunkedAsset.size, 260_000);
      assert.ok(
        storageResult.progressEvents.length >= 1,
        "expected uploadBytesResumable onProgress events",
      );
      const lastProgress = storageResult.progressEvents.at(-1)!;
      assert.equal(lastProgress.totalBytes, 260_000);
      assert.equal(lastProgress.bytesTransferred, 260_000);
      assert.equal(storageResult.readDeniedWithoutExists, true);
      assert.deepEqual(storageResult.dedupViaExistsPrecheck, storageResult.chunkedAsset);
      assert.deepEqual(storageResult.dedupViaExistsRace, storageResult.chunkedAsset);
      assert.equal(storageResult.deniedWhenExistsFalse, true);

      // Poisoned same-length bytes planted by a signed-in attacker with an upload grant must
      // never be reused by uploadContentAddressed (both readable and allow-read-false prefixes).
      const honestText = "honest-browser-payload-32-bytes!";
      const poisonedText = "poison-browser-payload-32-bytes!";
      assert.equal(Buffer.byteLength(honestText), Buffer.byteLength(poisonedText));
      const honestSha = createHash("sha256").update(honestText).digest("hex");

      const writeOnlyText = "honest-writeonly-payload-32byte!";
      const poisonedWriteOnlyText = "poison-writeonly-payload-32byte!";
      assert.equal(Buffer.byteLength(writeOnlyText), Buffer.byteLength(poisonedWriteOnlyText));
      const writeOnlySha = createHash("sha256").update(writeOnlyText).digest("hex");

      const attacker = env.google("attacker", {
        email: "attacker@example.com",
        emailVerified: true,
      });
      await env.owner().setDoc("acl/attacker", { allowUpload: true, allowRead: false });
      await attacker.upload(`blobs/${honestSha}`, poisonedText, {
        contentType: "text/plain",
        metadata: { sha256: honestSha },
      });
      await attacker.upload(`writeonly/${writeOnlySha}`, poisonedWriteOnlyText, {
        contentType: "text/plain",
        metadata: { sha256: writeOnlySha },
      });

      const poisonResult = await page.evaluate(
        ({ h, w }) => window.__storeTest.testPoisonedBlobRejected(h, w),
        { h: honestText, w: writeOnlyText },
      );
      assert.equal(poisonResult.blobsRejected, true);
      assert.match(poisonResult.blobsError, /sha256/i);
      assert.equal(poisonResult.writeOnlyRejected, true);
      assert.ok(poisonResult.writeOnlyError.length > 0);
      assert.ok(
        consoleErrors.every((msg) => msg.includes("403 (Forbidden)")),
        `Unexpected non-403 console errors after poison check: ${consoleErrors.join("; ")}`,
      );
      const errorsAfterPoison = consoleErrors.length;

      // Wait for mediaUrlSignal automatic pre-expiry refresh (1800ms TTL, refreshBeforeMs 1200ms -> ~600ms).
      await waitFor(async () => {
        const dom = await page.evaluate(() => window.__storeTest.getDom());
        return signedUrlCalls >= 2 && dom.signedUrl.endsWith("/signed-media/t2");
      }, "mediaUrlSignal pre-expiry signed URL refresh");
      assert.equal(
        consoleErrors.length,
        errorsAfterPoison,
        `Unexpected console errors after storage check: ${consoleErrors.slice(errorsAfterPoison).join("; ")}`,
      );

      // Live collabTasksSignal + dismissCollabTask / dismissCollabTasks under Firestore rules in Chrome.
      await env.owner().setDoc("collab_tasks/101", {
        issue: 101,
        project: "reverie",
        title: "Running task",
        url: "https://nerd.glazkov.ai/#/p/reverie/101",
        status: "running",
        eventIds: ["h1"],
        stepKind: "edit",
        stepWords: "Sculpting rocks",
        openedAt: new Date("2026-12-06T12:00:00Z"),
      });
      await env.owner().setDoc("collab_tasks/102", {
        issue: 102,
        project: "reverie",
        title: "Done task A",
        url: "https://nerd.glazkov.ai/#/p/reverie/102",
        status: "done",
        eventIds: ["h2"],
        outcome: "Shipped A",
        openedAt: new Date("2026-12-06T12:01:00Z"),
        closedAt: new Date("2026-12-06T12:02:00Z"),
      });
      await env.owner().setDoc("collab_tasks/103", {
        issue: 103,
        project: "reverie",
        title: "Done task B",
        url: "https://nerd.glazkov.ai/#/p/reverie/103",
        status: "done",
        eventIds: ["h3"],
        outcome: "Shipped B",
        openedAt: new Date("2026-12-06T12:02:00Z"),
        closedAt: new Date("2026-12-06T12:03:00Z"),
      });

      await waitFor(async () => {
        const dom = await page.evaluate(() => window.__storeTest.getDom());
        return (
          dom.tasksItems.includes("101:running:Sculpting rocks") &&
          dom.tasksItems.includes("102:done:Shipped A") &&
          dom.tasksItems.includes("103:done:Shipped B")
        );
      }, "live collabTasksSignal updates in Chrome");

      // Non-done task cannot be dismissed by browser rules; done task dismisses live.
      const denyCode = await page.evaluate(() => window.__storeTest.dismissTask("collab_tasks", 101));
      assert.equal(denyCode, "permission-denied");
      const errorsBeforeDismiss = consoleErrors.length;
      const okOne = await page.evaluate(() => window.__storeTest.dismissTask("collab_tasks", 102));
      assert.equal(okOne, "");
      await waitFor(async () => {
        const dom = await page.evaluate(() => window.__storeTest.getDom());
        return !dom.tasksItems.includes("102:") && dom.tasksItems.includes("103:");
      }, "dismissCollabTask removes done task 102 live");

      const okBatch = await page.evaluate(() =>
        window.__storeTest.dismissTasks("collab_tasks", [103]),
      );
      assert.equal(okBatch, "");
      await waitFor(async () => {
        const dom = await page.evaluate(() => window.__storeTest.getDom());
        return dom.tasksItems === "101:running:Sculpting rocks";
      }, "dismissCollabTasks removes done task 103 live");

      await page.evaluate(() => window.__storeTest.teardown());
      assert.deepEqual(pageErrors, [], `Unexpected page errors: ${pageErrors.join("; ")}`);
      assert.equal(
        consoleErrors.length,
        errorsBeforeDismiss,
        `Unexpected console errors after dismiss check: ${consoleErrors.slice(errorsBeforeDismiss).join("; ")}`,
      );
    } finally {
      await context.close();
    }
  });

  it("hands off persisted [DEFAULT] Auth credentials to store-web Firestore without mockUserToken", async () => {
    const pageErrors: string[] = [];
    const consoleErrors: string[] = [];
    const attachListeners = (page: Awaited<ReturnType<typeof browser.newPage>>) => {
      page.on("pageerror", (err) => pageErrors.push(err.message));
      page.on("console", (msg) => {
        if (msg.type() === "error") consoleErrors.push(msg.text());
      });
    };

    // 1. Fresh unauthenticated context must be denied by Firestore rules when no mockUserToken is set.
    const unauthContext = await browser.newContext();
    try {
      const page = await unauthContext.newPage();
      attachListeners(page);
      await page.goto(origin, { waitUntil: "domcontentloaded" });
      await page.waitForFunction(() => Boolean((window as { __storeTest?: unknown }).__storeTest));
      const denied = await page.evaluate(() =>
        window.__storeTest.testUnauthenticatedDenied("unauth-uid"),
      );
      assert.equal(denied.currentUserUid, null);
      assert.equal(denied.readErrorCode, "permission-denied");
      assert.equal(denied.writeErrorCode, "permission-denied");
    } finally {
      await unauthContext.close();
    }

    // 2. Sign in through the Auth emulator on [DEFAULT] on a separate page (without store-web),
    //    then reload into a fresh store-web page without mockUserToken and verify rules-enforced
    //    Firestore reads and writes succeed with the persisted Auth credential.
    const authContext = await browser.newContext();
    try {
      const signinPage = await authContext.newPage();
      attachListeners(signinPage);
      await signinPage.goto(`${origin}/signin`, { waitUntil: "domcontentloaded" });
      await signinPage.waitForFunction(() => Boolean((window as { __authSignin?: unknown }).__authSignin));

      const signedIn = await signinPage.evaluate(() =>
        window.__authSignin.signInOnDefault("handoff@example.com", "password123"),
      );
      assert.ok(signedIn.uid);
      assert.equal(signedIn.appName, "[DEFAULT]");
      assert.equal(signedIn.iframeCount, 0, "Auth must not eagerly load popup iframe");
      await signinPage.close();

      const appPage = await authContext.newPage();
      attachListeners(appPage);
      await appPage.goto(origin, { waitUntil: "domcontentloaded" });
      await appPage.waitForFunction(() => Boolean((window as { __storeTest?: unknown }).__storeTest));

      const handoff = await appPage.evaluate(
        ({ uid, otherUid }) => window.__storeTest.testPersistedDefaultHandoff(uid, otherUid),
        { uid: signedIn.uid, otherUid: "different-user" },
      );

      assert.equal(handoff.appName, "[DEFAULT]");
      assert.equal(handoff.authAppName, "[DEFAULT]");
      assert.equal(handoff.persistedUid, signedIn.uid);
      assert.deepEqual(handoff.docData, { allowRead: true, via: "persisted-default" });
      assert.deepEqual(handoff.signalData, { allowRead: true, via: "persisted-default" });
      assert.equal(handoff.otherReadErrorCode, "permission-denied");
      assert.equal(handoff.otherWriteErrorCode, "permission-denied");
      assert.equal(handoff.customAppUid, null);
      assert.equal(handoff.customAppReadErrorCode, "permission-denied");
      assert.equal(handoff.customAppWriteErrorCode, "permission-denied");

      const serverDoc = await env.owner().getDoc<{ allowRead: boolean; via: string }>(
        `acl/${signedIn.uid}`,
      );
      assert.deepEqual(serverDoc, { allowRead: true, via: "persisted-default" });
    } finally {
      await authContext.close();
    }

    assert.deepEqual(pageErrors, [], `Unexpected page errors: ${pageErrors.join("; ")}`);
    assert.deepEqual(consoleErrors, [], `Unexpected console errors: ${consoleErrors.join("; ")}`);
  });

  it("runs auth.ts wait-for-server restore, lazy popup resolver on click, 403/5xx IndexedDB semantics, and deleteApp re-init in Chrome", async () => {
    const pageErrors: string[] = [];
    const consoleErrors: string[] = [];
    const context = await browser.newContext();
    try {
      const page = await context.newPage();
      page.on("pageerror", (err) => pageErrors.push(err.message));
      page.on("console", (msg) => {
        if (msg.type() === "error") consoleErrors.push(msg.text());
      });

      // 1. Seed a persisted user on [DEFAULT] using initAuth() with zero eager auth iframes.
      await page.goto(`${origin}/signin`, { waitUntil: "domcontentloaded" });
      await page.waitForFunction(() => Boolean((window as { __authSignin?: unknown }).__authSignin));
      const seeded = await page.evaluate(() =>
        window.__authSignin.signInOnDefault("auth-helper@example.com", "password123"),
      );
      assert.equal(seeded.iframeCount, 0);
      assert.equal(await page.evaluate(() => window.__authSignin.hasPersistedIndexedDbUser()), true);

      // 2. Reload and restore: verify must be awaited before entering signed-in, with zero eager iframes.
      await page.goto(`${origin}/signin`, { waitUntil: "domcontentloaded" });
      await page.waitForFunction(() => Boolean((window as { __authSignin?: unknown }).__authSignin));
      verifyMode = "delayed-ok";
      const verifyStarted = new Promise<void>((resolve) => {
        verifyStartedResolve = resolve;
      });
      const restorePromise = page.evaluate(() => window.__authSignin.startRestore("/auth/verify"));
      await verifyStarted;
      assert.equal(await page.evaluate(() => window.__authSignin.countAuthIframes()), 0);
      verifyReleaseResolve?.();
      const restored = await restorePromise;
      assert.equal(restored.statusDuringVerify, "checking");
      assert.equal(restored.finalStatus, "signed-in");
      assert.equal(restored.finalUid, seeded.uid);
      assert.equal(restored.iframeCountBeforeVerify, 0);
      assert.equal(restored.iframeCountAfter, 0);
      assert.equal(restored.hasIndexedDbUser, true);

      // 3. Transient 500 keeps the persisted IndexedDB user and surfaces non-refused error.
      await page.goto(`${origin}/signin`, { waitUntil: "domcontentloaded" });
      await page.waitForFunction(() => Boolean((window as { __authSignin?: unknown }).__authSignin));
      verifyMode = "500";
      const failed500 = await page.evaluate(() => window.__authSignin.startRestore("/auth/verify"));
      assert.equal(failed500.finalStatus, "error");
      assert.equal(failed500.finalRefused, false);
      assert.equal(failed500.finalUid, seeded.uid);
      assert.equal(failed500.hasIndexedDbUser, true, "5xx must preserve IndexedDB persisted user");

      // 4. 403 refusal signs out of Firebase Auth and clears IndexedDB persistence.
      await page.goto(`${origin}/signin`, { waitUntil: "domcontentloaded" });
      await page.waitForFunction(() => Boolean((window as { __authSignin?: unknown }).__authSignin));
      verifyMode = "403";
      const failed403 = await page.evaluate(() => window.__authSignin.startRestore("/auth/verify"));
      assert.equal(failed403.finalStatus, "error");
      assert.equal(failed403.finalRefused, true);
      assert.equal(failed403.finalUid, null);
      assert.equal(failed403.hasIndexedDbUser, false, "403 must clear IndexedDB persisted user");

      // 5. Clicking sign-in triggers browserPopupRedirectResolver lazily (zero iframes or 501 iframe
      //    requests before click; popup URL hits /emulator/auth/handler on click without auth/argument-error).
      assert.ok(
        consoleErrors.every(
          (msg) =>
            msg.includes("500 (Internal Server Error)") ||
            msg.includes("403 (Forbidden)"),
        ),
        `Unexpected console errors before popup click: ${consoleErrors.join("; ")}`,
      );
      await page.goto(`${origin}/signin`, { waitUntil: "domcontentloaded" });
      await page.waitForFunction(() => Boolean((window as { __authSignin?: unknown }).__authSignin));
      const beforeClick = await page.evaluate(() => window.__authSignin.prepareLazyPopup());
      assert.equal(beforeClick.iframeCount, 0);

      let popupUrl = "";
      const popupPromise = page.waitForEvent("popup", { timeout: 5_000 });
      await page.click("#lazy-signin-btn");
      const popup = await popupPromise;
      popupUrl = popup.url();
      await popup.close();
      assert.match(popupUrl, /\/emulator\/auth\/handler/);

      await waitFor(
        async () => {
          const res = await page.evaluate(() => window.__authSignin.getLazyPopupResult());
          return res.status === "signed-out" || res.status === "error";
        },
        "popup close settles sign-in state",
        22_000,
      );
      const popupResult = await page.evaluate(() => window.__authSignin.getLazyPopupResult());
      assert.equal(
        popupResult.status,
        "signed-out",
        `Expected silent signed-out on closed popup, got ${popupResult.status}: ${popupResult.errorMessage}`,
      );

      // 6. deleteApp cleanly allows fresh re-initialization without auth/already-initialized.
      await page.goto(`${origin}/signin`, { waitUntil: "domcontentloaded" });
      await page.waitForFunction(() => Boolean((window as { __authSignin?: unknown }).__authSignin));
      const reinit = await page.evaluate(() => window.__authSignin.testDeleteAppAndReinit());
      assert.deepEqual(reinit, { sameInstance: true, newApp: true, newAuth: true });

      assert.deepEqual(pageErrors, [], `Unexpected page errors: ${pageErrors.join("; ")}`);
      assert.ok(
        consoleErrors.every(
          (msg) =>
            msg.includes("500 (Internal Server Error)") ||
            msg.includes("403 (Forbidden)") ||
            msg.includes("501 (Not Implemented)"),
        ),
        `Unexpected console errors: ${consoleErrors.join("; ")}`,
      );
    } finally {
      await context.close();
    }
  });

  it("shares [DEFAULT] app and auth when initAuth() runs before initStore() and keeps auth.ts free of firestore/storage modules", async () => {
    const tmp = mkdtempSync(join(tmpdir(), "store-auth-standalone-"));
    try {
      const metaPath = join(tmp, "meta.json");
      const outPath = join(tmp, "auth.js");
      execFileSync(
        join(here, "node_modules/.bin/esbuild"),
        [
          "auth.ts",
          "--bundle",
          "--format=esm",
          "--target=es2022",
          `--outfile=${outPath}`,
          `--metafile=${metaPath}`,
        ],
        { cwd: here, encoding: "utf8", maxBuffer: 16 << 20 },
      );
      const meta = JSON.parse(readFileSync(metaPath, "utf8")) as {
        inputs: Record<string, unknown>;
      };
      const inputs = Object.keys(meta.inputs);
      assert.ok(inputs.length > 0);
      assert.deepEqual(
        inputs.filter((p) => /firestore|storage/i.test(p)),
        [],
        `Expected zero firestore/storage inputs in auth.ts bundle, found: ${inputs.filter((p) => /firestore|storage/i.test(p)).join(", ")}`,
      );
      assert.deepEqual(
        inputs.filter((p) => /(^|\/)(bootstrap|index)\.ts$/.test(p)),
        [],
        `Expected auth.ts not to pull in bootstrap.ts or index.ts, found: ${inputs.filter((p) => /(^|\/)(bootstrap|index)\.ts$/.test(p)).join(", ")}`,
      );
    } finally {
      rmSync(tmp, { recursive: true, force: true });
    }

    const pageErrors: string[] = [];
    const consoleErrors: string[] = [];
    const context = await browser.newContext();
    try {
      const page = await context.newPage();
      page.on("pageerror", (err) => pageErrors.push(err.message));
      page.on("console", (msg) => {
        if (msg.type() === "error") consoleErrors.push(msg.text());
      });

      await page.goto(origin, { waitUntil: "domcontentloaded" });
      await page.waitForFunction(() => Boolean((window as { __storeTest?: unknown }).__storeTest));

      const result = await page.evaluate(() => window.__storeTest.testInitAuthThenInitStore());
      assert.deepEqual(result, {
        hadDefaultBefore: false,
        sameApp: true,
        sameAuth: true,
        sameDbApp: true,
        sameStorageApp: true,
        secondStoreSame: true,
        appName: "[DEFAULT]",
        iframeCount: 0,
      });
      assert.deepEqual(pageErrors, [], `Unexpected page errors: ${pageErrors.join("; ")}`);
      assert.deepEqual(consoleErrors, [], `Unexpected console errors: ${consoleErrors.join("; ")}`);
    } finally {
      await context.close();
    }
  });
});
