// arch: layer web as signedIn
// Single-home browser store accessors and reactive Lit signals, checked by `nerd project arch`.

import type { Signal } from "@lit-labs/signals";
import { doc } from "firebase/firestore";
import {
  type ContentAddressedAsset,
  type GoogleSignIn,
  type GoogleSignInOptions,
  type MediaAssetInput,
  type MediaUrlSignal,
  type Store,
  type StoreSignal,
  docSignal,
  googleSignIn,
  initStore,
  mediaUrlSignal,
  signedUrlResolver,
  uploadContentAddressed,
} from "../crux/store-web/index.ts";

export interface UploadGrant {
  allowUpload?: boolean;
}

/** Initializes Firebase Auth, Firestore (offline cache), and Cloud Storage from page config. */
export function openStore(): Store {
  return initStore();
}

/** Creates the shared wait-for-server Google sign-in helper backed by the store's Firebase Auth instance. */
export function createSignIn<TSession = void>(
  store: Store,
  options: Omit<GoogleSignInOptions<TSession>, "auth"> = {},
): GoogleSignIn<TSession> {
  return googleSignIn<TSession>({ ...options, auth: store.auth });
}

/** Subscribes a Lit signal to the signed-in user's upload grant document. */
// arch: reads upload-grant at uploads/{uid}
export function uploadGrantSignal(
  store: Store,
  uid: string,
): StoreSignal<UploadGrant | undefined> {
  return docSignal(doc(store.db, `uploads/${uid}`), (snap) =>
    snap.exists() ? (snap.data() as UploadGrant) : undefined,
  );
}

/**
 * Hashes and uploads a content-addressed blob write-once under the signed-in user's own `blobs/{uid}/{sha256}`.
 * Tell the server `asset.sha256` once it is done: it records the upload under the same signed-in user (crux#665).
 */
// arch: writes blob at bucket:blobs/{uid}/{sha256}
export function uploadBlob(
  store: Store,
  blob: Blob | Uint8Array | ArrayBuffer,
  contentType?: string,
): Promise<ContentAddressedAsset> {
  const uid = store.auth.currentUser?.uid;
  if (!uid) {
    return Promise.reject(new Error("sign in before uploading"));
  }
  return uploadContentAddressed(store.storage, `blobs/${uid}`, blob, { contentType });
}

/** Reactively resolves short-lived signed URLs for private media paths from the Rust server. */
export function privateMediaSignal(
  store: Store,
  assetSignal: Signal.State<MediaAssetInput> | Signal.Computed<MediaAssetInput>,
  endpoint = "/api/media-url",
): MediaUrlSignal {
  return mediaUrlSignal(
    assetSignal,
    signedUrlResolver(endpoint, {
      getIdToken: () => store.auth.currentUser?.getIdToken() ?? Promise.resolve(null),
    }),
  );
}
