// arch: none — browser fixture signing in via auth.ts against Firebase Auth emulator on [DEFAULT].

import { deleteApp } from "firebase/app";
import { createUserWithEmailAndPassword, signInWithEmailAndPassword } from "firebase/auth";
import { SignInHttpError, googleSignIn, initAuth } from "../auth.ts";

interface RestoreResult {
  finalStatus: string;
  finalUid: string | null;
  finalRefused: boolean;
  iframeCountBeforeVerify: number;
  iframeCountAfter: number;
  statusDuringVerify: string | null;
  hasIndexedDbUser: boolean;
}

declare global {
  interface Window {
    __authSignin: {
      signInOnDefault(
        email: string,
        password: string,
      ): Promise<{ uid: string; appName: string; iframeCount: number }>;
      countAuthIframes(): number;
      hasPersistedIndexedDbUser(): Promise<boolean>;
      startRestore(verifyUrl: string): Promise<RestoreResult>;
      prepareLazyPopup(): { iframeCount: number };
      getLazyPopupResult(): { status: string; errorMessage: string; iframeCount: number };
      testDeleteAppAndReinit(): Promise<{
        sameInstance: boolean;
        newApp: boolean;
        newAuth: boolean;
      }>;
    };
  }
}

function countAuthIframes(): number {
  return document.querySelectorAll(
    'iframe[src*="__/auth/iframe"], iframe[src*="/emulator/auth/"]',
  ).length;
}

async function hasPersistedIndexedDbUser(): Promise<boolean> {
  return new Promise((resolve) => {
    const req = indexedDB.open("firebaseLocalStorageDb");
    req.onerror = () => resolve(false);
    req.onupgradeneeded = () => {
      req.transaction?.abort();
      resolve(false);
    };
    req.onsuccess = () => {
      const db = req.result;
      try {
        if (!db.objectStoreNames.contains("firebaseLocalStorage")) {
          db.close();
          resolve(false);
          return;
        }
        const tx = db.transaction("firebaseLocalStorage", "readonly");
        const store = tx.objectStore("firebaseLocalStorage");
        const getAll = store.getAll();
        getAll.onerror = () => {
          db.close();
          resolve(false);
        };
        getAll.onsuccess = () => {
          db.close();
          const entries = getAll.result as Array<{ fbase_key?: string; value?: unknown }>;
          resolve(
            entries.some(
              (entry) =>
                typeof entry?.fbase_key === "string" &&
                entry.fbase_key.startsWith("firebase:authUser:") &&
                entry.value != null,
            ),
          );
        };
      } catch {
        db.close();
        resolve(false);
      }
    };
  });
}

let lazyPopupResult = { status: "idle", errorMessage: "", iframeCount: 0 };

window.__authSignin = {
  countAuthIframes,
  hasPersistedIndexedDbUser,

  async signInOnDefault(email: string, password: string) {
    const handle = initAuth();
    try {
      await createUserWithEmailAndPassword(handle.auth, email, password);
    } catch (err) {
      const code = (err as { code?: string })?.code;
      if (code !== "auth/email-already-in-use") throw err;
    }
    const cred = await signInWithEmailAndPassword(handle.auth, email, password);
    await handle.auth.authStateReady();
    return {
      uid: cred.user.uid,
      appName: handle.app.name,
      iframeCount: countAuthIframes(),
    };
  },

  async startRestore(verifyUrl: string): Promise<RestoreResult> {
    let iframeCountBeforeVerify = -1;
    let statusDuringVerify: string | null = null;
    const ctrl = googleSignIn<{ ok: true }>({
      auth: () => initAuth().auth,
      verify: async (idToken) => {
        iframeCountBeforeVerify = countAuthIframes();
        statusDuringVerify = ctrl.state.get().status;
        const resp = await fetch(verifyUrl, {
          method: "POST",
          headers: { Authorization: `Bearer ${idToken}` },
        });
        if (!resp.ok) {
          throw new SignInHttpError(resp.status, `verify failed: ${resp.status}`);
        }
        return { ok: true };
      },
    });
    await ctrl.start();
    const st = ctrl.state.get();
    const hasIndexedDbUser = await hasPersistedIndexedDbUser();
    const iframeCountAfter = countAuthIframes();
    ctrl.dispose();
    return {
      finalStatus: st.status,
      finalUid: st.status === "signed-in" || st.status === "error" ? (st.user?.uid ?? null) : null,
      finalRefused: st.status === "error" ? st.refused : false,
      iframeCountBeforeVerify,
      iframeCountAfter,
      statusDuringVerify,
      hasIndexedDbUser,
    };
  },

  prepareLazyPopup() {
    initAuth();
    const ctrl = googleSignIn({ auth: () => initAuth().auth });
    lazyPopupResult = { status: "ready", errorMessage: "", iframeCount: countAuthIframes() };
    const existing = document.getElementById("lazy-signin-btn");
    existing?.remove();
    const btn = document.createElement("button");
    btn.id = "lazy-signin-btn";
    btn.textContent = "Sign in with Google";
    btn.addEventListener("click", () => {
      lazyPopupResult = { status: "clicking", errorMessage: "", iframeCount: countAuthIframes() };
      void ctrl.signIn().then(() => {
        const st = ctrl.state.get();
        lazyPopupResult = {
          status: st.status,
          errorMessage: st.status === "error" ? st.error.message : "",
          iframeCount: countAuthIframes(),
        };
      });
    });
    document.body.appendChild(btn);
    return { iframeCount: countAuthIframes() };
  },

  getLazyPopupResult() {
    return lazyPopupResult;
  },

  async testDeleteAppAndReinit() {
    const first = initAuth();
    const second = initAuth();
    const sameInstance = first === second && first.auth === second.auth;
    await deleteApp(first.app);
    const third = initAuth();
    const newApp = third.app !== first.app;
    const newAuth = third.auth !== first.auth;
    await deleteApp(third.app);
    return { sameInstance, newApp, newAuth };
  },
};
