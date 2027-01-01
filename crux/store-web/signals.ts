// arch: client
// Reactive Firestore-to-Lit-Signals bridge with optimistic local write and remote snapshot updates.

import { Signal } from "@lit-labs/signals";
import {
  type DocumentData,
  type DocumentReference,
  type DocumentSnapshot,
  type Query,
  type QuerySnapshot,
  type SnapshotListenOptions,
  type Unsubscribe,
  onSnapshot,
} from "firebase/firestore";

export type StoreSignalState<T> =
  | { status: "loading"; value: undefined; error: undefined; fromCache: boolean }
  | { status: "ready"; value: T; error: undefined; fromCache: boolean }
  | { status: "error"; value: T | undefined; error: Error; fromCache: boolean };

export type StoreSignal<T> = Signal.Computed<StoreSignalState<T>> & {
  dispose(): void;
  readonly disposed: boolean;
};

function toError(err: unknown): Error {
  return err instanceof Error ? err : new Error(String(err));
}

function defaultDocParse<AppModelType, DbModelType extends DocumentData>(
  snap: DocumentSnapshot<AppModelType, DbModelType>,
): AppModelType | undefined {
  return snap.exists() ? snap.data() : undefined;
}

function defaultQueryParse<AppModelType, DbModelType extends DocumentData>(
  snap: QuerySnapshot<AppModelType, DbModelType>,
): AppModelType[] {
  return snap.docs.map((d) => d.data());
}

const LISTEN_OPTIONS: SnapshotListenOptions = { includeMetadataChanges: true };

function createSnapshotSignal<TSnap extends { metadata: { fromCache: boolean } }, T>(
  subscribe: (
    options: SnapshotListenOptions,
    onNext: (snap: TSnap) => void,
    onError: (err: Error) => void,
  ) => Unsubscribe,
  parse: (snap: TSnap) => T,
): StoreSignal<T> {
  const state = new Signal.State<StoreSignalState<T>>({
    status: "loading",
    value: undefined,
    error: undefined,
    fromCache: false,
  });

  let disposed = false;
  let unsubscribe: Unsubscribe | undefined;

  const stop = subscribe(
    LISTEN_OPTIONS,
    (snap) => {
      if (disposed) return;
      try {
        const value = parse(snap);
        state.set({
          status: "ready",
          value,
          error: undefined,
          fromCache: snap.metadata.fromCache,
        });
      } catch (err) {
        state.set({
          status: "error",
          value: state.get().value,
          error: toError(err),
          fromCache: snap.metadata.fromCache,
        });
      }
    },
    (err) => {
      if (disposed) return;
      state.set({
        status: "error",
        value: state.get().value,
        error: toError(err),
        fromCache: false,
      });
    },
  );

  if (disposed) {
    stop();
  } else {
    unsubscribe = stop;
  }

  const computed = new Signal.Computed<StoreSignalState<T>>(() => state.get());
  const out = Object.assign(computed, {
    dispose() {
      if (disposed) return;
      disposed = true;
      unsubscribe?.();
      unsubscribe = undefined;
    },
  });
  Object.defineProperty(out, "disposed", {
    get: () => disposed,
    enumerable: true,
  });
  return out as StoreSignal<T>;
}

/** Subscribes a Lit signal to a Firestore document reference, updating on optimistic writes and remote snapshots. */
export function docSignal<
  T = DocumentData | undefined,
  AppModelType = DocumentData,
  DbModelType extends DocumentData = DocumentData,
>(
  ref: DocumentReference<AppModelType, DbModelType>,
  parse: (snap: DocumentSnapshot<AppModelType, DbModelType>) => T = defaultDocParse as (
    snap: DocumentSnapshot<AppModelType, DbModelType>,
  ) => T,
): StoreSignal<T> {
  return createSnapshotSignal(
    (options, onNext, onError) => onSnapshot(ref, options, onNext, onError),
    parse,
  );
}

/** Subscribes a Lit signal to a Firestore query, updating on optimistic writes and remote snapshots. */
export function querySignal<
  T = DocumentData[],
  AppModelType = DocumentData,
  DbModelType extends DocumentData = DocumentData,
>(
  query: Query<AppModelType, DbModelType>,
  parse: (snap: QuerySnapshot<AppModelType, DbModelType>) => T = defaultQueryParse as (
    snap: QuerySnapshot<AppModelType, DbModelType>,
  ) => T,
): StoreSignal<T> {
  return createSnapshotSignal(
    (options, onNext, onError) => onSnapshot(query, options, onNext, onError),
    parse,
  );
}
