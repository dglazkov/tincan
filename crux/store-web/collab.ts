// arch: client
// Browser-only reactive room-thread signal and person-message writers built on single-field Firestore queries.
// ROOMS.md beside this file says how a room's messages go from one state to the next.

import {
  type DocumentData,
  type Firestore,
  type QueryDocumentSnapshot,
  Timestamp,
  addDoc,
  collection,
  deleteDoc,
  doc,
  query,
  serverTimestamp,
  setDoc,
  where,
} from "firebase/firestore";
import { type StoreSignal, querySignal } from "./signals.ts";

export type CollabAuthorKind = "person" | "agent" | (string & {});

export type CollabHandoffState =
  | "noted"
  | "pending"
  | "claimed"
  | "delegated"
  | "done"
  | (string & {});

export type CollabTaskStatus =
  | "queued"
  | "running"
  | "waiting"
  | "failed"
  | "done"
  | (string & {});

export type CollabProgressKind =
  | "read"
  | "edit"
  | "search"
  | "test"
  | "command"
  | "saying"
  | (string & {});

export interface RoomMessage {
  id: string;
  roomId: string;
  authorKind: CollabAuthorKind;
  authorName?: string;
  uid?: string;
  updatedBy?: string;
  text: string;
  summary?: string;
  context?: Record<string, unknown>;
  state?: CollabHandoffState;
  handoffId?: string;
  replyId?: string;
  claimedBy?: string;
  claimedAt?: unknown;
  claimExpiresAt?: unknown;
  progressKind?: CollabProgressKind;
  progressStep?: string;
  progressMessage?: string;
  progressAt?: unknown;
  progressError?: string;
  doneAt?: unknown;
  createdAt?: unknown;
  updatedAt?: unknown;
  [key: string]: unknown;
}

export interface RoomThreadSignalOptions<T extends RoomMessage = RoomMessage> {
  parse?: (snap: QueryDocumentSnapshot<DocumentData, DocumentData>) => T;
}

export interface SendHandoffInput {
  roomId: string;
  text: string;
  context?: Record<string, unknown>;
  authorName?: string;
  uid?: string;
  updatedBy?: string;
  summary?: string;
  id?: string;
}

export interface SendHandoffResult {
  id: string;
  path: string;
}

export interface CollabTask {
  id: string;
  issue: number;
  project: string;
  title: string;
  url: string;
  status: CollabTaskStatus;
  eventIds: string[];
  run?: string;
  agent?: string;
  model?: string;
  effort?: string;
  stepKind?: CollabProgressKind;
  stepWords?: string;
  stepAt?: unknown;
  sayingWords?: string;
  sayingAt?: unknown;
  asking?: string;
  held?: boolean | string;
  outcome?: string;
  why?: string;
  openedAt?: unknown;
  closedAt?: unknown;
  updatedAt?: unknown;
  [key: string]: unknown;
}

export interface CollabTasksSignalOptions<T extends CollabTask = CollabTask> {
  parse?: (snap: QueryDocumentSnapshot<DocumentData, DocumentData>) => T;
}

function cleanCollectionPath(path: string): string {
  const parts = path
    .replace(/^\/+|\/+$/g, "")
    .split("/")
    .filter(Boolean);
  if (parts.length < 1 || parts.length % 2 !== 1) {
    throw new Error(`Invalid Firestore collection path ${JSON.stringify(path)}`);
  }
  return parts.join("/");
}

/** Converts a Firestore Timestamp, Date, ISO string, or epoch number into epoch milliseconds. */
export function toTimestampMillis(value: unknown): number | undefined {
  if (value == null) return undefined;
  if (value instanceof Timestamp) return value.toMillis();
  if (value instanceof Date) {
    const ms = value.getTime();
    return Number.isFinite(ms) ? ms : undefined;
  }
  if (typeof value === "number") {
    return Number.isFinite(value) ? value : undefined;
  }
  if (typeof value === "string") {
    const ms = Date.parse(value);
    return Number.isFinite(ms) ? ms : undefined;
  }
  if (typeof value === "object") {
    const maybe = value as { toMillis?: () => number; seconds?: unknown; nanoseconds?: unknown };
    if (typeof maybe.toMillis === "function") {
      const ms = maybe.toMillis();
      return Number.isFinite(ms) ? ms : undefined;
    }
    if (typeof maybe.seconds === "number") {
      const nanos = typeof maybe.nanoseconds === "number" ? maybe.nanoseconds : 0;
      return maybe.seconds * 1000 + Math.floor(nanos / 1_000_000);
    }
  }
  return undefined;
}

function defaultParseRoomMessage(
  snap: QueryDocumentSnapshot<DocumentData, DocumentData>,
): RoomMessage {
  // Estimate pending server timestamps so optimistic local writes stay ordered at the end immediately.
  const data = snap.data({ serverTimestamps: "estimate" }) as Record<string, unknown>;
  return {
    ...(data as Omit<RoomMessage, "id">),
    id: snap.id,
    roomId: typeof data.roomId === "string" ? data.roomId : "",
    authorKind: typeof data.authorKind === "string" ? data.authorKind : "person",
    text: typeof data.text === "string" ? data.text : "",
  };
}

function compareRoomMessages(a: RoomMessage, b: RoomMessage): number {
  const aMs = toTimestampMillis(a.createdAt) ?? Number.MAX_SAFE_INTEGER;
  const bMs = toTimestampMillis(b.createdAt) ?? Number.MAX_SAFE_INTEGER;
  if (aMs !== bMs) return aMs - bMs;
  return a.id < b.id ? -1 : a.id > b.id ? 1 : 0;
}

/**
 * Subscribes a reactive Lit signal to a single room's thread using a single-field
 * `where("roomId", "==", roomId)` query sorted client-side by `createdAt` ascending
 * so no custom Firestore composite index is required.
 */
export function roomThreadSignal<T extends RoomMessage = RoomMessage>(
  db: Firestore,
  collectionPath: string,
  roomId: string,
  options: RoomThreadSignalOptions<T> = {},
): StoreSignal<T[]> {
  const cleanPath = cleanCollectionPath(collectionPath);
  if (typeof roomId !== "string" || !roomId.trim()) {
    throw new Error("roomThreadSignal requires a non-empty roomId");
  }
  const parseDoc = options.parse ?? (defaultParseRoomMessage as (
    snap: QueryDocumentSnapshot<DocumentData, DocumentData>,
  ) => T);
  const q = query(collection(db, cleanPath), where("roomId", "==", roomId));
  return querySignal(q, (snap) => snap.docs.map(parseDoc).sort(compareRoomMessages));
}

async function writePersonMessage(
  writer: string,
  state: CollabHandoffState,
  db: Firestore,
  collectionPath: string,
  input: SendHandoffInput,
): Promise<SendHandoffResult> {
  const cleanPath = cleanCollectionPath(collectionPath);
  if (typeof input.roomId !== "string" || !input.roomId.trim()) {
    throw new Error(`${writer} requires a non-empty roomId`);
  }
  if (typeof input.text !== "string") {
    throw new TypeError(`${writer} requires text to be a string`);
  }

  const payload: Record<string, unknown> = {
    roomId: input.roomId,
    authorKind: "person",
    state,
    text: input.text,
    createdAt: serverTimestamp(),
    updatedAt: serverTimestamp(),
  };

  if (input.context !== undefined) payload.context = input.context;
  if (input.authorName !== undefined) payload.authorName = input.authorName;
  if (input.uid !== undefined) payload.uid = input.uid;
  const updatedBy = input.updatedBy ?? input.uid;
  if (updatedBy !== undefined) payload.updatedBy = updatedBy;
  if (input.summary !== undefined) payload.summary = input.summary;

  const colRef = collection(db, cleanPath);
  if (input.id !== undefined) {
    const docId = cleanSingleDocId(input.id, "handoff document id", true);
    const docRef = doc(colRef, docId);
    await setDoc(docRef, payload);
    return { id: docRef.id, path: docRef.path };
  }

  const docRef = await addDoc(colRef, payload);
  return { id: docRef.id, path: docRef.path };
}

/**
 * Writes a `person`-authored `pending` handoff document into `collectionPath` for `roomId`.
 * Omits claim and agent fields so security rules can distinguish browser handoffs from agent writes.
 */
export async function sendHandoff(
  db: Firestore,
  collectionPath: string,
  input: SendHandoffInput,
): Promise<SendHandoffResult> {
  return writePersonMessage("sendHandoff", "pending", db, collectionPath, input);
}

/**
 * Writes a `person`-authored `noted` message, which waits in its room: no wait emits it and no
 * agent can claim it. Its fields are a handoff's, so a later handoff's `context` can list its id.
 */
export async function noteHandoff(
  db: Firestore,
  collectionPath: string,
  input: SendHandoffInput,
): Promise<SendHandoffResult> {
  return writePersonMessage("noteHandoff", "noted", db, collectionPath, input);
}

function cleanSingleDocId(raw: unknown, label: string, rejectWhitespace: boolean): string {
  const trimmed = typeof raw === "string" ? raw.trim() : "";
  if (
    !trimmed ||
    (rejectWhitespace && trimmed !== raw) ||
    trimmed === "." ||
    trimmed === ".." ||
    trimmed.includes("/")
  ) {
    throw new Error(`Invalid ${label} ${JSON.stringify(raw)}`);
  }
  return trimmed;
}

function cleanTaskDocId(issueOrId: number | string): string {
  if (typeof issueOrId === "number") {
    if (!Number.isInteger(issueOrId) || issueOrId < 0) {
      throw new Error(`Invalid collab task issue ${JSON.stringify(issueOrId)}`);
    }
    return String(issueOrId);
  }
  return cleanSingleDocId(issueOrId, "collab task document id", false);
}

function defaultParseCollabTask(
  snap: QueryDocumentSnapshot<DocumentData, DocumentData>,
): CollabTask {
  const data = snap.data({ serverTimestamps: "estimate" }) as Record<string, unknown>;
  const rawIssue =
    typeof data.issue === "number" && Number.isFinite(data.issue)
      ? data.issue
      : /^\d+$/.test(snap.id)
        ? Number.parseInt(snap.id, 10)
        : 0;
  return {
    ...(data as Omit<
      CollabTask,
      "id" | "issue" | "project" | "title" | "url" | "status" | "eventIds"
    >),
    id: snap.id,
    issue: rawIssue,
    project: typeof data.project === "string" ? data.project : "",
    title: typeof data.title === "string" ? data.title : "",
    url: typeof data.url === "string" ? data.url : "",
    status: typeof data.status === "string" && data.status ? data.status : "queued",
    eventIds: Array.isArray(data.eventIds)
      ? data.eventIds.filter((item): item is string => typeof item === "string")
      : [],
  };
}

function compareCollabTasks(a: CollabTask, b: CollabTask): number {
  const aMs = toTimestampMillis(a.openedAt) ?? toTimestampMillis(a.updatedAt) ?? 0;
  const bMs = toTimestampMillis(b.openedAt) ?? toTimestampMillis(b.updatedAt) ?? 0;
  if (aMs !== bMs) return bMs - aMs;
  if (a.issue !== b.issue) return b.issue - a.issue;
  return a.id < b.id ? -1 : a.id > b.id ? 1 : 0;
}

/**
 * Subscribes a reactive Lit signal to a single-collection task ledger `{tasksCollectionPath}`
 * using a plain collection query (zero composite index required).
 */
export function collabTasksSignal<T extends CollabTask = CollabTask>(
  db: Firestore,
  tasksCollectionPath: string,
  options: CollabTasksSignalOptions<T> = {},
): StoreSignal<T[]> {
  const cleanPath = cleanCollectionPath(tasksCollectionPath);
  const parseDoc =
    options.parse ??
    (defaultParseCollabTask as (snap: QueryDocumentSnapshot<DocumentData, DocumentData>) => T);
  return querySignal(query(collection(db, cleanPath)), (snap) =>
    snap.docs.map(parseDoc).sort(compareCollabTasks),
  );
}

/** Deletes a single finished task document from `tasksCollectionPath` via `deleteDoc`. */
export async function dismissCollabTask(
  db: Firestore,
  tasksCollectionPath: string,
  issueOrId: number | string,
): Promise<void> {
  const cleanPath = cleanCollectionPath(tasksCollectionPath);
  const docId = cleanTaskDocId(issueOrId);
  await deleteDoc(doc(collection(db, cleanPath), docId));
}

/** Deletes multiple finished task documents from `tasksCollectionPath` via `deleteDoc`. */
export async function dismissCollabTasks(
  db: Firestore,
  tasksCollectionPath: string,
  issuesOrIds: ReadonlyArray<number | string>,
): Promise<void> {
  const cleanPath = cleanCollectionPath(tasksCollectionPath);
  const docIds = [...new Set(issuesOrIds.map(cleanTaskDocId))];
  if (docIds.length === 0) return;
  const colRef = collection(db, cleanPath);
  await Promise.all(docIds.map((docId) => deleteDoc(doc(colRef, docId))));
}
