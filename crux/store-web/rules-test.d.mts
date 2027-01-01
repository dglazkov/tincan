// arch: none — TypeScript declarations for rules-test.mjs.
export const SERVER_TIMESTAMP: unique symbol;

export class RulesTestError extends Error {
  status?: number;
  code?: string;
  body?: unknown;
  constructor(message: string, details?: { status?: number; code?: string; body?: unknown });
}

export interface GoogleJwtOptions {
  projectId?: string;
  email?: string;
  emailVerified?: boolean;
  name?: string;
  claims?: Record<string, unknown>;
  nowSecs?: number;
}

export interface CustomJwtOptions {
  projectId?: string;
  nowSecs?: number;
}

export interface StorageObjectMetadata {
  name: string;
  bucket: string;
  generation: string;
  metageneration: string;
  contentType: string;
  size: string;
  /** Firebase's permanent download tokens, a comma between them. */
  downloadTokens?: string;
  metadata?: Record<string, string>;
  [key: string]: unknown;
}

export interface StorageListResult {
  items: Array<{ name: string; bucket: string }>;
  prefixes: string[];
}

export interface RulesTestContext {
  readonly uid: string | undefined;
  readonly token: string | undefined;
  getDoc<T = Record<string, unknown>>(path: string): Promise<T | undefined>;
  createDoc(path: string, data: Record<string, unknown>): Promise<void>;
  setDoc(path: string, data: Record<string, unknown>): Promise<void>;
  updateDoc(path: string, data: Record<string, unknown>): Promise<void>;
  deleteDoc(path: string): Promise<void>;
  listDocs<T = Record<string, unknown>>(
    collectionPath: string,
  ): Promise<Array<{ id: string; path: string; data: T }>>;
  runQuery<T = Record<string, unknown>>(
    structuredQuery: Record<string, unknown>,
    options?: { parent?: string },
  ): Promise<Array<{ id: string; path: string; data: T }>>;
  upload(
    path: string,
    data: Uint8Array | ArrayBuffer | string,
    options?: { contentType?: string; metadata?: Record<string, string> },
  ): Promise<StorageObjectMetadata>;
  download(path: string, options?: { token?: string }): Promise<Uint8Array>;
  downloadText(path: string): Promise<string>;
  getMetadata(path: string): Promise<StorageObjectMetadata>;
  removeDownloadTokens(path: string): Promise<void>;
  listStorage(prefix?: string): Promise<StorageListResult>;
  deleteStorage(path: string): Promise<void>;
}

export interface RulesTestEnvOptions {
  projectId?: string;
  bucket?: string;
  host?: string;
  bin?: string;
  forceSpawn?: boolean;
  /** How long the emulator may take to start: 30,000 unless given. */
  startupTimeoutMs?: number;
  /** How long one request to the emulator may take, loading rules included: 30,000 unless given. */
  requestTimeoutMs?: number;
  firestoreRules?: string;
  firestoreRulesPath?: string;
  storageRules?: string;
  storageRulesPath?: string;
}

export interface RulesTestEnv {
  readonly host: string;
  readonly firestoreHost: string;
  readonly storageHost: string;
  readonly authHost: string;
  readonly projectId: string;
  readonly bucket: string;
  clientConfig(overrides?: Record<string, unknown>): {
    projectId: string;
    apiKey: string;
    storageBucket: string;
    emulators: {
      firestore: string;
      storage: string;
      auth: string;
    };
    [key: string]: unknown;
  };
  loadFirestoreRules(content: string): Promise<void>;
  loadStorageRules(content: string): Promise<void>;
  clear(): Promise<void>;
  clearFirestore(): Promise<void>;
  clearStorage(): Promise<void>;
  clearAuth(): Promise<void>;
  unauthenticated(): RulesTestContext;
  google(uid: string, options?: GoogleJwtOptions): RulesTestContext;
  custom(uid: string, claims?: Record<string, unknown>, options?: CustomJwtOptions): RulesTestContext;
  authenticated(token: string, uid?: string): RulesTestContext;
  owner(): RulesTestContext;
  withSecurityRulesDisabled<T>(fn: (owner: RulesTestContext) => Promise<T>): Promise<T>;
  close(): Promise<void>;
}

export function mintUnsignedJwt(payload: Record<string, unknown>): string;
export function mintGoogleJwt(uid: string, options?: GoogleJwtOptions): string;
export function mintCustomJwt(
  uid: string,
  claims?: Record<string, unknown>,
  options?: CustomJwtOptions,
): string;
export function findEmulatorBin(explicitBin?: string): string;
export function assertSucceeds<T>(promise: Promise<T>, message?: string): Promise<T>;
export function assertFails(
  promise: Promise<unknown>,
  expected?: string | RegExp | { status?: number; code?: string },
  message?: string,
): Promise<Error>;
export function createRulesTestEnv(options?: RulesTestEnvOptions): Promise<RulesTestEnv>;
