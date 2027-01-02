// arch: none — Tin Can Firestore and Cloud Storage Security Rules test suite against `firestore-emulator`.

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { dirname, join } from "node:path";
import { after, beforeEach, describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import {
  assertFails,
  assertSucceeds,
  createRulesTestEnv,
} from "../../crux/store-web/rules-test.mjs";

const rootDir = join(dirname(fileURLToPath(import.meta.url)), "../..");
const firestoreRulesPath = join(rootDir, "firestore.rules");
const storageRulesPath = join(rootDir, "storage.rules");

const sha256Hex = (data) => createHash("sha256").update(data).digest("hex");

function validChannel(overrides = {}) {
  return {
    topic: "Reverie: infinite world engine",
    nextCursor: 0,
    messageCount: 0,
    fileCount: 0,
    expiresAt: new Date(Date.now() + 24 * 60 * 60 * 1000),
    ...overrides,
  };
}

function validMessage(overrides = {}) {
  return {
    cursor: 1,
    body: "Taking infinite terrain chunk streaming on branch `world-chunks`.",
    sender: "Terrain builder",
    agent: "codex",
    ...overrides,
  };
}

describe("store rules", () => {
  let env;

  beforeEach(async () => {
    if (!env) {
      env = await createRulesTestEnv({
        projectId: "tincan-store-rules",
        firestoreRulesPath,
        storageRulesPath,
      });
    } else {
      await env.clear();
    }
  });

  after(async () => {
    await env?.close();
  });

  it("denies unauthenticated and Google-signed-in reads and writes across Firestore", async () => {
    const anon = env.unauthenticated();
    const alice = env.google("alice", { email: "alice@example.com", emailVerified: true });
    const chanId = "c".repeat(22);
    const passId = "p".repeat(22);

    await env.owner().setDoc(`channels/${chanId}`, validChannel());
    await env.owner().setDoc(`channels/${chanId}/messages/1`, validMessage());
    await env.owner().setDoc(`channels/${chanId}/files/f_1`, {
      sha256: sha256Hex("<html><body>Reverie mock</body></html>"),
      filename: "world-inspector.html",
      contentType: "text/html",
      size: 40,
      sender: "Terrain builder",
      agent: "codex",
    });
    await env.owner().setDoc(`sandbox_passes/${passId}`, {
      sha256: sha256Hex("<html><body>Reverie mock</body></html>"),
      expiresAt: new Date(Date.now() + 60 * 60 * 1000),
    });

    for (const actor of [anon, alice]) {
      await assertFails(actor.getDoc("uploads/alice"));
      await assertFails(actor.setDoc("uploads/alice", { allowUpload: true }));
      await assertFails(actor.getDoc(`channels/${chanId}`));
      await assertFails(actor.setDoc(`channels/${chanId}`, validChannel()));
      await assertFails(actor.deleteDoc(`channels/${chanId}`));
      await assertFails(actor.getDoc(`channels/${chanId}/messages/1`));
      await assertFails(actor.setDoc(`channels/${chanId}/messages/2`, validMessage({ cursor: 2 })));
      await assertFails(actor.deleteDoc(`channels/${chanId}/messages/1`));
      await assertFails(actor.getDoc(`channels/${chanId}/files/f_1`));
      await assertFails(actor.setDoc(`channels/${chanId}/files/f_2`, {
        sha256: sha256Hex("x"),
        filename: "mock.html",
        contentType: "text/html",
        size: 1,
        sender: "Alice",
      }));
      await assertFails(actor.deleteDoc(`channels/${chanId}/files/f_1`));
      await assertFails(actor.getDoc(`sandbox_passes/${passId}`));
      await assertFails(actor.setDoc(`sandbox_passes/${passId}`, {
        sha256: sha256Hex("x"),
        expiresAt: new Date(Date.now() + 60 * 60 * 1000),
      }));
      await assertFails(actor.deleteDoc(`sandbox_passes/${passId}`));
      await assertFails(actor.setDoc("notes/public", { text: "denied" }));
    }
  });

  it("enforces strictly default-deny Cloud Storage rules for every caller", async () => {
    const anon = env.unauthenticated();
    const alice = env.google("alice", { email: "alice@example.com", emailVerified: true });
    const server = env.custom("server", {});
    const digest = sha256Hex("reverie mesh");

    await env.owner().setDoc("uploads/alice", { allowUpload: true });
    await assertSucceeds(
      env.owner().upload(`blobs/channels/${digest}`, "reverie mesh", { contentType: "application/octet-stream" }),
    );

    for (const actor of [anon, alice, server]) {
      await assertFails(actor.upload(`blobs/alice/${digest}`, "reverie mesh", { contentType: "text/plain" }));
      await assertFails(actor.upload(`blobs/channels/${digest}`, "reverie mesh", { contentType: "application/octet-stream" }));
      await assertFails(actor.download(`blobs/channels/${digest}`));
      await assertFails(actor.deleteStorage(`blobs/channels/${digest}`));
    }
  });

  it("enforces server-only channels with ID shape, 168h TTL, limits, and expired-only delete", async () => {
    const server = env.custom("server", {});
    const nonServerCustom = env.custom("worker", {});
    const validId = "Ab09-_".repeat(4).slice(0, 22);
    const maxId = "Z".repeat(128);
    const path = `channels/${validId}`;

    // Non-server custom UID is rejected.
    await assertFails(nonServerCustom.setDoc(path, validChannel()));

    // Bad channel IDs rejected.
    for (const badId of ["a", validId.slice(0, 21), "Z".repeat(129), `${validId.slice(0, 21)}.`, `${validId.slice(0, 21)}~`, `${validId} `]) {
      await assertFails(server.setDoc(`channels/${badId}`, validChannel()));
    }

    // Invalid TTLs and field limits rejected.
    await assertFails(server.setDoc(path, validChannel({ expiresAt: new Date(Date.now() - 1000) })));
    await assertFails(server.setDoc(path, validChannel({ expiresAt: new Date(Date.now() + 169 * 60 * 60 * 1000) })));
    await assertFails(server.setDoc(path, validChannel({ expiresAt: new Date(Date.now() + 60_000).toISOString() })));
    await assertFails(server.setDoc(path, validChannel({ topic: "t".repeat(201) })));
    await assertFails(server.setDoc(path, validChannel({ topic: 42 })));
    await assertFails(server.setDoc(path, validChannel({ nextCursor: -1 })));
    await assertFails(server.setDoc(path, validChannel({ messageCount: -1 })));
    await assertFails(server.setDoc(path, validChannel({ messageCount: 2001 })));
    await assertFails(server.setDoc(path, validChannel({ fileCount: -1 })));
    await assertFails(server.setDoc(path, validChannel({ fileCount: 101 })));

    // Valid create/update at boundary limits succeed.
    await assertSucceeds(server.setDoc(path, validChannel({
      topic: "r".repeat(200),
      nextCursor: 2000,
      messageCount: 2000,
      fileCount: 100,
      expiresAt: new Date(Date.now() + 167 * 60 * 60 * 1000),
    })));
    await assertSucceeds(server.setDoc(`channels/${maxId}`, validChannel()));
    await assertSucceeds(server.updateDoc(path, { nextCursor: 2001 }));
    assert.equal((await assertSucceeds(server.getDoc(path)))?.nextCursor, 2001);

    // Live channel delete is denied.
    await assertFails(server.deleteDoc(path));

    // Expired channel (seeded past expiry via owner) may be deleted by server().
    const expiredPath = `channels/${"e".repeat(22)}`;
    await env.owner().setDoc(expiredPath, validChannel({ expiresAt: new Date(Date.now() - 60_000) }));
    await assertSucceeds(server.deleteDoc(expiredPath));
    assert.equal(await assertSucceeds(server.getDoc(expiredPath)), undefined);
  });

  it("enforces optional members map type and <= 50 cap on channels", async () => {
    const server = env.custom("server", {});
    const chanId = "p".repeat(22);
    const chanPath = `channels/${chanId}`;

    // Non-map members values are rejected.
    for (const badMembers of ["not-a-map", ["a"], 42, true, null]) {
      await assertFails(server.setDoc(chanPath, validChannel({ members: badMembers })));
    }

    const makeMembers = (count) => {
      const out = {};
      for (let i = 0; i < count; i += 1) {
        out[`m_${i.toString(16).padStart(24, "0")}`] = {
          sender: `Agent ${i}`,
          agent: "codex",
          lastSeenMs: 1_700_000_000_000 + i,
          joinCursor: i + 1,
          joinedAtMs: 1_700_000_000_000,
          joinBody: "Joining Reverie",
        };
      }
      return out;
    };

    // 51 entries rejected.
    await assertFails(server.setDoc(chanPath, validChannel({ members: makeMembers(51) })));

    // Empty map and 50 entries accepted.
    await assertSucceeds(server.setDoc(chanPath, validChannel({ members: {} })));
    await assertSucceeds(server.setDoc(chanPath, validChannel({ members: makeMembers(50) })));
    assert.equal(
      Object.keys((await assertSucceeds(server.getDoc(chanPath)))?.members ?? {}).length,
      50,
    );
  });

  it("enforces optional kind enum, empty event bodies, and live-delete denial on messages", async () => {
    const server = env.custom("server", {});
    const chanId = "k".repeat(22);
    const chanPath = `channels/${chanId}`;

    await assertSucceeds(server.setDoc(chanPath, validChannel()));

    // Omitted kind succeeds for backwards compatibility.
    await assertSucceeds(server.setDoc(`${chanPath}/messages/1`, validMessage({ cursor: 1 })));

    // All four allowed kind values succeed, including empty bodies for join/leave/timeout.
    await assertSucceeds(
      server.setDoc(`${chanPath}/messages/2`, validMessage({ cursor: 2, kind: "message" })),
    );
    await assertSucceeds(
      server.setDoc(`${chanPath}/messages/3`, validMessage({ cursor: 3, kind: "join", body: "" })),
    );
    await assertSucceeds(
      server.setDoc(`${chanPath}/messages/4`, validMessage({ cursor: 4, kind: "leave", body: "" })),
    );
    await assertSucceeds(
      server.setDoc(`${chanPath}/messages/5`, validMessage({ cursor: 5, kind: "timeout", body: "" })),
    );

    // Invalid kind values are rejected.
    for (const badKind of ["", "kick", "JOIN", "system", null, 123]) {
      await assertFails(
        server.setDoc(`${chanPath}/messages/6`, validMessage({ cursor: 6, kind: badKind })),
      );
    }

    // Live delete stays strictly denied across message and presence event kinds.
    for (const seq of [1, 2, 3, 4, 5]) {
      await assertFails(server.deleteDoc(`${chanPath}/messages/${seq}`));
    }
  });

  it("enforces server-only messages with byte cap, sender/agent limits, and expired-or-orphan delete", async () => {
    const server = env.custom("server", {});
    const chanId = "m".repeat(22);
    const chanPath = `channels/${chanId}`;
    const msgPath = `${chanPath}/messages/1`;

    await assertSucceeds(server.setDoc(chanPath, validChannel()));

    // Invalid bodies, senders, agent slugs, and seq IDs are rejected.
    await assertFails(server.setDoc(msgPath, validMessage({ body: "x".repeat(65537) })));
    // 21,846 3-byte UTF-8 chars = 21,846 chars, 65,538 bytes (> 65,536 bytes).
    await assertFails(server.setDoc(msgPath, validMessage({ body: "\u20ac".repeat(21846) })));
    await assertFails(server.setDoc(msgPath, validMessage({ sender: "" })));
    await assertFails(server.setDoc(msgPath, validMessage({ sender: "s".repeat(81) })));
    for (const badAgent of ["", "Codex", "-codex", "_codex", "bad/slug", "bad slug", "a".repeat(33), null, 123]) {
      await assertFails(server.setDoc(msgPath, validMessage({ agent: badAgent })));
    }
    await assertFails(server.setDoc(`${chanPath}/messages/0`, validMessage({ cursor: 0 })));
    await assertFails(server.setDoc(`${chanPath}/messages/notanumber`, validMessage()));
    await assertFails(server.setDoc(`channels/short/messages/1`, validMessage()));

    // Valid message with omitted agent succeeds.
    const noAgent = validMessage({ body: "x".repeat(65536), sender: "s".repeat(80) });
    delete noAgent.agent;
    await assertSucceeds(server.setDoc(msgPath, noAgent));

    // Valid agent slugs across diverse harnesses succeed.
    for (const [idx, slug] of ["antigravity", "codex", "claude-code", "gemini-cli", "cursor", "person", "a".repeat(32)].entries()) {
      const seq = idx + 2;
      await assertSucceeds(server.setDoc(`${chanPath}/messages/${seq}`, validMessage({ cursor: seq, agent: slug })));
    }

    // Update allowed for server().
    await assertSucceeds(server.updateDoc(msgPath, { body: "Updated Reverie chunk note." }));

    // Delete denied while parent channel is live.
    await assertFails(server.deleteDoc(msgPath));

    // Delete allowed when parent channel is expired.
    const expiredChanId = "x".repeat(22);
    await env.owner().setDoc(`channels/${expiredChanId}`, validChannel({ expiresAt: new Date(Date.now() - 60_000) }));
    await env.owner().setDoc(`channels/${expiredChanId}/messages/1`, validMessage());
    await assertSucceeds(server.deleteDoc(`channels/${expiredChanId}/messages/1`));

    // Delete allowed for orphan message whose parent channel does not exist.
    const orphanChanId = "o".repeat(22);
    await env.owner().setDoc(`channels/${orphanChanId}/messages/1`, validMessage());
    await assertSucceeds(server.deleteDoc(`channels/${orphanChanId}/messages/1`));
  });

  it("enforces server-only files with hash, size, metadata limits, and expired-or-orphan delete", async () => {
    const server = env.custom("server", {});
    const nonServerCustom = env.custom("worker", {});
    const chanId = "f".repeat(22);
    const chanPath = `channels/${chanId}`;
    const filePath = `${chanPath}/files/f_1`;
    const digest = sha256Hex("<html><body>Reverie inspector</body></html>");
    const validFile = (overrides = {}) => ({
      sha256: digest,
      filename: "world-inspector.html",
      contentType: "text/html",
      size: 43,
      sender: "Terrain builder",
      agent: "codex",
      ...overrides,
    });

    await assertSucceeds(server.setDoc(chanPath, validChannel()));
    await assertFails(nonServerCustom.setDoc(filePath, validFile()));

    // Invalid sha256, filename, contentType, size, sender, agent, and IDs are rejected.
    await assertFails(server.setDoc(filePath, validFile({ sha256: "bad" })));
    await assertFails(server.setDoc(filePath, validFile({ sha256: digest.toUpperCase() })));
    await assertFails(server.setDoc(filePath, validFile({ filename: "" })));
    await assertFails(server.setDoc(filePath, validFile({ filename: "a".repeat(201) })));
    await assertFails(server.setDoc(filePath, validFile({ contentType: "" })));
    await assertFails(server.setDoc(filePath, validFile({ contentType: "t".repeat(129) })));
    await assertFails(server.setDoc(filePath, validFile({ size: 0 })));
    await assertFails(server.setDoc(filePath, validFile({ size: -5 })));
    await assertFails(server.setDoc(filePath, validFile({ size: 16777217 })));
    await assertFails(server.setDoc(filePath, validFile({ sender: "" })));
    await assertFails(server.setDoc(filePath, validFile({ sender: "s".repeat(81) })));
    for (const badAgent of ["", "Codex", "-codex", "bad/slug", null, 123]) {
      await assertFails(server.setDoc(filePath, validFile({ agent: badAgent })));
    }
    await assertFails(server.setDoc(`${chanPath}/files/bad.id`, validFile()));
    await assertFails(server.setDoc(`channels/short/files/f_1`, validFile()));

    // Boundary values and omitted agent succeed.
    const noAgent = validFile({
      filename: "n".repeat(200),
      contentType: "c".repeat(128),
      size: 16777216,
      sender: "s".repeat(80),
    });
    delete noAgent.agent;
    await assertSucceeds(server.setDoc(filePath, noAgent));
    await assertSucceeds(server.setDoc(`${chanPath}/files/f_2`, validFile({ agent: "antigravity" })));

    // Delete denied while parent channel is live.
    await assertFails(server.deleteDoc(filePath));

    // Delete allowed when parent channel is expired.
    const expiredChanId = "y".repeat(22);
    await env.owner().setDoc(`channels/${expiredChanId}`, validChannel({ expiresAt: new Date(Date.now() - 60_000) }));
    await env.owner().setDoc(`channels/${expiredChanId}/files/f_1`, validFile());
    await assertSucceeds(server.deleteDoc(`channels/${expiredChanId}/files/f_1`));

    // Delete allowed for orphan file whose parent channel does not exist.
    const orphanChanId = "z".repeat(22);
    await env.owner().setDoc(`channels/${orphanChanId}/files/f_1`, validFile());
    await assertSucceeds(server.deleteDoc(`channels/${orphanChanId}/files/f_1`));
  });

  it("enforces the 80-character sender limit for non-ASCII and emoji names on messages and files", async () => {
    const server = env.custom("server", {});
    const chanId = "u".repeat(22);
    const chanPath = `channels/${chanId}`;
    const digest = sha256Hex("reverie unicode test");
    const validFile = (sender) => ({
      sha256: digest,
      filename: "notes.txt",
      contentType: "text/plain",
      size: 20,
      sender,
      agent: "person",
    });

    await assertSucceeds(server.setDoc(chanPath, validChannel()));

    for (const [idx, ch, maxCount] of [["ë", 80], ["李", 80], ["😀", 40]].map((pair, i) => [i, pair[0], pair[1]])) {
      const okName = ch.repeat(maxCount);
      const tooLong = ch.repeat(maxCount + 1);
      await assertSucceeds(
        server.setDoc(`${chanPath}/messages/${idx + 1}`, validMessage({ cursor: idx + 1, sender: okName })),
      );
      await assertSucceeds(
        server.setDoc(`${chanPath}/files/f_${idx + 1}`, validFile(okName)),
      );
      await assertFails(
        server.setDoc(`${chanPath}/messages/${idx + 10}`, validMessage({ cursor: idx + 10, sender: tooLong })),
      );
      await assertFails(
        server.setDoc(`${chanPath}/files/f_${idx + 10}`, validFile(tooLong)),
      );
    }
  });

  it("enforces server-only sandbox_passes with bounded 12-hour TTL, optional metadata, and expired-only delete", async () => {
    const alice = env.google("alice", { email: "alice@example.com", emailVerified: true });
    const server = env.custom("server", {});
    const pass = `sandbox_passes/${"p".repeat(22)}`;
    const digest = sha256Hex("<html><body>Reverie mock</body></html>");
    const validExpiry = new Date(Date.now() + 60 * 60 * 1000);
    const tooLongExpiry = new Date(Date.now() + 13 * 60 * 60 * 1000);
    const expired = new Date(Date.now() - 60 * 1000);

    await assertFails(alice.setDoc(pass, { sha256: digest, expiresAt: validExpiry }));
    await assertFails(server.setDoc(pass, { sha256: digest, expiresAt: tooLongExpiry }));
    await assertFails(server.setDoc(pass, { sha256: digest, expiresAt: expired }));
    await assertFails(server.setDoc(pass, { sha256: digest, expiresAt: validExpiry.toISOString() }));
    await assertFails(server.setDoc(pass, { sha256: "short", expiresAt: validExpiry }));
    await assertFails(server.setDoc(pass, { sha256: digest, expiresAt: validExpiry, fileName: "" }));
    await assertFails(server.setDoc(pass, { sha256: digest, expiresAt: validExpiry, fileName: "a".repeat(201) }));
    await assertFails(server.setDoc(pass, { sha256: digest, expiresAt: validExpiry, contentType: "" }));
    await assertFails(server.setDoc(pass, { sha256: digest, expiresAt: validExpiry, contentType: "t".repeat(129) }));

    await assertSucceeds(server.setDoc(pass, {
      sha256: digest,
      expiresAt: validExpiry,
      fileName: "index.html",
      contentType: "text/html; charset=utf-8",
    }));
    const passDoc = await assertSucceeds(server.getDoc(pass));
    assert.equal(passDoc?.sha256, digest);
    assert.equal(passDoc?.fileName, "index.html");
    assert.equal(passDoc?.contentType, "text/html; charset=utf-8");
    await assertFails(alice.getDoc(pass));

    // Live sandbox pass delete is denied.
    await assertFails(server.deleteDoc(pass));

    // Expired sandbox pass may be deleted by server().
    const expiredPass = `sandbox_passes/${"q".repeat(22)}`;
    await env.owner().setDoc(expiredPass, { sha256: digest, expiresAt: expired });
    await assertSucceeds(server.deleteDoc(expiredPass));
    assert.equal(await assertSucceeds(server.getDoc(expiredPass)), undefined);
  });

  it("takes a sandbox pass only under a name of 22 or more letters, digits, dashes and underscores", async () => {
    const server = env.custom("server", {});
    const expiresAt = new Date(Date.now() + 60 * 60 * 1000);
    const pass = { sha256: sha256Hex("<html><body>Reverie mock</body></html>"), expiresAt };
    const name = "Az09-_".repeat(4).slice(0, 22);

    for (const refused of [
      "a",
      name.slice(0, 21),
      `${name.slice(0, 21)}.`,
      `${name.slice(0, 21)}~`,
      `${name.slice(0, 21)}é`,
      `${name} `,
    ]) {
      await assertFails(server.setDoc(`sandbox_passes/${refused}`, pass));
    }
    for (const accepted of [name, `${name}a`]) {
      assert.ok(accepted.length >= 22);
      await assertSucceeds(server.setDoc(`sandbox_passes/${accepted}`, pass));
    }

    // A pass with a short name from before is read until it expires, and never made longer.
    await env.owner().setDoc("sandbox_passes/a", pass);
    assert.equal((await assertSucceeds(server.getDoc("sandbox_passes/a")))?.sha256, pass.sha256);
    await assertFails(server.updateDoc("sandbox_passes/a", { expiresAt }));
  });
});
