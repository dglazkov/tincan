# Rooms

A room is the messages of one collection that share a `roomId`. A person's message is a handoff: `sendHandoff` writes
it `pending`, `waitHandoffs` emits it, `claimHandoff` makes it `claimed`, `consumeProgress` makes it `delegated` when
picked up as a delegated task, and `replyHandoff` answers it and makes it `done`.

A message can also wait, unsent to any collaborator: `noteHandoff` writes it `noted`, with a handoff's fields. No wait
emits it and no claim takes it. A project's security rules must let a person create a message at `noted`.

To collect messages and hand them over as one batch:

1. Collect: `noteHandoff(db, path, { roomId, text, context })` for each. It wakes no one.
2. Send: one `sendHandoff` in the same room, whose `context` lists their ids, as `{ notes: ["id1", "id2"] }`.
3. Answer: `replyHandoff` to that handoff, whose `context` gives each an outcome, as
   `{ outcomes: { id1: "fixed", id2: "open" } }`. Pass `keepOpen: true` on partial batch replies to append the `agent`
   reply referencing `handoffId` without transitioning the handoff document to `done` until the final reply arrives.

A noted message is never updated: where it stands is worked out from the handoffs that list it and their replies.
Pruning takes a room's oldest messages whatever their state, so bound how many wait.

## What each reads (crux#603)

Every document Firestore returns is a billed read, so each helper reads only what its work needs:

- `waitHandoffs` listens to a person's `pending` and `claimed` messages alone (`authorKind == "person"`, `state in
  [pending, claimed]`, and `roomId` when given). Replies, notes and `done` handoffs cost it nothing, before or while it
  waits. Firestore serves that filter from its automatic single-field indexes.
- `pruneRooms` counts first. Where a room may be over `maxPerRoom`, it reads one document to name each room and
  counts each; it then reads only the oldest it deletes, by `createdAt`. Reading a room's oldest asks for a composite
  index on `roomId` ascending and `createdAt` ascending. Without it, or where a message lacks a `createdAt` timestamp,
  it reads the room, or lists the collection, as before, and deletes the same.
- Once the collection is over `maxTotal` (default `2000`), `pruneRooms` trims it to 90% of `maxTotal` (`1800`), not
  to `maxTotal` itself, so the next 200 replies find the total under the cap and prune by count alone. Trimming to
  the cap left the next reply one over, and each reply after it named and counted every room to delete one message
  (crux#604).
- `consumeProgress` keeps the `updateTime` each of its writes returns and writes the next against it. A run of progress
  reads its handoff once; a write another writer made stale is refused, and only then is the handoff read again.

## Live turn progress and task ledger

When nerd runs a collaborator turn or delegated task for app handoffs, its `[collaborator].progress` command receives
newline-delimited JSON events (`started`, `step`, `saying`, `heartbeat`, `ended`, `tasks`, `task`) on standard input.
Pipe that stream into `consumeProgress({ projectId, collectionPath, tasksCollectionPath, ... })` from `collab-cli.mjs`
to update matching handoff documents in place and maintain a single-home task ledger without copying task fields onto
handoff docs:

- `started`: claims each listed handoff immediately with the reported `agent`/`model` name, extends `claimExpiresAt`,
  and records `progressAt`.
- `step` and `saying`: write throttled live progress fields (`progressKind`, `progressStep`, `progressMessage`,
  `progressAt`) and extend `claimExpiresAt`.
- `heartbeat`: extends `claimExpiresAt` and updates `progressAt` so long commands never time out.
- `ended`: clears active live progress fields; for non-delegated, non-`done` handoffs, clears the active claim back to
  `pending` and records a short `progressError` on failure/stop. Handoffs already at `delegated` stay untouched at
  `delegated` so `waitHandoffs` never re-emits them.
- `task`: upserts one document `{tasksCollectionPath}/{issue}` with `issue`, `project`, `title`, `url`, `status`
  (`queued | running | waiting | failed | done`), `eventIds`, optional `run`/`agent`/`model`/`effort`, `stepKind`,
  `stepWords`, `stepAt`, `sayingWords`, `sayingAt`, `asking`, `held`, `outcome`, `why`, `openedAt`, `closedAt`,
  `updatedAt`, plus immutable metadata returned once on creation by `resolveTaskMeta(task, ctx)`. With
  `fillMissingTaskMeta: true` (crux#588), `task` and `tasks` updates of an existing document also call it, with the
  stored fields as `ctx.existing`, and add only keys the document lacks in the same `updateTime`-guarded write, so a
  failed first lookup recovers on later progress and a link already stored is never overwritten. Non-`done` tasks
  referencing `event_ids` transition matching `pending`/`claimed` handoffs in `collectionPath` to `state: "delegated"`
  while clearing active turn claim/progress/error fields.
- `tasks`: startup/reconnect authoritative open-task snapshot. Upserts all snapshot tasks, transitions linked
  `pending`/`claimed` handoffs to `delegated`, and reconciles existing docs absent from the snapshot: `failed` docs are
  deleted (never turned into `done`), while `queued`/`running`/`waiting` docs transition to `status: "done"` with
  `closedAt` and `outcome: "Finished while offline"`.

### Bounds and browser signal

- `maxTasks` (default `100`): oldest `done` task docs beyond `maxTasks` are pruned after `done` writes, startup
  reconciliation, and optionally in `pruneRooms({ tasksCollectionPath, maxTasks })`, leaving open tasks untouched.
  With a composite index on `status` ascending and `closedAt` ascending, cleanup reads the excess and one
  more task per batch to check for a tie (crux#683). It checks the total and the number with timestamps in
  the same transaction as the deletion. If the counts disagree, a tie crosses the cutoff, the index is
  missing, or the limit is three or fewer, cleanup compares all finished tasks. Reconciliation reuses its
  snapshot. A task that changes before deletion forces a fresh comparison.
- `maxDocStates` (default `512`): `consumeProgress` evicts settled `docStates` entries after `ended` drains and enforces
  an LRU cap at `maxDocStates`.
- Browser UIs read tasks via `collabTasksSignal(db, tasksCollectionPath)` (single-collection query, zero composite index)
  and clear finished tasks manually via `dismissCollabTask` / `dismissCollabTasks` (`deleteDoc`).

Handoffs already marked `done` (as well as `noted` and non-person messages) are never overwritten, unknown event types
or fields are ignored, and malformed lines are skipped without crashing. Browser UIs read optional progress fields
reactively from `roomThreadSignal` (`RoomMessage`) with no new subscriptions or composite indexes.
