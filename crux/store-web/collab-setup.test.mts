// arch: none — the shared setup of the store-web collab tests (collab*.test.mts, crux#618): the collab rules, seeding,
// waiting for a signal, and expectedPrunes, the one statement of what a prune deletes.
// It holds no test. Its name ends in .test.mts so that, as the tests are, it ships to no product and stays out of scaffold.

import type { StoreSignal } from "./index.ts";
import type { RulesTestEnv } from "./rules-test.mjs";

export const PROJECT_ID = "collab-test";
export const COLLECTION = "collab_rooms";
export const TASKS_COLLECTION = "collab_tasks";

export const COLLAB_RULES = `rules_version = '2';
service cloud.firestore {
  match /databases/{database}/documents {
    match /collab_rooms/{msgId} {
      allow read: if request.auth != null;
      allow create: if request.auth != null
        && request.resource.data.authorKind == 'person'
        && request.resource.data.state in ['noted', 'pending']
        && request.resource.data.updatedBy == request.auth.uid
        && !('claimedBy' in request.resource.data)
        && !('claimedAt' in request.resource.data)
        && !('claimExpiresAt' in request.resource.data);
      allow update, delete: if false;
    }
    match /collab_tasks/{issueId} {
      allow read: if request.auth != null;
      allow create, update: if false;
      allow delete: if request.auth != null && resource.data.status == 'done';
    }
  }
}
`;

export interface SeedDoc {
  id: string;
  roomId: string;
  authorKind?: string;
  state?: string;
  text?: string;
  createdAt: Date;
  updatedAt?: Date;
  claimedBy?: string;
  claimExpiresAt?: Date;
}

export function parseHostPort(host: string): { hostname: string; port: number } {
  const idx = host.lastIndexOf(":");
  return {
    hostname: host.slice(0, idx),
    port: Number(host.slice(idx + 1)),
  };
}

export async function seedDocsBatch(
  env: Pick<RulesTestEnv, "projectId" | "firestoreHost">,
  docs: SeedDoc[],
): Promise<void> {
  const dbBase = `projects/${env.projectId}/databases/(default)/documents`;
  for (let i = 0; i < docs.length; i += 500) {
    const writes = docs.slice(i, i + 500).map((d) => {
      const fields: Record<string, unknown> = {
        roomId: { stringValue: d.roomId },
        authorKind: { stringValue: d.authorKind ?? "person" },
        state: { stringValue: d.state ?? "done" },
        text: { stringValue: d.text ?? `msg ${d.id}` },
        createdAt: { timestampValue: d.createdAt.toISOString() },
        updatedAt: { timestampValue: (d.updatedAt ?? d.createdAt).toISOString() },
      };
      if (d.claimedBy !== undefined) fields.claimedBy = { stringValue: d.claimedBy };
      if (d.claimExpiresAt !== undefined) {
        fields.claimExpiresAt = { timestampValue: d.claimExpiresAt.toISOString() };
      }
      return {
        update: {
          name: `${dbBase}/${COLLECTION}/${d.id}`,
          fields,
        },
      };
    });
    const res = await fetch(`http://${env.firestoreHost}/v1/${dbBase}:commit`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Authorization: "Bearer owner",
      },
      body: JSON.stringify({ writes }),
    });
    if (!res.ok) {
      throw new Error(`Batch seed failed: HTTP ${res.status} ${await res.text()}`);
    }
  }
}

export async function waitForSignalValue<T>(
  sig: StoreSignal<T>,
  pred: (value: T) => boolean,
  label: string,
  timeoutMs = 5_000,
): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const cur = sig.get();
    if (cur.status === "ready" && pred(cur.value)) {
      return cur.value;
    }
    if (cur.status === "error") {
      throw cur.error;
    }
    await new Promise((r) => setTimeout(r, 20));
  }
  throw new Error(`Timed out waiting for signal: ${label} (last: ${JSON.stringify(sig.get())})`);
}

/** A collab message as a prune judges it: its id, its room, and when it was made (none sorts as newest). */
export interface PruneSeed {
  id: string;
  roomId?: string;
  createdAt?: Date;
}

/**
 * What pruneRooms deletes, judged from the whole list: the oldest past each room's limit, then, over the total, the
 * oldest down to 90% of it. This is the one statement of the rule in the tests: a test of pruning compares with it,
 * and writes none of its numbers out (crux#604, crux#618).
 */
export function expectedPrunes(docs: PruneSeed[], maxPerRoom: number, maxTotal: number): string[] {
  const at = (d: PruneSeed) => d.createdAt?.getTime() ?? Number.MAX_SAFE_INTEGER;
  const oldest = (a: PruneSeed, b: PruneSeed) => at(a) - at(b) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
  const rooms = new Map<string, PruneSeed[]>();
  for (const d of docs) rooms.set(d.roomId ?? "", [...(rooms.get(d.roomId ?? "") ?? []), d]);
  const deleted: PruneSeed[] = [];
  const remaining: PruneSeed[] = [];
  for (const list of rooms.values()) {
    list.sort(oldest);
    const excess = Math.max(0, list.length - maxPerRoom);
    deleted.push(...list.slice(0, excess));
    remaining.push(...list.slice(excess));
  }
  remaining.sort(oldest);
  // Over the cap, the total is trimmed to 90% of it (crux#604).
  if (remaining.length > maxTotal) deleted.push(...remaining.slice(0, remaining.length - Math.floor(maxTotal * 0.9)));
  return deleted.map((d) => d.id).sort();
}
