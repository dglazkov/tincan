// arch: client
// Type definitions for zero-dependency plain-Node Firestore collaboration CLI helpers.

export const DEFAULT_MAX_PER_ROOM: number;
export const DEFAULT_MAX_TOTAL: number;
export const DEFAULT_MAX_TASKS: number;
export const DEFAULT_MAX_DOC_STATES: number;
export const DEFAULT_CLAIM_TTL_MS: number;
export const DEFAULT_HEARTBEAT_INTERVAL_MS: number;
export const DEFAULT_PROGRESS_THROTTLE_MS: number;
export const DEFAULT_INITIAL_BACKOFF_MS: number;
export const DEFAULT_MAX_BACKOFF_MS: number;

export class CollabCliError extends Error {
  code?: string;
  status?: number;
  body?: unknown;
  constructor(message: string, details?: { code?: string; status?: number; body?: unknown });
}

export interface CollabEndpointOptions {
  projectId: string;
  collectionPath: string;
  databaseId?: string;
  host?: string;
  baseUrl?: string;
  /**
   * The caller's own bearer token (or `getToken`). Refused with a plain-HTTP origin that is not loopback (127.0.0.1,
   * [::1], localhost); sent to the emulator `FIRESTORE_EMULATOR_HOST` names, with neither `host` nor `baseUrl`, only
   * after one line on standard error for each process naming its origin (crux#632). Without one, an emulator gets `owner`.
   */
  token?: string;
  getToken?: () => Promise<string> | string;
  fetch?: typeof globalThis.fetch;
}

export interface WatchChange {
  kind: "upsert" | "delete" | "remove";
  id: string;
  path: string;
  data?: Record<string, unknown>;
  createTime?: string;
  updateTime?: string;
  readTime?: string;
}

export interface WatchSnapshot {
  type: "snapshot";
  changes: WatchChange[];
  readTime?: string;
  resumeToken?: string;
  reset: boolean;
  current: boolean;
}

export interface WatchCollectionOptions extends CollabEndpointOptions {
  roomId?: string;
  /** A Firestore structured-query filter, ANDed with `roomId`, so the listen reads only what it finds; `waitHandoffs` sets its own (crux#603). */
  where?: Record<string, unknown>;
  resumeToken?: string;
  signal?: AbortSignal;
  initialBackoffMs?: number;
  maxBackoffMs?: number;
  onReconnect?: (info: { attempt: number; delayMs: number; error: Error }) => void;
  /** Timer for every wait (reconnect backoff, session teardown); defaults to `globalThis.setTimeout` (crux#594). */
  setTimeout?: typeof globalThis.setTimeout;
  clearTimeout?: typeof globalThis.clearTimeout;
}

export interface WaitHandoffsOptions extends WatchCollectionOptions {
  stream?: boolean;
  cursor?: string;
  /** Clock for claim expiry; defaults to `Date.now`. */
  now?: () => number;
  /** Timer that wakes the stream at the earliest claim expiry and backs off its reconnects; defaults to `globalThis.setTimeout`. */
  setTimeout?: typeof globalThis.setTimeout;
  clearTimeout?: typeof globalThis.clearTimeout;
  formatSummary?: (doc: WatchChange) => string;
}

export interface WaitLine {
  id: string;
  roomId: string;
  text: string;
  summary: string;
  cursor: string;
}

export interface WaitHandoffEvent extends WaitLine {
  path: string;
  authorKind: string;
  authorName?: string;
  uid?: string;
  state: string;
  context?: Record<string, unknown>;
  createdAt?: string;
  updateTime?: string;
  claimExpired?: boolean;
  claimedBy?: string;
  claimExpiresAt?: string;
}

export interface CursorState {
  r?: string;
  t?: string;
  ids: string[];
}

export interface ClaimHeartbeat {
  stop(): void;
}

export interface ClaimHeartbeatOptions {
  intervalMs?: number;
  ttlMs?: number;
  onError?: (err: unknown) => void;
}

export interface ClaimHandle {
  readonly id: string;
  readonly path: string;
  readonly roomId: string;
  readonly claimedBy: string;
  readonly claimedAt: string;
  readonly claimExpiresAt: string;
  readonly updateTime: string;
  renew(ttlMs?: number): Promise<ClaimHandle>;
  startHeartbeat(options?: ClaimHeartbeatOptions): ClaimHeartbeat;
}

export interface ClaimHandoffOptions extends CollabEndpointOptions {
  handoffId: string;
  claimedBy: string;
  ttlMs?: number;
  ttlSeconds?: number;
  renew?: boolean;
  expectedUpdateTime?: string;
  now?: () => number;
}

export interface ReplyHandoffOptions extends CollabEndpointOptions {
  text: string;
  roomId?: string;
  handoffId?: string;
  authorName?: string;
  claimedBy?: string;
  replyId?: string;
  context?: Record<string, unknown>;
  keepOpen?: boolean;
  maxPerRoom?: number;
  maxTotal?: number;
  tasksCollectionPath?: string;
  maxTasks?: number;
  prune?: boolean;
}

export interface PruneRoomsOptions extends CollabEndpointOptions {
  roomId?: string;
  maxPerRoom?: number;
  maxTotal?: number;
  tasksCollectionPath?: string;
  maxTasks?: number;
}

export interface PruneRoomsResult {
  deleted: number;
  deletedIds: string[];
  totalBefore: number;
  totalAfter: number;
  roomsPruned: number;
  tasksDeleted?: number;
  tasksDeletedIds?: string[];
}

export interface ReplyHandoffResult {
  replyId: string;
  replyPath: string;
  roomId: string;
  handoffId?: string;
  pruned?: PruneRoomsResult;
}

export function watchCollection(
  options: WatchCollectionOptions,
): AsyncGenerator<WatchSnapshot, void, void>;

export function waitHandoffs(
  options: WaitHandoffsOptions & { stream: true },
): AsyncGenerator<WaitHandoffEvent, void, void>;
export function waitHandoffs(
  options: WaitHandoffsOptions & { stream?: false },
): Promise<WaitHandoffEvent>;

export function toWaitLine(event: WaitHandoffEvent): WaitLine;
export function encodeCursor(state: { r?: string; t?: string; ids?: string[] }): string;
export function decodeCursor(cursor: string): CursorState | undefined;

export function claimHandoff(options: ClaimHandoffOptions): Promise<ClaimHandle>;
export function renewClaim(options: ClaimHandoffOptions): Promise<ClaimHandle>;
export function replyHandoff(options: ReplyHandoffOptions): Promise<ReplyHandoffResult>;
export function pruneRooms(options: PruneRoomsOptions): Promise<PruneRoomsResult>;

export type ProgressEventType =
  | "started"
  | "step"
  | "saying"
  | "heartbeat"
  | "ended"
  | "task"
  | "tasks"
  | (string & {});

export type ProgressStepKind = "read" | "edit" | "search" | "test" | "command" | (string & {});

export type ProgressTaskStatus =
  | "queued"
  | "running"
  | "waiting"
  | "failed"
  | "done"
  | (string & {});

export interface ProgressTaskStep {
  kind?: ProgressStepKind;
  words?: string;
  at?: string;
  [key: string]: unknown;
}

export interface ProgressTaskSaying {
  words?: string;
  at?: string;
  [key: string]: unknown;
}

export interface ProgressTask {
  issue: number;
  project?: string;
  title?: string;
  url?: string;
  event_ids?: string[];
  eventIds?: string[];
  status?: ProgressTaskStatus;
  run?: string;
  agent?: string;
  model?: string;
  effort?: string;
  step?: ProgressTaskStep | string | null;
  saying?: ProgressTaskSaying | string | null;
  asking?: string | boolean | null;
  held?: boolean | string | null;
  outcome?: string | null;
  why?: string | null;
  opened_at?: string;
  closed_at?: string | null;
  openedAt?: string;
  closedAt?: string | null;
  [key: string]: unknown;
}

export interface ProgressEvent {
  type: ProgressEventType;
  at?: string;
  event_ids?: string[];
  run?: string;
  agent?: string;
  model?: string;
  effort?: string;
  kind?: ProgressStepKind;
  words?: string;
  outcome?: string;
  why?: string;
  task?: ProgressTask;
  tasks?: ProgressTask[];
  [key: string]: unknown;
}

export interface ResolveTaskMetaContext {
  projectId: string;
  collectionPath: string;
  tasksCollectionPath: string;
  event: ProgressEvent;
  /**
   * The task document's stored fields, present only when `fillMissingTaskMeta` asks to fill an
   * existing document (crux#588). Return `undefined` to skip a task already linked; fall back to
   * `existing.eventIds` when the update omits `event_ids`.
   */
  existing?: Record<string, unknown>;
}

export interface ConsumeProgressOptions extends CollabEndpointOptions {
  input?: AsyncIterable<Uint8Array | string> | ReadableStream<Uint8Array | string>;
  tasksCollectionPath?: string;
  maxTasks?: number;
  maxDocStates?: number;
  resolveTaskMeta?: (
    task: ProgressTask,
    ctx: ResolveTaskMetaContext,
  ) =>
    | Promise<Record<string, unknown> | null | undefined>
    | Record<string, unknown>
    | null
    | undefined;
  /**
   * Opt-in (crux#588): also call `resolveTaskMeta` on `task` and `tasks` updates of an existing task
   * document, with `ctx.existing`, and write the keys it lacks in the same `updateTime`-guarded
   * write. Keys the document already holds are never overwritten. Off by default: details resolve
   * once, on creation.
   */
  fillMissingTaskMeta?: boolean;
  ttlMs?: number;
  ttlSeconds?: number;
  throttleMs?: number;
  signal?: AbortSignal;
  now?: () => number;
  setTimeout?: typeof globalThis.setTimeout;
  clearTimeout?: typeof globalThis.clearTimeout;
  onError?: (error: unknown, context: { handoffId?: string; event?: ProgressEvent; line?: string }) => void;
}

export interface ConsumeProgressResult {
  eventsRead: number;
  eventsApplied: number;
  writesCommitted: number;
  linesSkipped: number;
  handoffsProtected: number;
  tasksWritten: number;
  tasksReconciled: number;
  tasksPruned: number;
  docStatesSize: number;
  peakDocStates: number;
  docStatesEvicted: number;
}

export function consumeProgress(options: ConsumeProgressOptions): Promise<ConsumeProgressResult>;
