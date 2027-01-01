// arch: none — browser page fixture for store-web Chrome integration test.

import { Signal, SignalWatcher, computed, watch } from "@lit-labs/signals";
import { LitElement, html } from "lit";
import { deleteApp, getApps } from "firebase/app";
import { signInWithEmailAndPassword, createUserWithEmailAndPassword } from "firebase/auth";
import {
  collection,
  disableNetwork,
  doc,
  enableNetwork,
  getDocFromServer,
  orderBy,
  query,
  setDoc,
} from "firebase/firestore";
import { initAuth } from "../auth.ts";
import {
  type CollabTask,
  type ContentAddressedAsset,
  type MediaUrlSignal,
  type Store,
  type StoreSignal,
  collabTasksSignal,
  dismissCollabTask,
  dismissCollabTasks,
  docSignal,
  initStore,
  mediaUrlSignal,
  publicStorageResolver,
  querySignal,
  signedUrlResolver,
  uploadContentAddressed,
} from "../index.ts";

interface ItemDoc {
  title: string;
  n: number;
}

class StoreTestBench extends SignalWatcher(LitElement) {
  store: Store | null = null;
  docSig: StoreSignal<ItemDoc | undefined> | null = null;
  listSig: StoreSignal<Array<{ id: string } & ItemDoc>> | null = null;
  tasksSig: StoreSignal<CollabTask[]> | null = null;
  offlineSig: StoreSignal<ItemDoc | undefined> | null = null;
  assetSig: StoreSignal<{ path: string; sha256: string } | undefined> | null = null;
  signedUrlSig: MediaUrlSignal | null = null;
  publicUrlSig: MediaUrlSignal | null = null;
  publicPath = new Signal.State<string | null>(null);
  readonly signedUrlSigState = new Signal.State<MediaUrlSignal | null>(null);
  private readonly watchedSignedUrl = computed(() => this.signedUrlSigState.get()?.get().url ?? "");

  override render() {
    const docState = this.docSig?.get();
    const listState = this.listSig?.get();
    const offlineState = this.offlineSig?.get();
    const signedState = this.signedUrlSig?.get();
    const publicState = this.publicUrlSig?.get();

    return html`
      <div id="doc-status">${docState?.status ?? "none"}</div>
      <div id="doc-title">${docState?.status === "ready" ? (docState.value?.title ?? "") : ""}</div>
      <div id="doc-cache">${docState ? String(docState.fromCache) : ""}</div>
      <div id="list-items">
        ${listState?.status === "ready"
          ? listState.value.map((d) => `${d.id}:${d.title}:${d.n}`).join("|")
          : (listState?.status ?? "none")}
      </div>
      <div id="tasks-items">
        ${(() => {
          const tState = this.tasksSig?.get();
          return tState?.status === "ready"
            ? tState.value.map((t) => `${t.issue}:${t.status}:${t.stepWords ?? t.outcome ?? ""}`).join("|")
            : (tState?.status ?? "none");
        })()}
      </div>
      <div id="offline-title">${offlineState?.status === "ready" ? (offlineState.value?.title ?? "") : ""}</div>
      <div id="offline-cache">${offlineState ? String(offlineState.fromCache) : ""}</div>
      <div id="signed-status">${signedState?.status ?? "idle"}</div>
      <div id="signed-url">${watch(this.watchedSignedUrl)}</div>
      <div id="public-url">${publicState?.url ?? ""}</div>
    `;
  }
}

customElements.define("store-test-bench", StoreTestBench);

declare global {
  interface Window {
    __storeTest: {
      boot(): Promise<{ uid: string; iframeCount: number; sandboxHost?: string }>;
      startSignals(): void;
      disposeDocSignal(): void;
      testOfflineOptimistic(): Promise<{ immediateTitle: string; immediateFromCache: boolean }>;
      testStorageAndMedia(): Promise<{
        deniedBeforeAcl: boolean;
        asset: ContentAddressedAsset;
        dedupAsset: ContentAddressedAsset;
        fetchedText: string;
        publicFetchedText: string;
        chunkedAsset: ContentAddressedAsset;
        progressEvents: Array<{ bytesTransferred: number; totalBytes: number }>;
        readDeniedWithoutExists: boolean;
        dedupViaExistsPrecheck: ContentAddressedAsset;
        dedupViaExistsRace: ContentAddressedAsset;
        deniedWhenExistsFalse: boolean;
      }>;
      testSignalErrors(): Promise<{ parseErrorMessage: string; permissionErrorMessage: string }>;
      testPoisonedBlobRejected(
        honestText: string,
        writeOnlyText: string,
      ): Promise<{
        blobsRejected: boolean;
        blobsError: string;
        writeOnlyRejected: boolean;
        writeOnlyError: string;
      }>;
      testUnauthenticatedDenied(targetUid: string): Promise<{
        currentUserUid: string | null;
        readErrorCode: string;
        writeErrorCode: string;
      }>;
      testPersistedDefaultHandoff(
        expectedUid: string,
        otherUid: string,
      ): Promise<{
        appName: string;
        authAppName: string;
        persistedUid: string | null;
        docData: { allowRead: boolean; via: string } | undefined;
        signalData: { allowRead: boolean; via: string } | undefined;
        otherReadErrorCode: string;
        otherWriteErrorCode: string;
        customAppUid: string | null;
        customAppReadErrorCode: string;
        customAppWriteErrorCode: string;
      }>;
      testInitAuthThenInitStore(): Promise<{
        hadDefaultBefore: boolean;
        sameApp: boolean;
        sameAuth: boolean;
        sameDbApp: boolean;
        sameStorageApp: boolean;
        secondStoreSame: boolean;
        appName: string;
        iframeCount: number;
      }>;
      getDom(): Record<string, string>;
      startTasksSignal(collectionPath?: string): void;
      dismissTask(collectionPath: string, issueOrId: number | string): Promise<string>;
      dismissTasks(collectionPath: string, issuesOrIds: Array<number | string>): Promise<string>;
      teardown(): Promise<void>;
    };
  }
}

const bench = document.createElement("store-test-bench") as StoreTestBench;
document.body.appendChild(bench);

const byId = (id: string) => bench.shadowRoot?.getElementById(id)?.textContent?.trim() ?? "";

async function captureErrorCode(op: () => Promise<unknown>): Promise<string> {
  try {
    await op();
    return "";
  } catch (err) {
    return (err as { code?: string })?.code ?? String(err);
  }
}

async function probeAclAccess(
  db: Store["db"],
  uid: string,
): Promise<{ readErrorCode: string; writeErrorCode: string }> {
  const ref = doc(db, `acl/${uid}`);
  const readErrorCode = await captureErrorCode(() => getDocFromServer(ref));
  const writeErrorCode = await captureErrorCode(() => setDoc(ref, { allowRead: true }));
  return { readErrorCode, writeErrorCode };
}

window.__storeTest = {
  async boot() {
    const store = initStore();
    bench.store = store;
    const cred = await createUserWithEmailAndPassword(
      store.auth,
      "bench@example.com",
      "password123",
    );
    // Verify Auth does not eagerly inject a popup iframe.
    const iframeCount = document.querySelectorAll('iframe[src*="__/auth/iframe"]').length;
    await signInWithEmailAndPassword(store.auth, "bench@example.com", "password123");
    return { uid: cred.user.uid, iframeCount, sandboxHost: store.sandboxHost };
  },

  startSignals() {
    const store = bench.store!;
    bench.docSig = docSignal(doc(store.db, "items/live"), (snap) =>
      snap.exists() ? (snap.data() as ItemDoc) : undefined,
    );
    bench.listSig = querySignal(
      query(collection(store.db, "items"), orderBy("n")),
      (snap) => snap.docs.map((d) => ({ id: d.id, ...(d.data() as ItemDoc) })),
    );
    bench.offlineSig = docSignal(doc(store.db, "items/offline"), (snap) =>
      snap.exists() ? (snap.data() as ItemDoc) : undefined,
    );
    bench.assetSig = docSignal(doc(store.db, "assets/hero"), (snap) =>
      snap.exists() ? (snap.data() as { path: string; sha256: string }) : undefined,
    );
    const assetPathSignal = computed(() => {
      const s = bench.assetSig!.get();
      return s.status === "ready" ? s.value?.path : undefined;
    });
    bench.signedUrlSig = mediaUrlSignal(
      assetPathSignal,
      signedUrlResolver("/api/media-url", {
        getIdToken: () => store.auth.currentUser?.getIdToken() ?? Promise.resolve(null),
      }),
      { refreshBeforeMs: 1200 },
    );
    bench.signedUrlSigState.set(bench.signedUrlSig);
    bench.publicUrlSig = mediaUrlSignal(
      bench.publicPath,
      publicStorageResolver(store.storage),
    );
    bench.tasksSig = collabTasksSignal(store.db, "collab_tasks");
    bench.requestUpdate();
  },

  startTasksSignal(collectionPath = "collab_tasks") {
    bench.tasksSig?.dispose();
    bench.tasksSig = collabTasksSignal(bench.store!.db, collectionPath);
    bench.requestUpdate();
  },

  async dismissTask(collectionPath: string, issueOrId: number | string) {
    return captureErrorCode(() => dismissCollabTask(bench.store!.db, collectionPath, issueOrId));
  },

  async dismissTasks(collectionPath: string, issuesOrIds: Array<number | string>) {
    return captureErrorCode(() => dismissCollabTasks(bench.store!.db, collectionPath, issuesOrIds));
  },

  disposeDocSignal() {
    bench.docSig?.dispose();
  },

  async testOfflineOptimistic() {
    const store = bench.store!;
    await disableNetwork(store.db);
    const pendingWrite = setDoc(doc(store.db, "items/offline"), {
      title: "offline-draft",
      n: 42,
    });
    // Wait a couple frames for local snapshot + Lit SignalWatcher render while network is disabled.
    const deadline = Date.now() + 3_000;
    while (bench.offlineSig?.get().value?.title !== "offline-draft" && Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 20));
    }
    await bench.updateComplete;
    const immediateTitle = byId("offline-title");
    const immediateFromCache = bench.offlineSig?.get().fromCache ?? false;
    await enableNetwork(store.db);
    await pendingWrite;
    return { immediateTitle, immediateFromCache };
  },

  async testStorageAndMedia() {
    const store = bench.store!;
    const uid = store.auth.currentUser!.uid;
    const payload = new Blob(["crux reactive media payload"], { type: "text/plain" });

    // 1. Cross-service storage.rules denies upload before ACL doc allows it.
    let deniedBeforeAcl = false;
    try {
      await uploadContentAddressed(store.storage, "blobs", payload);
    } catch {
      deniedBeforeAcl = true;
    }

    // 2. Commit ACL in Firestore -> upload succeeds, returning content-addressed metadata (no host URL).
    await setDoc(doc(store.db, `acl/${uid}`), { allowUpload: true, allowRead: true });
    const asset = await uploadContentAddressed(store.storage, "blobs", payload);
    // 3. Repeat upload deduplicates cleanly under write-once rules (`allow update: if false`).
    const dedupAsset = await uploadContentAddressed(store.storage, "blobs", payload);

    // 4. Commit relative path & sha256 in Firestore, triggering mediaUrlSignal.
    await setDoc(doc(store.db, "assets/hero"), {
      path: asset.path,
      sha256: asset.sha256,
      contentType: asset.contentType,
      size: asset.size,
    });

    const deadline = Date.now() + 5_000;
    while (bench.signedUrlSig?.get().status !== "ready" && Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 20));
    }
    const signedUrl = bench.signedUrlSig!.get().url!;
    const fetchedText = await (await fetch(signedUrl)).text();

    // Also prove publicStorageResolver resolves a public asset URL.
    const pubAsset = await uploadContentAddressed(
      store.storage,
      "public",
      new Blob(["public hello"], { type: "text/plain" }),
    );
    bench.publicPath.set(pubAsset.path);
    const pubDeadline = Date.now() + 5_000;
    while (bench.publicUrlSig?.get().status !== "ready" && Date.now() < pubDeadline) {
      await new Promise((r) => setTimeout(r, 20));
    }
    const publicFetchedText = await (await fetch(bench.publicUrlSig!.get().url!)).text();

    // 5. Chunked SHA-256 + uploadBytesResumable progress + exists-based dedup under `allow read: if false`.
    const largeBytes = new Uint8Array(260_000);
    for (let i = 0; i < largeBytes.length; i++) {
      largeBytes[i] = (i * 73 + 11) & 0xff;
    }
    const largeBlob = new Blob([largeBytes], { type: "application/octet-stream" });
    const progressEvents: Array<{ bytesTransferred: number; totalBytes: number }> = [];
    const seen = new Map<string, number>();

    const chunkedAsset = await uploadContentAddressed(store.storage, "writeonly", largeBlob, {
      chunkSize: 64 * 1024,
      onProgress: (p) => progressEvents.push(p),
      exists: async (path, size) => seen.get(path) === size,
    });
    seen.set(chunkedAsset.path, chunkedAsset.size);

    // Without `exists`, re-uploading under `allow read: if false` fails with storage/unauthorized.
    let readDeniedWithoutExists = false;
    try {
      await uploadContentAddressed(store.storage, "writeonly", largeBlob, {
        chunkSize: 64 * 1024,
      });
    } catch {
      readDeniedWithoutExists = true;
    }

    // With `exists` pre-check returning true, re-upload deduplicates cleanly without hitting Storage.
    const dedupViaExistsPrecheck = await uploadContentAddressed(
      store.storage,
      "writeonly",
      largeBlob,
      {
        chunkSize: 64 * 1024,
        exists: async (path, size) => seen.get(path) === size,
      },
    );

    // Simulate concurrent upload race: `exists` returns false before upload, then true after 403.
    let raceChecks = 0;
    const dedupViaExistsRace = await uploadContentAddressed(
      store.storage,
      "writeonly",
      largeBlob,
      {
        chunkSize: 64 * 1024,
        exists: async (path, size) => {
          raceChecks += 1;
          return raceChecks > 1 && seen.get(path) === size;
        },
      },
    );

    // When `exists` stays false and upload is denied by rules, error is still surfaced.
    let deniedWhenExistsFalse = false;
    try {
      await uploadContentAddressed(
        store.storage,
        "locked",
        new Blob(["forbidden"], { type: "text/plain" }),
        { exists: async () => false },
      );
    } catch {
      deniedWhenExistsFalse = true;
    }

    return {
      deniedBeforeAcl,
      asset,
      dedupAsset,
      fetchedText,
      publicFetchedText,
      chunkedAsset,
      progressEvents,
      readDeniedWithoutExists,
      dedupViaExistsPrecheck,
      dedupViaExistsRace,
      deniedWhenExistsFalse,
    };
  },

  async testSignalErrors() {
    const store = bench.store!;
    const badParseSig = docSignal(doc(store.db, "items/live"), () => {
      throw new Error("parse boom");
    });
    const deniedSig = docSignal(doc(store.db, "secret/denied"), (snap) => snap.data());
    try {
      const deadline = Date.now() + 4_000;
      while (
        (badParseSig.get().status !== "error" || deniedSig.get().status !== "error") &&
        Date.now() < deadline
      ) {
        await new Promise((r) => setTimeout(r, 20));
      }
      return {
        parseErrorMessage: badParseSig.get().error?.message ?? "",
        permissionErrorMessage: deniedSig.get().error?.message ?? "",
      };
    } finally {
      badParseSig.dispose();
      deniedSig.dispose();
    }
  },

  async testPoisonedBlobRejected(honestText: string, writeOnlyText: string) {
    const store = bench.store!;
    let blobsRejected = false;
    let blobsError = "";
    try {
      await uploadContentAddressed(
        store.storage,
        "blobs",
        new Blob([honestText], { type: "text/plain" }),
      );
    } catch (err) {
      blobsRejected = true;
      blobsError = err instanceof Error ? err.message : String(err);
    }

    let writeOnlyRejected = false;
    let writeOnlyError = "";
    try {
      await uploadContentAddressed(
        store.storage,
        "writeonly",
        new Blob([writeOnlyText], { type: "text/plain" }),
      );
    } catch (err) {
      writeOnlyRejected = true;
      writeOnlyError = err instanceof Error ? err.message : String(err);
    }

    return {
      blobsRejected,
      blobsError,
      writeOnlyRejected,
      writeOnlyError,
    };
  },

  async testUnauthenticatedDenied(targetUid: string) {
    const store = initStore();
    try {
      await store.auth.authStateReady();
      const { readErrorCode, writeErrorCode } = await probeAclAccess(store.db, targetUid);
      return {
        currentUserUid: store.auth.currentUser?.uid ?? null,
        readErrorCode,
        writeErrorCode,
      };
    } finally {
      await store.dispose();
    }
  },

  async testPersistedDefaultHandoff(expectedUid: string, otherUid: string) {
    const store = initStore();
    const customStore = initStore({ appName: "custom-app-without-token" });
    let aclSig: StoreSignal<{ allowRead: boolean; via: string } | undefined> | undefined;
    try {
      // Immediately issue rules-enforced Firestore write & read on [DEFAULT] without mockUserToken
      // or a local sign-in call, verifying Firestore waits for persisted Auth handoff.
      await setDoc(doc(store.db, `acl/${expectedUid}`), {
        allowRead: true,
        via: "persisted-default",
      });
      const snap = await getDocFromServer(doc(store.db, `acl/${expectedUid}`));
      const docData = snap.exists()
        ? (snap.data() as { allowRead: boolean; via: string })
        : undefined;

      aclSig = docSignal(doc(store.db, `acl/${expectedUid}`), (s) =>
        s.exists() ? (s.data() as { allowRead: boolean; via: string }) : undefined,
      );
      const deadline = Date.now() + 4_000;
      while (aclSig.get().status === "loading" && Date.now() < deadline) {
        await new Promise((r) => setTimeout(r, 20));
      }
      const sigState = aclSig.get();
      if (sigState.status !== "ready") {
        throw new Error(
          `Expected acl docSignal ready, got ${sigState.status}: ${sigState.error?.message ?? ""}`,
        );
      }

      await store.auth.authStateReady();
      const otherAccess = await probeAclAccess(store.db, otherUid);

      // Contrast against a custom appName without mockUserToken: it must miss [DEFAULT] Auth credentials.
      await customStore.auth.authStateReady();
      const customAppAccess = await probeAclAccess(customStore.db, expectedUid);

      return {
        appName: store.app.name,
        authAppName: store.auth.app.name,
        persistedUid: store.auth.currentUser?.uid ?? null,
        docData,
        signalData: sigState.value,
        otherReadErrorCode: otherAccess.readErrorCode,
        otherWriteErrorCode: otherAccess.writeErrorCode,
        customAppUid: customStore.auth.currentUser?.uid ?? null,
        customAppReadErrorCode: customAppAccess.readErrorCode,
        customAppWriteErrorCode: customAppAccess.writeErrorCode,
      };
    } finally {
      aclSig?.dispose();
      await customStore.dispose();
      await store.dispose();
    }
  },

  async testInitAuthThenInitStore() {
    const hadDefaultBefore = getApps().some((a) => a.name === "[DEFAULT]");
    const authHandle = initAuth();
    const store = initStore();
    try {
      const secondStore = initStore();
      const iframeCount = document.querySelectorAll(
        'iframe[src*="__/auth/iframe"], iframe[src*="/emulator/auth/"]',
      ).length;
      return {
        hadDefaultBefore,
        sameApp: store.app === authHandle.app,
        sameAuth: store.auth === authHandle.auth,
        sameDbApp: store.db.app === authHandle.app,
        sameStorageApp: store.storage.app === authHandle.app,
        secondStoreSame: secondStore === store,
        appName: store.app.name,
        iframeCount,
      };
    } finally {
      await store.dispose();
      await deleteApp(authHandle.app);
    }
  },

  getDom() {
    return {
      docStatus: byId("doc-status"),
      docTitle: byId("doc-title"),
      docCache: byId("doc-cache"),
      listItems: byId("list-items"),
      tasksItems: byId("tasks-items"),
      offlineTitle: byId("offline-title"),
      offlineCache: byId("offline-cache"),
      signedStatus: byId("signed-status"),
      signedUrl: byId("signed-url"),
      publicUrl: byId("public-url"),
    };
  },

  async teardown() {
    bench.docSig?.dispose();
    bench.listSig?.dispose();
    bench.tasksSig?.dispose();
    bench.offlineSig?.dispose();
    bench.assetSig?.dispose();
    bench.signedUrlSig?.dispose();
    bench.publicUrlSig?.dispose();
    await bench.store?.dispose();
  },
};
