// arch: client
// Zero-dependency plain-Node ESM helpers for Firestore WebChannel live-push listening,
// optimistic handoff claiming with heartbeat renewal, agent replies, and room pruning.
// Its parts live beside it in collab-cli-*.mjs (crux#594); this entry keeps the 20 names products import.

export {
  DEFAULT_MAX_PER_ROOM,
  DEFAULT_MAX_TOTAL,
  DEFAULT_MAX_TASKS,
  DEFAULT_MAX_DOC_STATES,
  DEFAULT_CLAIM_TTL_MS,
  DEFAULT_HEARTBEAT_INTERVAL_MS,
  DEFAULT_PROGRESS_THROTTLE_MS,
  DEFAULT_INITIAL_BACKOFF_MS,
  DEFAULT_MAX_BACKOFF_MS,
  CollabCliError,
} from "./collab-cli-firestore.mjs";
export {
  watchCollection,
} from "./collab-cli-watch.mjs";
export {
  encodeCursor,
  decodeCursor,
  toWaitLine,
  waitHandoffs,
  claimHandoff,
  renewClaim,
  replyHandoff,
} from "./collab-cli-handoffs.mjs";
export {
  pruneRooms,
} from "./collab-cli-prune.mjs";
export {
  consumeProgress,
} from "./collab-cli-progress.mjs";
