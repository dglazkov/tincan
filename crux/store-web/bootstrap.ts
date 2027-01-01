// arch: client
// Bootstrap Firebase App, Auth, Firestore, and Cloud Storage from page config,
// automatically connecting local emulators when emulator hosts are configured.

import type { FirebaseApp } from "firebase/app";
import type { Auth } from "firebase/auth";
import {
  type EmulatorMockTokenOptions,
  type Firestore,
  type FirestoreSettings,
  connectFirestoreEmulator,
  initializeFirestore,
  persistentLocalCache,
  persistentMultipleTabManager,
  terminate,
} from "firebase/firestore";
import { type FirebaseStorage, connectStorageEmulator, getStorage } from "firebase/storage";
import {
  type EmulatorHosts,
  type FirebaseWebappConfig,
  initAuth,
  readPageConfig,
  resolveEmulators,
} from "./auth.ts";

export { type EmulatorHosts, type FirebaseWebappConfig, readPageConfig };

export interface StoreOptions {
  config?: FirebaseWebappConfig;
  emulators?: EmulatorHosts;
  appName?: string;
  mockUserToken?: string | EmulatorMockTokenOptions;
  firestoreSettings?: Partial<FirestoreSettings>;
  disableEmulatorWarnings?: boolean;
}

export interface Store {
  readonly app: FirebaseApp;
  readonly auth: Auth;
  readonly db: Firestore;
  readonly storage: FirebaseStorage;
  readonly config: FirebaseWebappConfig;
  readonly emulators: EmulatorHosts;
  readonly sandboxHost?: string;
  dispose(): Promise<void>;
}

const storesByApp = new WeakMap<FirebaseApp, Store>();

function parseHostPort(raw: string): { host: string; port: number } {
  const normalized = raw.includes("://") ? raw : `http://${raw}`;
  const url = new URL(normalized);
  const host = url.hostname.replace(/^\[|\]$/g, "");
  const port = url.port ? Number(url.port) : url.protocol === "https:" ? 443 : 80;
  if (!host || !Number.isInteger(port) || port <= 0) {
    throw new Error(`Invalid emulator host:port ${JSON.stringify(raw)}`);
  }
  return { host, port };
}

/**
 * Initializes Firebase App, Auth (via `initAuth`, without eager popup iframe),
 * Firestore (persistentLocalCache with persistentMultipleTabManager), and Storage, connecting emulators when set.
 */
export function initStore(options: StoreOptions = {}): Store {
  const { app, auth, config, emulators: authEmulators } = initAuth({
    config: options.config,
    emulators: options.emulators,
    appName: options.appName,
    disableEmulatorWarnings: options.disableEmulatorWarnings,
  });

  const existingStore = storesByApp.get(app);
  if (existingStore) return existingStore;

  const resolved =
    options.config || options.emulators
      ? resolveEmulators(options.config ?? config, options.emulators)
      : authEmulators;
  const emulators: EmulatorHosts = {
    firestore: resolved.firestore ?? authEmulators.firestore,
    storage: resolved.storage ?? authEmulators.storage,
    auth: resolved.auth ?? authEmulators.auth,
  };

  const hasIndexedDb = typeof indexedDB !== "undefined";
  const db = initializeFirestore(app, {
    ...(hasIndexedDb
      ? {
          localCache: persistentLocalCache({
            tabManager: persistentMultipleTabManager(),
          }),
        }
      : {}),
    ...options.firestoreSettings,
  });
  if (emulators.firestore) {
    const { host, port } = parseHostPort(emulators.firestore);
    connectFirestoreEmulator(
      db,
      host,
      port,
      options.mockUserToken ? { mockUserToken: options.mockUserToken } : undefined,
    );
  }

  const rawBucket = config.storageBucket ?? `${config.projectId}.appspot.com`;
  const bucketUrl = rawBucket.startsWith("gs://") ? rawBucket : `gs://${rawBucket}`;
  const storage = getStorage(app, bucketUrl);
  if (emulators.storage) {
    const { host, port } = parseHostPort(emulators.storage);
    connectStorageEmulator(storage, host, port);
  }

  const store: Store = {
    app,
    auth,
    db,
    storage,
    config,
    emulators,
    sandboxHost: config.sandboxHost,
    async dispose() {
      storesByApp.delete(app);
      await terminate(db);
    },
  };
  storesByApp.set(app, store);
  return store;
}
