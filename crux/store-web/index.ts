// arch: client
// Public entry point for crux's store-web part: store bootstrap, reactive Lit signals bridge, and Storage helpers.

export {
  type AuthHandle,
  type AuthInitOptions,
  type GoogleSignIn,
  type GoogleSignInOptions,
  type GoogleSignInRefreshResult,
  type GoogleSignInState,
  SignInHttpError,
  googleSignIn,
  initAuth,
} from "./auth.ts";

export {
  type EmulatorHosts,
  type FirebaseWebappConfig,
  type Store,
  type StoreOptions,
  initStore,
  readPageConfig,
} from "./bootstrap.ts";

export {
  type StoreSignal,
  type StoreSignalState,
  docSignal,
  querySignal,
} from "./signals.ts";

export {
  type ContentAddressedAsset,
  type MediaAssetInput,
  type MediaAssetRef,
  type MediaUrlResolution,
  type MediaUrlResolver,
  type MediaUrlSignal,
  type MediaUrlSignalOptions,
  type MediaUrlState,
  type SignedUrlResolverOptions,
  type UploadContentAddressedOptions,
  type UploadProgress,
  DEFAULT_HASH_CHUNK_BYTES,
  assetPath,
  hashSha256Hex,
  mediaUrlSignal,
  publicStorageResolver,
  signedUrlResolver,
  uploadContentAddressed,
} from "./storage.ts";

export {
  type CollabAuthorKind,
  type CollabHandoffState,
  type CollabProgressKind,
  type CollabTask,
  type CollabTaskStatus,
  type CollabTasksSignalOptions,
  type RoomMessage,
  type RoomThreadSignalOptions,
  type SendHandoffInput,
  type SendHandoffResult,
  collabTasksSignal,
  dismissCollabTask,
  dismissCollabTasks,
  noteHandoff,
  roomThreadSignal,
  sendHandoff,
  toTimestampMillis,
} from "./collab.ts";
