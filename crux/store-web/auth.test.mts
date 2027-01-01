// arch: none — emulator-free unit tests for ts/store/auth.ts.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { deleteApp } from "firebase/app";
import type { Auth, User, UserCredential } from "firebase/auth";
import {
  SignInHttpError,
  googleSignIn,
  initAuth,
  readPageConfig,
  resolveEmulators,
} from "./auth.ts";

interface Deferred<T> {
  promise: Promise<T>;
  resolve(value: T): void;
  reject(err: unknown): void;
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (err: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

interface FakeUserControl {
  user: User;
  tokenCalls: boolean[];
}

function makeFakeUser(
  uid: string,
  getToken: (forceRefresh?: boolean) => Promise<string> = async (force) =>
    force ? `fresh-${uid}` : `token-${uid}`,
): FakeUserControl {
  const tokenCalls: boolean[] = [];
  const user = {
    uid,
    email: `${uid}@example.com`,
    emailVerified: true,
    getIdToken: async (forceRefresh?: boolean) => {
      tokenCalls.push(Boolean(forceRefresh));
      return getToken(forceRefresh);
    },
  } as unknown as User;
  return { user, tokenCalls };
}

interface FakeAuthControl {
  auth: Auth;
  setUser(user: User | null): void;
  emitAuthState(user: User | null): void;
  listenerCount(): number;
  getSignOutCalls(): number;
  getReadyCalls(): number;
  getUnsubscribeCalls(): number;
}

function makeFakeAuth(
  initialUser: User | null = null,
  options: { ready?: Promise<void> } = {},
): FakeAuthControl {
  let currentUser: User | null = initialUser;
  let signOutCalls = 0;
  let readyCalls = 0;
  let unsubscribeCalls = 0;
  const listeners = new Set<(user: User | null) => void>();

  const auth = {
    name: "fake-auth",
    app: { name: "fake-app" },
    get currentUser() {
      return currentUser;
    },
    async authStateReady() {
      readyCalls += 1;
      if (options.ready) await options.ready;
    },
    onAuthStateChanged(cb: (user: User | null) => void) {
      listeners.add(cb);
      // Mirror Firebase Auth's async initial callback on subscription.
      queueMicrotask(() => {
        if (listeners.has(cb)) cb(currentUser);
      });
      return () => {
        unsubscribeCalls += 1;
        listeners.delete(cb);
      };
    },
    async signOut() {
      signOutCalls += 1;
      currentUser = null;
      for (const cb of [...listeners]) {
        queueMicrotask(() => {
          if (listeners.has(cb)) cb(null);
        });
      }
    },
  } as unknown as Auth;

  return {
    auth,
    setUser(user: User | null) {
      currentUser = user;
    },
    emitAuthState(user: User | null) {
      currentUser = user;
      for (const cb of [...listeners]) cb(user);
    },
    listenerCount: () => listeners.size,
    getSignOutCalls: () => signOutCalls,
    getReadyCalls: () => readyCalls,
    getUnsubscribeCalls: () => unsubscribeCalls,
  };
}

function flushMicrotasks(ticks = 6): Promise<void> {
  let p = Promise.resolve();
  for (let i = 0; i < ticks; i += 1) {
    p = p.then(() => undefined);
  }
  return p;
}

describe("auth.ts config and initAuth", () => {
  it("bundles standalone with zero firebase/firestore or firebase/storage imports", () => {
    const tmp = mkdtempSync(join(tmpdir(), "store-auth-esbuild-"));
    try {
      const metaPath = join(tmp, "meta.json");
      const outPath = join(tmp, "auth.js");
      execFileSync(
        join(import.meta.dirname, "node_modules/.bin/esbuild"),
        [
          "auth.ts",
          "--bundle",
          "--format=esm",
          "--target=es2022",
          `--outfile=${outPath}`,
          `--metafile=${metaPath}`,
        ],
        {
          cwd: import.meta.dirname,
          encoding: "utf8",
          maxBuffer: 16 << 20,
        },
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
      const code = readFileSync(outPath, "utf8");
      assert.doesNotMatch(
        code,
        /firestore\.googleapis\.com|firebasestorage\.googleapis\.com/,
      );
      const minPath = join(tmp, "auth.min.js");
      execFileSync(
        join(import.meta.dirname, "node_modules/.bin/esbuild"),
        ["auth.ts", "--bundle", "--format=esm", "--target=es2022", "--minify", `--outfile=${minPath}`],
        {
          cwd: import.meta.dirname,
          encoding: "utf8",
          maxBuffer: 16 << 20,
        },
      );
      const minBytes = Buffer.byteLength(readFileSync(minPath, "utf8"));
      assert.ok(minBytes < 200_000, `Expected slim minified auth bundle, got ${minBytes} bytes`);
    } finally {
      rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("reads page config and resolves emulators with explicit precedence", () => {
    const g = globalThis as {
      FIREBASE_WEBAPP_CONFIG?: unknown;
      __FIREBASE_EMULATORS__?: Record<string, string>;
    };
    const prevCfg = g.FIREBASE_WEBAPP_CONFIG;
    const prevEmu = g.__FIREBASE_EMULATORS__;
    try {
      g.FIREBASE_WEBAPP_CONFIG = JSON.stringify({
        projectId: "demo-auth",
        emulators: { auth: "127.0.0.1:9099" },
      });
      g.__FIREBASE_EMULATORS__ = {
        auth: "127.0.0.1:9100",
        firestore: "127.0.0.1:8080",
      };
      const cfg = readPageConfig();
      assert.equal(cfg.projectId, "demo-auth");
      assert.deepEqual(resolveEmulators(cfg), {
        firestore: "127.0.0.1:8080",
        storage: process.env.FIREBASE_STORAGE_EMULATOR_HOST,
        auth: "127.0.0.1:9099",
      });
      assert.equal(
        resolveEmulators(cfg, { auth: "127.0.0.1:9200" }).auth,
        "127.0.0.1:9200",
      );
    } finally {
      g.FIREBASE_WEBAPP_CONFIG = prevCfg;
      g.__FIREBASE_EMULATORS__ = prevEmu;
    }
  });

  it("caches AuthHandle per live FirebaseApp and cleanly re-initializes after deleteApp", async () => {
    const appName = "auth-weakmap-test";
    const first = initAuth({
      appName,
      config: { projectId: "demo-weakmap", apiKey: "fake-key" },
    });
    const second = initAuth({
      appName,
      config: { projectId: "demo-weakmap", apiKey: "fake-key" },
    });
    assert.equal(first, second);
    assert.equal(first.auth, second.auth);

    await deleteApp(first.app);

    const third = initAuth({
      appName,
      config: { projectId: "demo-weakmap", apiKey: "fake-key" },
    });
    assert.notEqual(third.app, first.app);
    assert.notEqual(third.auth, first.auth);
    await deleteApp(third.app);
  });

  it("re-invokes options.auth factory in googleSignIn after deleteApp", async () => {
    const appName = "auth-reinit-controller";
    let factoryCalls = 0;
    const ctrl = googleSignIn({
      auth: () => {
        factoryCalls += 1;
        return initAuth({
          appName,
          config: { projectId: "demo-reinit", apiKey: "fake-key" },
        }).auth;
      },
    });
    try {
      const a1 = await ctrl.auth();
      assert.equal(factoryCalls, 1);
      await deleteApp(a1.app);
      const a2 = await ctrl.auth();
      assert.equal(factoryCalls, 2);
      assert.notEqual(a2, a1);
      assert.notEqual(a2.app, a1.app);
      await deleteApp(a2.app);
    } finally {
      ctrl.dispose();
    }
  });
});

describe("googleSignIn state machine", () => {
  it("stays in checking while verify is pending on restore and enters signed-in only after verify resolves", async () => {
    const u = makeFakeUser("alice");
    const fake = makeFakeAuth(u.user);
    const verifyGate = deferred<{ email: string }>();

    const ctrl = googleSignIn<{ email: string }>({
      auth: fake.auth,
      verify: (token, user) => {
        assert.equal(token, "token-alice");
        assert.equal(user.uid, "alice");
        return verifyGate.promise;
      },
    });
    assert.deepEqual(ctrl.state.get(), { status: "checking" });

    const starting = ctrl.start();
    await flushMicrotasks();
    assert.equal(ctrl.state.get().status, "checking", "must wait for verify before signed-in");

    // Calling start() again while active reuses the in-flight start.
    const startingAgain = ctrl.start();
    assert.equal(startingAgain, starting);

    verifyGate.resolve({ email: "alice@example.com" });
    await starting;
    assert.deepEqual(ctrl.state.get(), {
      status: "signed-in",
      user: u.user,
      session: { email: "alice@example.com" },
    });
    assert.equal(await ctrl.getIdToken(), "token-alice");
    assert.equal(await ctrl.getIdToken(true), "fresh-alice");

    // Calling start() again while settled in signed-in is a no-op.
    await ctrl.start();
    assert.equal(ctrl.state.get().status, "signed-in");
    ctrl.dispose();
  });

  it("retries verify once with a forced fresh ID token on 401 before succeeding", async () => {
    const u = makeFakeUser("bob");
    const fake = makeFakeAuth(u.user);
    const seenTokens: string[] = [];

    const ctrl = googleSignIn<string>({
      auth: fake.auth,
      verify: async (token) => {
        seenTokens.push(token);
        if (seenTokens.length === 1) throw new SignInHttpError(401, "expired token");
        return "session-ok";
      },
    });

    await ctrl.start();
    assert.deepEqual(seenTokens, ["token-bob", "fresh-bob"]);
    assert.deepEqual(u.tokenCalls, [false, true]);
    assert.equal(fake.getSignOutCalls(), 0);
    assert.equal(ctrl.state.get().status, "signed-in");
    ctrl.dispose();
  });

  it("signs out of Firebase Auth after a repeated 401 or any plain { status: 403 } error", async () => {
    // Repeated 401 retries exactly once, then signs out.
    const u401 = makeFakeUser("carol");
    const fake401 = makeFakeAuth(u401.user);
    let calls401 = 0;
    const ctrl401 = googleSignIn({
      auth: fake401.auth,
      verify: async () => {
        calls401 += 1;
        throw new SignInHttpError(401, "still denied");
      },
    });
    await ctrl401.start();
    await flushMicrotasks();
    assert.equal(calls401, 2, "must retry once on 401 and stop");
    assert.deepEqual(u401.tokenCalls, [false, true]);
    assert.equal(fake401.getSignOutCalls(), 1);
    const st401 = ctrl401.state.get();
    assert.equal(st401.status, "error");
    assert.equal(st401.refused, true);
    assert.equal(st401.user, null);
    assert.equal(await ctrl401.getIdToken(), null);
    ctrl401.dispose();

    // Non-SignInHttpError with numeric status 403 also signs out without retrying.
    const u403 = makeFakeUser("dave");
    const fake403 = makeFakeAuth(u403.user);
    let calls403 = 0;
    const ctrl403 = googleSignIn({
      auth: fake403.auth,
      verify: async () => {
        calls403 += 1;
        throw Object.assign(new Error("domain denied"), { status: 403 });
      },
    });
    await ctrl403.start();
    await flushMicrotasks();
    assert.equal(calls403, 1);
    assert.equal(fake403.getSignOutCalls(), 1);
    const st403 = ctrl403.state.get();
    assert.equal(st403.status, "error");
    assert.equal(st403.refused, true);
    assert.equal(st403.user, null);
    ctrl403.dispose();
  });

  it("preserves remembered Google user on transient 5xx/network errors and lets start() retry", async () => {
    const u = makeFakeUser("erin");
    const fake = makeFakeAuth(u.user);
    let attempt = 0;

    const ctrl = googleSignIn<string>({
      auth: fake.auth,
      verify: async () => {
        attempt += 1;
        if (attempt === 1) throw new SignInHttpError(503, "server busy");
        return "recovered";
      },
    });

    await ctrl.start();
    await flushMicrotasks();
    assert.equal(fake.getSignOutCalls(), 0);
    const errState = ctrl.state.get();
    assert.equal(errState.status, "error");
    assert.equal(errState.refused, false);
    assert.equal(errState.user, u.user);
    assert.equal(await ctrl.getIdToken(), null);

    // start() re-runs when in error.
    await ctrl.start();
    assert.deepEqual(ctrl.state.get(), {
      status: "signed-in",
      user: u.user,
      session: "recovered",
    });
    ctrl.dispose();
  });

  it("supports checkSession fallback when !sessionFirst and auth.currentUser is null", async () => {
    const fake = makeFakeAuth(null);
    const ctrl = googleSignIn<{ cookieUser: string }>({
      auth: fake.auth,
      checkSession: async () => ({ cookieUser: "cookie-alice" }),
    });

    await ctrl.start();
    await flushMicrotasks();
    assert.deepEqual(ctrl.state.get(), {
      status: "signed-in",
      user: null,
      session: { cookieUser: "cookie-alice" },
    });
    assert.equal(await ctrl.getIdToken(), null);
    ctrl.dispose();
  });

  it("skips Auth on sessionFirst fast-path, then refresh() resolves Auth, attaches watcher, and handles outcomes", async () => {
    const u = makeFakeUser("frank");
    const fake = makeFakeAuth(u.user);
    let authFactoryCalls = 0;
    let verifyMode: "ok" | "500" | "403" | "401-then-ok" = "ok";
    let verifyCalls = 0;

    const ctrl = googleSignIn<{ who: string }>({
      sessionFirst: true,
      checkSession: async () => ({ who: "cookie-frank" }),
      auth: () => {
        authFactoryCalls += 1;
        return fake.auth;
      },
      verify: async (token) => {
        verifyCalls += 1;
        if (verifyMode === "500") throw new SignInHttpError(500, "boom");
        if (verifyMode === "403") throw new SignInHttpError(403, "revoked");
        if (verifyMode === "401-then-ok" && token === "token-frank") {
          throw new SignInHttpError(401, "stale");
        }
        return { who: `verified-${token}` };
      },
    });

    await ctrl.start();
    assert.equal(authFactoryCalls, 0, "sessionFirst must not touch Auth on cookie hit");
    assert.equal(fake.listenerCount(), 0);
    assert.deepEqual(ctrl.state.get(), {
      status: "signed-in",
      user: null,
      session: { who: "cookie-frank" },
    });

    // Transient 500 during refresh() resolves Auth, attaches watcher, keeps user, returns lost: false.
    verifyMode = "500";
    const r500Promise = ctrl.refresh();
    const r500Coalesced = ctrl.refresh();
    assert.equal(r500Coalesced, r500Promise, "concurrent refresh() calls must coalesce");
    const r500 = await r500Promise;
    assert.equal(authFactoryCalls, 1);
    assert.equal(fake.getReadyCalls(), 1);
    assert.equal(fake.listenerCount(), 1, "refresh() must attach onAuthStateChanged");
    assert.equal(fake.getSignOutCalls(), 0);
    assert.equal(r500.ok, false);
    assert.equal(r500.lost, false);
    assert.equal(ctrl.state.get().status, "signed-in");

    // 401 retry once succeeds on refresh().
    verifyMode = "401-then-ok";
    const r401Ok = await ctrl.refresh();
    assert.equal(r401Ok.ok, true);
    if (r401Ok.ok) {
      assert.equal(r401Ok.session.who, "verified-fresh-frank");
    }

    // 403 signs out, transitions to error, and returns lost: true.
    verifyMode = "403";
    const r403 = await ctrl.refresh();
    await flushMicrotasks();
    assert.equal(r403.ok, false);
    assert.equal(r403.lost, true);
    assert.equal(fake.getSignOutCalls(), 1);
    const st = ctrl.state.get();
    assert.equal(st.status, "error");
    assert.equal(st.refused, true);
    assert.equal(st.user, null);

    // No currentUser on refresh() returns lost: true and transitions to error.
    const rNoUser = await ctrl.refresh();
    assert.equal(rNoUser.ok, false);
    assert.equal(rNoUser.lost, true);
    assert.equal(ctrl.state.get().status, "error");
    assert.ok(verifyCalls >= 4);
    ctrl.dispose();
  });

  it("attaches onAuthStateChanged when auth() is called after sessionFirst and observes cross-tab sign-out and user switch", async () => {
    const u1 = makeFakeUser("grace");
    const u2 = makeFakeUser("heidi");
    const fake = makeFakeAuth(u1.user);
    const verifiedUids: string[] = [];

    const ctrl = googleSignIn<string>({
      sessionFirst: true,
      checkSession: async () => "cookie-grace",
      auth: () => fake.auth,
      verify: async (_token, user) => {
        verifiedUids.push(user.uid);
        return `ok-${user.uid}`;
      },
    });

    await ctrl.start();
    assert.equal(fake.listenerCount(), 0);
    await ctrl.auth();
    await flushMicrotasks();
    assert.equal(fake.listenerCount(), 1);
    assert.equal(ctrl.state.get().status, "signed-in");

    // Cross-tab user switch triggers verify before entering signed-in.
    fake.emitAuthState(u2.user);
    await flushMicrotasks();
    assert.deepEqual(verifiedUids, ["heidi"]);
    assert.deepEqual(ctrl.state.get(), {
      status: "signed-in",
      user: u2.user,
      session: "ok-heidi",
    });

    // Cross-tab sign-out returns to signed-out.
    fake.emitAuthState(null);
    await flushMicrotasks();
    assert.deepEqual(ctrl.state.get(), { status: "signed-out" });
    ctrl.dispose();
  });

  it("coalesces signIn clicks, applies customParameters, ignores closed popups, and maps popup-blocked", async () => {
    const u = makeFakeUser("ivan");
    const fake = makeFakeAuth(null);
    let popupCalls = 0;
    let capturedParams: Record<string, string> | undefined;
    let popupGate = deferred<UserCredential>();
    let popupMode: "ok" | "closed" | "cancelled" | "blocked" = "ok";

    const ctrl = googleSignIn<string>({
      auth: fake.auth,
      customParameters: { hd: "example.com" },
      verify: async () => "signed-in-ok",
      popupSignIn: async (_auth, provider) => {
        popupCalls += 1;
        capturedParams = provider.getCustomParameters() as Record<string, string>;
        if (popupMode === "closed") {
          throw Object.assign(new Error("closed"), { code: "auth/popup-closed-by-user" });
        }
        if (popupMode === "cancelled") {
          throw Object.assign(new Error("cancelled"), { code: "auth/cancelled-popup-request" });
        }
        if (popupMode === "blocked") {
          throw Object.assign(new Error("blocked"), { code: "auth/popup-blocked" });
        }
        return popupGate.promise;
      },
    });

    await ctrl.start();
    assert.deepEqual(ctrl.state.get(), { status: "signed-out" });

    // Coalesce concurrent clicks and stay signing-in while popup is open.
    const c1 = ctrl.signIn();
    const c2 = ctrl.signIn();
    assert.equal(c1, c2);
    assert.equal(ctrl.state.get().status, "signing-in");
    // Ignore onAuthStateChanged while signIn() runs.
    fake.emitAuthState(u.user);
    await flushMicrotasks();
    assert.equal(ctrl.state.get().status, "signing-in");

    popupGate.resolve({ user: u.user } as UserCredential);
    await c1;
    assert.equal(popupCalls, 1);
    assert.deepEqual(capturedParams, { hd: "example.com" });
    assert.equal(ctrl.state.get().status, "signed-in");

    // popup-closed-by-user -> silent signed-out.
    popupMode = "closed";
    await ctrl.signIn();
    assert.deepEqual(ctrl.state.get(), { status: "signed-out" });

    // cancelled-popup-request -> silent signed-out.
    popupMode = "cancelled";
    await ctrl.signIn();
    assert.deepEqual(ctrl.state.get(), { status: "signed-out" });

    // popup-blocked -> plain retry error message.
    popupMode = "blocked";
    await ctrl.signIn();
    const blocked = ctrl.state.get();
    assert.equal(blocked.status, "error");
    assert.equal(blocked.refused, false);
    assert.match(blocked.error.message, /popup/i);
    assert.match(blocked.error.message, /try again/i);

    popupGate = deferred<UserCredential>();
    ctrl.dispose();
  });

  it("cancels stale overlapping restore, signIn, refresh, and signOut transitions via epoch", async () => {
    const u1 = makeFakeUser("judy");
    const u2 = makeFakeUser("karl");
    const fake = makeFakeAuth(u1.user);
    const restoreVerify = deferred<string>();
    const refreshVerify = deferred<string>();
    const serverSignOut = deferred<void>();
    let signOutServerCalls = 0;

    const ctrl = googleSignIn<string>({
      auth: fake.auth,
      verify: (_token, user) => {
        if (user.uid === "judy") return restoreVerify.promise;
        if (user.uid === "karl") return Promise.resolve("karl-ok");
        return refreshVerify.promise;
      },
      popupSignIn: async () => ({ user: u2.user }) as UserCredential,
      signOutServer: () => {
        signOutServerCalls += 1;
        return serverSignOut.promise;
      },
    });

    // 1. Overlapping start() superseded by signIn().
    const starting = ctrl.start();
    await flushMicrotasks();
    await ctrl.signIn();
    restoreVerify.reject(new SignInHttpError(403, "stale refusal"));
    await starting;
    await flushMicrotasks();
    assert.equal(fake.getSignOutCalls(), 0, "stale 403 must not sign out newer session");
    assert.deepEqual(ctrl.state.get(), {
      status: "signed-in",
      user: u2.user,
      session: "karl-ok",
    });

    // 2. Overlapping refresh() superseded by signOut().
    const u3 = makeFakeUser("liam");
    fake.setUser(u3.user);
    const refreshing = ctrl.refresh();
    const signingOut = ctrl.signOut();
    assert.equal(signOutServerCalls, 1);
    serverSignOut.resolve();
    await signingOut;
    refreshVerify.resolve("stale-refresh");
    const refreshRes = await refreshing;
    assert.equal(refreshRes.ok, false);
    assert.equal(fake.getSignOutCalls(), 1);
    assert.deepEqual(ctrl.state.get(), { status: "signed-out" });

    // 3. Stale signIn() after signOut() does not overwrite signed-out.
    const lateSignInGate = deferred<string>();
    const ctrl2 = googleSignIn<string>({
      auth: fake.auth,
      verify: () => lateSignInGate.promise,
      popupSignIn: async () => ({ user: u2.user }) as UserCredential,
    });
    const signingIn = ctrl2.signIn();
    await flushMicrotasks();
    await ctrl2.signOut();
    lateSignInGate.resolve("should-be-ignored");
    await signingIn;
    assert.deepEqual(ctrl2.state.get(), { status: "signed-out" });

    ctrl.dispose();
    ctrl2.dispose();
  });

  it("ignores in-flight results and unsubscribes onAuthStateChanged on dispose()", async () => {
    const u = makeFakeUser("mallory");
    const fake = makeFakeAuth(u.user);
    const verifyGate = deferred<string>();

    const ctrl = googleSignIn<string>({
      auth: fake.auth,
      verify: () => verifyGate.promise,
    });

    const starting = ctrl.start();
    await flushMicrotasks();
    assert.equal(fake.listenerCount(), 1);

    ctrl.dispose();
    assert.equal(fake.listenerCount(), 0);
    assert.equal(fake.getUnsubscribeCalls(), 1);

    verifyGate.resolve("after-dispose");
    await starting;
    assert.equal(ctrl.state.get().status, "checking");
  });
});
