// arch: client
// Standalone Firebase Auth bootstrap and shared Google sign-in Lit signal with zero Firestore or Storage imports.

import { Signal } from "@lit-labs/signals";
import { type FirebaseApp, type FirebaseOptions, getApps, initializeApp } from "firebase/app";
import {
  type Auth,
  GoogleAuthProvider,
  type Unsubscribe,
  type User,
  type UserCredential,
  browserLocalPersistence,
  browserPopupRedirectResolver,
  connectAuthEmulator,
  inMemoryPersistence,
  indexedDBLocalPersistence,
  initializeAuth,
  onAuthStateChanged,
  signInWithPopup,
  signOut,
} from "firebase/auth";

export interface EmulatorHosts {
  firestore?: string;
  storage?: string;
  auth?: string;
}

export interface FirebaseWebappConfig {
  apiKey?: string;
  authDomain?: string;
  projectId: string;
  storageBucket?: string;
  messagingSenderId?: string;
  appId?: string;
  sandboxHost?: string;
  emulators?: EmulatorHosts;
}

export interface AuthInitOptions {
  config?: FirebaseWebappConfig;
  emulators?: EmulatorHosts;
  appName?: string;
  disableEmulatorWarnings?: boolean;
}

export interface AuthHandle {
  readonly app: FirebaseApp;
  readonly auth: Auth;
  readonly config: FirebaseWebappConfig;
  readonly emulators: EmulatorHosts;
}

/** HTTP status error thrown by server verification or session callbacks. */
export class SignInHttpError extends Error {
  readonly status: number;

  constructor(status: number, message?: string) {
    super(message ?? `Sign-in server returned HTTP ${status}`);
    this.name = "SignInHttpError";
    this.status = status;
  }
}

export type GoogleSignInState<TSession = void> =
  | { status: "checking" }
  | { status: "signed-out" }
  | { status: "signing-in" }
  | { status: "signed-in"; user: User | null; session: TSession }
  | { status: "error"; error: Error; user: User | null; refused: boolean };

export interface GoogleSignInOptions<TSession = void> {
  /** Existing Auth instance or lazy factory called when Auth is first needed (or re-called after `deleteApp`). */
  auth?: Auth | (() => Auth);
  config?: FirebaseWebappConfig;
  emulators?: EmulatorHosts;
  appName?: string;
  disableEmulatorWarnings?: boolean;
  /** Extra OAuth parameters passed to `GoogleAuthProvider.setCustomParameters`. */
  customParameters?: Record<string, string>;
  /** Server verification or session-cookie callback awaited before entering `signed-in`. */
  verify?: (idToken: string, user: User) => Promise<TSession>;
  /** Checks an existing server session cookie (used first when `sessionFirst` is true, or as fallback when no Firebase user is present). */
  checkSession?: () => Promise<TSession | null | undefined>;
  /** When true, `start()` checks `checkSession()` before loading Firebase Auth so returning cookie sessions skip Auth startup until `auth()`, `refresh()`, `getIdToken()`, `signIn()`, or `signOut()`. */
  sessionFirst?: boolean;
  /** Optional server sign-out callback awaited before Firebase `signOut(auth)`. */
  signOutServer?: () => Promise<void>;
  /** Optional popup sign-in override for tests. Defaults to `signInWithPopup(auth, provider, browserPopupRedirectResolver)`. */
  popupSignIn?: (auth: Auth, provider: GoogleAuthProvider) => Promise<UserCredential>;
}

export type GoogleSignInRefreshResult<TSession = void> =
  | { ok: true; user: User; session: TSession }
  | { ok: false; lost: boolean; error: Error };

export interface GoogleSignIn<TSession = void> {
  readonly state: Signal.Computed<GoogleSignInState<TSession>>;
  start(): Promise<void>;
  signIn(): Promise<void>;
  signOut(): Promise<void>;
  refresh(): Promise<GoogleSignInRefreshResult<TSession>>;
  getIdToken(forceRefresh?: boolean): Promise<string | null>;
  auth(): Promise<Auth>;
  dispose(): void;
}

const POPUP_BLOCKED_MESSAGE =
  "Your browser blocked the sign-in popup. Allow popups for this site, then try again.";

const authByApp = new WeakMap<FirebaseApp, AuthHandle>();

function parseJsonConfig(raw: unknown, source: string): FirebaseWebappConfig | undefined {
  if (raw == null) return undefined;
  let parsed: unknown = raw;
  if (typeof raw === "string") {
    const trimmed = raw.trim();
    if (!trimmed) return undefined;
    try {
      parsed = JSON.parse(trimmed);
    } catch (err) {
      throw new Error(`Invalid Firebase config JSON in ${source}: ${(err as Error).message}`);
    }
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
    throw new Error(`Invalid Firebase config in ${source}: expected an object`);
  }
  return parsed as FirebaseWebappConfig;
}

/** Reads `FIREBASE_WEBAPP_CONFIG` from globals, `<script id="firebase-webapp-config">`, `<meta name="firebase-webapp-config">`, or Node env. */
export function readPageConfig(): FirebaseWebappConfig {
  const g = globalThis as { FIREBASE_WEBAPP_CONFIG?: unknown };
  let cfg = parseJsonConfig(g.FIREBASE_WEBAPP_CONFIG, "globalThis.FIREBASE_WEBAPP_CONFIG");

  if (!cfg && typeof document !== "undefined") {
    const scriptEl = document.getElementById("firebase-webapp-config");
    if (scriptEl?.textContent) {
      cfg = parseJsonConfig(scriptEl.textContent, "#firebase-webapp-config");
    }
    if (!cfg) {
      const metaEl = document.querySelector('meta[name="firebase-webapp-config"]');
      const content = metaEl?.getAttribute("content");
      if (content) {
        cfg = parseJsonConfig(content, 'meta[name="firebase-webapp-config"]');
      }
    }
  }

  if (!cfg && typeof process !== "undefined" && process.env?.FIREBASE_WEBAPP_CONFIG) {
    cfg = parseJsonConfig(process.env.FIREBASE_WEBAPP_CONFIG, "process.env.FIREBASE_WEBAPP_CONFIG");
  }

  if (!cfg || typeof cfg.projectId !== "string" || !cfg.projectId.trim()) {
    throw new Error(
      "Missing Firebase page config with projectId (set FIREBASE_WEBAPP_CONFIG or pass options.config)",
    );
  }
  return cfg;
}

/** Resolves Firestore, Storage, and Auth emulator hosts from overrides, config, globals, or Node env. */
export function resolveEmulators(
  config: FirebaseWebappConfig,
  override?: EmulatorHosts,
): EmulatorHosts {
  const g = globalThis as { __FIREBASE_EMULATORS__?: EmulatorHosts };
  const env = typeof process !== "undefined" ? process.env : undefined;
  return {
    firestore:
      override?.firestore ??
      config.emulators?.firestore ??
      g.__FIREBASE_EMULATORS__?.firestore ??
      env?.FIRESTORE_EMULATOR_HOST,
    storage:
      override?.storage ??
      config.emulators?.storage ??
      g.__FIREBASE_EMULATORS__?.storage ??
      env?.FIREBASE_STORAGE_EMULATOR_HOST,
    auth:
      override?.auth ??
      config.emulators?.auth ??
      g.__FIREBASE_EMULATORS__?.auth ??
      env?.FIREBASE_AUTH_EMULATOR_HOST,
  };
}

function toHttpUrl(raw: string): string {
  return raw.includes("://") ? raw : `http://${raw}`;
}

/**
 * Initializes Firebase App and Auth (`indexedDBLocalPersistence` / `browserLocalPersistence` in browsers,
 * `inMemoryPersistence` otherwise) without `popupRedirectResolver`, connecting the Auth emulator when set.
 * Caches each handle in a `WeakMap<FirebaseApp, AuthHandle>` so live apps share one Auth while `deleteApp`
 * cleanly allows re-initialization.
 */
export function initAuth(options: AuthInitOptions = {}): AuthHandle {
  const config = options.config ?? readPageConfig();
  if (!config.projectId || typeof config.projectId !== "string") {
    throw new Error("Firebase config requires a non-empty projectId");
  }
  const emulators = resolveEmulators(config, options.emulators);
  const appName = options.appName ?? "[DEFAULT]";
  const hasEmulator = Boolean(emulators.firestore || emulators.storage || emulators.auth);

  const existingApp = getApps().find((a) => a.name === appName);
  if (existingApp) {
    const existing = authByApp.get(existingApp);
    if (existing) return existing;
  }

  const firebaseOptions: FirebaseOptions = {
    projectId: config.projectId,
    apiKey: config.apiKey ?? (hasEmulator ? "fake-api-key" : undefined),
    authDomain: config.authDomain,
    storageBucket: config.storageBucket ?? `${config.projectId}.appspot.com`,
    messagingSenderId: config.messagingSenderId,
    appId: config.appId,
  };

  const app = existingApp ?? initializeApp(firebaseOptions, appName);

  // Use initializeAuth without popupRedirectResolver to avoid eagerly loading /__/auth/iframe.
  const hasBrowserPersistence =
    typeof indexedDB !== "undefined" || typeof localStorage !== "undefined";
  const auth = initializeAuth(app, {
    persistence: hasBrowserPersistence
      ? [indexedDBLocalPersistence, browserLocalPersistence]
      : [inMemoryPersistence],
  });
  if (emulators.auth) {
    connectAuthEmulator(auth, toHttpUrl(emulators.auth), {
      disableWarnings: options.disableEmulatorWarnings ?? true,
    });
  }

  const handle: AuthHandle = { app, auth, config, emulators };
  authByApp.set(app, handle);
  return handle;
}

function toError(err: unknown): Error {
  return err instanceof Error ? err : new Error(String(err));
}

function getErrorCode(err: unknown): string | undefined {
  if (typeof err !== "object" || err === null) return undefined;
  const code = (err as { code?: unknown }).code;
  return typeof code === "string" ? code : undefined;
}

function isAuthRefusal(err: unknown): boolean {
  if (typeof err !== "object" || err === null) return false;
  const status = (err as { status?: unknown }).status;
  return typeof status === "number" && (status === 401 || status === 403);
}

function isUnauthorized(err: unknown): boolean {
  if (typeof err !== "object" || err === null) return false;
  return (err as { status?: unknown }).status === 401;
}

type VerifyOutcome<TSession> =
  | { ok: true; stale: false; session: TSession }
  | { ok: false; stale: true }
  | { ok: false; stale: false; refused: boolean; error: Error };

/**
 * Shared wait-for-server Google sign-in controller backed by a Lit signal.
 * Restores remembered sessions via `authStateReady()` without eagerly loading `/__/auth/iframe`,
 * opens the Google popup lazily on click with `browserPopupRedirectResolver`, guards every async
 * transition with an epoch counter, retries once with a forced ID token refresh on 401, signs out
 * of Firebase Auth on 401/403 refusal, and keeps the remembered Google account on transient errors.
 */
export function googleSignIn<TSession = void>(
  options: GoogleSignInOptions<TSession> = {},
): GoogleSignIn<TSession> {
  const internal = new Signal.State<GoogleSignInState<TSession>>({ status: "checking" });
  const state = new Signal.Computed<GoogleSignInState<TSession>>(() => internal.get());

  let epoch = 0;
  let disposed = false;
  let resolvedAuth: Auth | null = null;
  let hadRegisteredApp = false;
  let authReadyDoneFor: Auth | null = null;
  let unsubscribeAuth: Unsubscribe | null = null;
  let lastObservedUid: string | null = null;
  let suppressAuthChange = 0;
  let activeAuthOps = 0;

  let startPromise: Promise<void> | null = null;
  let signInPromise: Promise<void> | null = null;
  let signOutPromise: Promise<void> | null = null;
  let refreshPromise: Promise<GoogleSignInRefreshResult<TSession>> | null = null;

  function isAppDeleted(a: Auth): boolean {
    return hadRegisteredApp && !getApps().includes(a.app);
  }

  function clearResolvedAuth(): void {
    unsubscribeAuth?.();
    unsubscribeAuth = null;
    resolvedAuth = null;
    authReadyDoneFor = null;
    hadRegisteredApp = false;
  }

  function getOrCreateAuth(): Auth {
    if (resolvedAuth && isAppDeleted(resolvedAuth)) {
      clearResolvedAuth();
    }
    if (!resolvedAuth) {
      const next =
        typeof options.auth === "function"
          ? options.auth()
          : options.auth ??
            initAuth({
              config: options.config,
              emulators: options.emulators,
              appName: options.appName,
              disableEmulatorWarnings: options.disableEmulatorWarnings,
            }).auth;
      resolvedAuth = next;
      hadRegisteredApp = Boolean(next.app && getApps().includes(next.app));
    }
    return resolvedAuth;
  }

  async function safeSignOut(a: Auth): Promise<void> {
    suppressAuthChange += 1;
    try {
      await signOut(a);
    } finally {
      suppressAuthChange -= 1;
    }
  }

  async function verifyUser(
    user: User,
    myEpoch: number,
    _a: Auth,
  ): Promise<VerifyOutcome<TSession>> {
    if (!options.verify) {
      return { ok: true, stale: false, session: undefined as TSession };
    }

    let idToken: string;
    try {
      idToken = await user.getIdToken();
    } catch (err) {
      if (myEpoch !== epoch || disposed) return { ok: false, stale: true };
      return { ok: false, stale: false, refused: isAuthRefusal(err), error: toError(err) };
    }
    if (myEpoch !== epoch || disposed) return { ok: false, stale: true };

    let verifyErr: unknown;
    try {
      const session = await options.verify(idToken, user);
      if (myEpoch !== epoch || disposed) return { ok: false, stale: true };
      return { ok: true, stale: false, session };
    } catch (err) {
      verifyErr = err;
    }
    if (myEpoch !== epoch || disposed) return { ok: false, stale: true };

    if (isUnauthorized(verifyErr)) {
      let freshToken: string;
      try {
        freshToken = await user.getIdToken(true);
      } catch (tokenErr) {
        if (myEpoch !== epoch || disposed) return { ok: false, stale: true };
        return {
          ok: false,
          stale: false,
          refused: isAuthRefusal(tokenErr),
          error: toError(tokenErr),
        };
      }
      if (myEpoch !== epoch || disposed) return { ok: false, stale: true };

      try {
        const session = await options.verify(freshToken, user);
        if (myEpoch !== epoch || disposed) return { ok: false, stale: true };
        return { ok: true, stale: false, session };
      } catch (retryErr) {
        verifyErr = retryErr;
      }
      if (myEpoch !== epoch || disposed) return { ok: false, stale: true };
    }

    return {
      ok: false,
      stale: false,
      refused: isAuthRefusal(verifyErr),
      error: toError(verifyErr),
    };
  }

  async function refuseUser(a: Auth, error: Error, myEpoch: number): Promise<void> {
    if (myEpoch !== epoch || disposed) return;
    lastObservedUid = null;
    await safeSignOut(a);
    if (myEpoch !== epoch || disposed) return;
    lastObservedUid = null;
    internal.set({ status: "error", error, user: null, refused: true });
  }

  async function handleAuthStateChanged(a: Auth, user: User | null): Promise<void> {
    if (disposed || a !== resolvedAuth) return;
    if (suppressAuthChange > 0 || activeAuthOps > 0 || startPromise || refreshPromise) return;

    const current = internal.get();
    if (!user) {
      if (
        lastObservedUid !== null ||
        (current.status === "signed-in" && current.user !== null) ||
        (current.status === "error" && current.user !== null)
      ) {
        epoch += 1;
        lastObservedUid = null;
        internal.set({ status: "signed-out" });
      }
      return;
    }

    if (current.status === "signed-in") {
      if (current.user?.uid === user.uid) {
        lastObservedUid = user.uid;
        return;
      }
      if (current.user === null && lastObservedUid === user.uid) {
        return;
      }
    }

    if (current.status === "error" && current.user?.uid === user.uid) {
      return;
    }

    const myEpoch = ++epoch;
    lastObservedUid = user.uid;
    internal.set({ status: "checking" });
    const res = await verifyUser(user, myEpoch, a);
    if (res.stale || myEpoch !== epoch || disposed) return;
    if (res.ok) {
      internal.set({ status: "signed-in", user, session: res.session });
    } else if (res.refused) {
      await refuseUser(a, res.error, myEpoch);
    } else {
      internal.set({ status: "error", error: res.error, user, refused: false });
    }
  }

  function attachAuthWatcher(a: Auth): void {
    if (disposed || unsubscribeAuth) return;
    unsubscribeAuth = onAuthStateChanged(a, (user) => {
      void handleAuthStateChanged(a, user);
    });
  }

  async function resolveAuth(): Promise<Auth> {
    const a = getOrCreateAuth();
    if (authReadyDoneFor !== a) {
      await a.authStateReady();
      if (resolvedAuth === a && isAppDeleted(a)) {
        return resolveAuth();
      }
      if (resolvedAuth === a) {
        authReadyDoneFor = a;
        if (lastObservedUid === null && a.currentUser) {
          lastObservedUid = a.currentUser.uid;
        }
      }
    }
    const current = resolvedAuth ?? a;
    attachAuthWatcher(current);
    return current;
  }

  async function runCheckSessionFallback(myEpoch: number): Promise<void> {
    if (!options.checkSession) {
      internal.set({ status: "signed-out" });
      return;
    }
    try {
      const session = await options.checkSession();
      if (myEpoch !== epoch || disposed) return;
      if (session !== null && session !== undefined) {
        internal.set({ status: "signed-in", user: null, session });
      } else {
        internal.set({ status: "signed-out" });
      }
    } catch (err) {
      if (myEpoch !== epoch || disposed) return;
      if (isAuthRefusal(err)) {
        internal.set({ status: "signed-out" });
      } else {
        internal.set({ status: "error", error: toError(err), user: null, refused: false });
      }
    }
  }

  function start(): Promise<void> {
    if (disposed) return Promise.resolve();
    if (startPromise) return startPromise;
    if (signInPromise || signOutPromise) return Promise.resolve();

    const currentStatus = internal.get().status;
    if (currentStatus !== "checking" && currentStatus !== "error") {
      return Promise.resolve();
    }

    const myEpoch = ++epoch;
    internal.set({ status: "checking" });

    startPromise = (async () => {
      if (options.sessionFirst && options.checkSession) {
        try {
          const session = await options.checkSession();
          if (myEpoch !== epoch || disposed) return;
          if (session !== null && session !== undefined) {
            internal.set({
              status: "signed-in",
              user: resolvedAuth?.currentUser ?? null,
              session,
            });
            return;
          }
        } catch (err) {
          if (myEpoch !== epoch || disposed) return;
          if (!isAuthRefusal(err)) {
            internal.set({
              status: "error",
              error: toError(err),
              user: resolvedAuth?.currentUser ?? null,
              refused: false,
            });
            return;
          }
        }
      }

      let a: Auth;
      try {
        a = await resolveAuth();
      } catch (err) {
        if (myEpoch !== epoch || disposed) return;
        internal.set({ status: "error", error: toError(err), user: null, refused: false });
        return;
      }
      if (myEpoch !== epoch || disposed) return;

      const user = a.currentUser;
      if (user) {
        lastObservedUid = user.uid;
        const res = await verifyUser(user, myEpoch, a);
        if (res.stale || myEpoch !== epoch || disposed) return;
        if (res.ok) {
          internal.set({ status: "signed-in", user, session: res.session });
        } else if (res.refused) {
          await refuseUser(a, res.error, myEpoch);
        } else {
          internal.set({ status: "error", error: res.error, user, refused: false });
        }
        return;
      }

      lastObservedUid = null;
      if (!options.sessionFirst && options.checkSession) {
        await runCheckSessionFallback(myEpoch);
      } else {
        internal.set({ status: "signed-out" });
      }
    })().finally(() => {
      startPromise = null;
    });

    return startPromise;
  }

  function signIn(): Promise<void> {
    if (disposed) return Promise.resolve();
    if (signInPromise) return signInPromise;

    const myEpoch = ++epoch;
    activeAuthOps += 1;
    internal.set({ status: "signing-in" });

    signInPromise = (async () => {
      let a: Auth;
      try {
        a = await resolveAuth();
      } catch (err) {
        if (myEpoch !== epoch || disposed) return;
        internal.set({ status: "error", error: toError(err), user: null, refused: false });
        return;
      }
      if (myEpoch !== epoch || disposed) return;

      const provider = new GoogleAuthProvider();
      if (options.customParameters) {
        provider.setCustomParameters(options.customParameters);
      }

      let cred: UserCredential;
      try {
        cred = await (options.popupSignIn
          ? options.popupSignIn(a, provider)
          : signInWithPopup(a, provider, browserPopupRedirectResolver));
      } catch (err) {
        if (myEpoch !== epoch || disposed) return;
        const code = getErrorCode(err);
        if (code === "auth/popup-closed-by-user" || code === "auth/cancelled-popup-request") {
          internal.set({ status: "signed-out" });
          return;
        }
        if (code === "auth/popup-blocked") {
          internal.set({
            status: "error",
            error: new Error(POPUP_BLOCKED_MESSAGE),
            user: null,
            refused: false,
          });
          return;
        }
        internal.set({ status: "error", error: toError(err), user: null, refused: false });
        return;
      }
      if (myEpoch !== epoch || disposed) return;

      const user = cred.user;
      const res = await verifyUser(user, myEpoch, a);
      if (res.stale || myEpoch !== epoch || disposed) return;
      if (res.ok) {
        lastObservedUid = user.uid;
        internal.set({ status: "signed-in", user, session: res.session });
      } else if (res.refused) {
        await refuseUser(a, res.error, myEpoch);
      } else {
        lastObservedUid = user.uid;
        internal.set({ status: "error", error: res.error, user, refused: false });
      }
    })().finally(() => {
      activeAuthOps -= 1;
      signInPromise = null;
    });

    return signInPromise;
  }

  function signOutController(): Promise<void> {
    if (disposed) return Promise.resolve();
    if (signOutPromise) return signOutPromise;

    const myEpoch = ++epoch;
    activeAuthOps += 1;
    lastObservedUid = null;

    signOutPromise = (async () => {
      let serverErr: unknown;
      if (options.signOutServer) {
        try {
          await options.signOutServer();
        } catch (err) {
          serverErr = err;
        }
      }
      if (myEpoch !== epoch || disposed) return;

      const a = await resolveAuth();
      if (myEpoch !== epoch || disposed) return;

      await safeSignOut(a);
      if (myEpoch !== epoch || disposed) return;

      lastObservedUid = null;
      internal.set({ status: "signed-out" });
      if (serverErr !== undefined) {
        throw serverErr;
      }
    })().finally(() => {
      activeAuthOps -= 1;
      signOutPromise = null;
    });

    return signOutPromise;
  }

  function refresh(): Promise<GoogleSignInRefreshResult<TSession>> {
    if (disposed) {
      return Promise.resolve({
        ok: false,
        lost: true,
        error: new Error("Sign-in controller is disposed."),
      });
    }
    if (refreshPromise) return refreshPromise;

    const myEpoch = epoch;
    refreshPromise = (async (): Promise<GoogleSignInRefreshResult<TSession>> => {
      let a: Auth;
      try {
        a = await resolveAuth();
      } catch (err) {
        const error = toError(err);
        return { ok: false, lost: false, error };
      }
      if (myEpoch !== epoch || disposed) {
        return { ok: false, lost: false, error: new Error("Refresh superseded.") };
      }

      const user = a.currentUser;
      if (!user) {
        const error = new Error("Your sign-in session expired. Sign in again to continue.");
        lastObservedUid = null;
        internal.set({ status: "error", error, user: null, refused: true });
        return { ok: false, lost: true, error };
      }

      const res = await verifyUser(user, myEpoch, a);
      if (res.stale || myEpoch !== epoch || disposed) {
        return { ok: false, lost: false, error: new Error("Refresh superseded.") };
      }
      if (res.ok) {
        lastObservedUid = user.uid;
        internal.set({ status: "signed-in", user, session: res.session });
        return { ok: true, user, session: res.session };
      }
      if (res.refused) {
        await refuseUser(a, res.error, myEpoch);
        return { ok: false, lost: true, error: res.error };
      }
      lastObservedUid = user.uid;
      return { ok: false, lost: false, error: res.error };
    })().finally(() => {
      refreshPromise = null;
    });

    return refreshPromise;
  }

  async function getIdToken(forceRefresh?: boolean): Promise<string | null> {
    if (disposed || state.get().status !== "signed-in") return null;
    const a = await resolveAuth();
    if (disposed || state.get().status !== "signed-in") return null;
    return (await a.currentUser?.getIdToken(forceRefresh)) ?? null;
  }

  function dispose(): void {
    disposed = true;
    epoch += 1;
    unsubscribeAuth?.();
    unsubscribeAuth = null;
  }

  return {
    state,
    start,
    signIn,
    signOut: signOutController,
    refresh,
    getIdToken,
    auth: resolveAuth,
    dispose,
  };
}
