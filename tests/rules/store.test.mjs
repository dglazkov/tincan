// arch: none — starter Firestore and Cloud Storage Security Rules test suite against `firestore-emulator`.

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

describe("store rules", () => {
  let env;

  beforeEach(async () => {
    if (!env) {
      env = await createRulesTestEnv({
        projectId: "scaffold-store-rules",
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

  it("denies unauthenticated reads and writes across Firestore and Storage", async () => {
    const anon = env.unauthenticated();
    const digest = sha256Hex("hello");

    await assertFails(anon.getDoc("uploads/alice"));
    await assertFails(anon.setDoc("uploads/alice", { allowUpload: true }));
    await assertFails(anon.getDoc("sandbox_passes/pass-1"));
    await assertFails(anon.setDoc("notes/public", { text: "denied" }));
    await assertFails(anon.upload(`blobs/alice/${digest}`, "hello", { contentType: "text/plain" }));
    await assertFails(anon.download(`blobs/alice/${digest}`));
  });

  it("lets a verified user read only their own upload grant and blocks client writes", async () => {
    const alice = env.google("alice", { email: "alice@example.com", emailVerified: true });
    const bob = env.google("bob", { email: "bob@example.com", emailVerified: true });

    await env.owner().setDoc("uploads/alice", { allowUpload: true });

    const grant = await assertSucceeds(alice.getDoc("uploads/alice"));
    assert.equal(grant?.allowUpload, true);
    await assertFails(bob.getDoc("uploads/alice"));
    await assertFails(alice.setDoc("uploads/alice", { allowUpload: false }));
  });

  it("requires a Firestore upload grant for write-once SHA-256 Storage uploads under the user's own uid", async () => {
    const alice = env.google("alice", { email: "alice@example.com", emailVerified: true });
    const payload = "crux content-addressed payload";
    const digest = sha256Hex(payload);

    await assertFails(alice.upload(`blobs/alice/${digest}`, payload, { contentType: "text/plain" }));

    await env.owner().setDoc("uploads/alice", { allowUpload: true });
    await assertFails(alice.upload("blobs/alice/not-a-sha256", payload, { contentType: "text/plain" }));
    // No upload lies outside a uid: not the old `blobs/{sha256}`, nor a deeper path.
    await assertFails(alice.upload(`blobs/${digest}`, payload, { contentType: "text/plain" }));
    await assertFails(alice.upload(`blobs/alice/x/${digest}`, payload, { contentType: "text/plain" }));

    await assertSucceeds(alice.upload(`blobs/alice/${digest}`, payload, { contentType: "text/plain" }));
    await assertFails(alice.upload(`blobs/alice/${digest}`, "overwrite", { contentType: "text/plain" }));
    await assertFails(alice.download(`blobs/alice/${digest}`));
    await assertFails(alice.deleteStorage(`blobs/alice/${digest}`));
  });

  it("keeps each upload its uploader's: another granted user neither writes under it nor blocks it (crux#665)", async () => {
    const alice = env.google("alice", { email: "alice@example.com", emailVerified: true });
    const mallory = env.google("mallory", { email: "mallory@example.com", emailVerified: true });
    await env.owner().setDoc("uploads/alice", { allowUpload: true });
    await env.owner().setDoc("uploads/mallory", { allowUpload: true });
    const targetPayload = "authentic target bytes!";
    const targetDigest = sha256Hex(targetPayload);
    const poisonedPayload = "poisoned! target bytes!";
    assert.equal(poisonedPayload.length, targetPayload.length);

    // Mallory may write mismatched bytes at the hash, but only under Mallory's own uid.
    await assertFails(
      mallory.upload(`blobs/alice/${targetDigest}`, poisonedPayload, { contentType: "text/plain" }),
    );
    await assertSucceeds(
      mallory.upload(`blobs/mallory/${targetDigest}`, poisonedPayload, {
        contentType: "text/plain",
        metadata: { sha256: targetDigest },
      }),
    );

    // Alice's upload of the real bytes goes through all the same, and stays unreadable to clients.
    await assertSucceeds(
      alice.upload(`blobs/alice/${targetDigest}`, targetPayload, { contentType: "text/plain" }),
    );
    await assertFails(alice.download(`blobs/alice/${targetDigest}`));
    await assertFails(mallory.download(`blobs/alice/${targetDigest}`));
    await assertFails(mallory.deleteStorage(`blobs/alice/${targetDigest}`));
  });

  it("closes an upload's permanent link when the server removes its download tokens", async () => {
    const alice = env.google("alice", { email: "alice@example.com", emailVerified: true });
    const anon = env.unauthenticated();
    const path = `blobs/alice/${sha256Hex("private upload")}`;
    const otherPath = `blobs/alice/${sha256Hex("another upload")}`;
    await env.owner().setDoc("uploads/alice", { allowUpload: true });

    // Firebase answers each upload with a token whose link skips the rules and never expires.
    const uploaded = await assertSucceeds(
      alice.upload(path, "private upload", { contentType: "text/plain" }),
    );
    const other = await assertSucceeds(
      alice.upload(otherPath, "another upload", { contentType: "text/plain" }),
    );
    const token = uploaded.downloadTokens;
    assert.ok(token && other.downloadTokens);
    await assertFails(anon.download(path), { status: 403 });
    await assertSucceeds(anon.download(path, { token }));

    // As `record_upload` in `src/uploads/mod.rs` does, with the server's own account, before it records the upload.
    await assertFails(alice.removeDownloadTokens(path), { status: 403 });
    await assertSucceeds(env.owner().removeDownloadTokens(path));

    await assertFails(anon.download(path, { token }), { status: 403 });
    await assertFails(alice.download(path, { token }), { status: 403 });
    await assertSucceeds(anon.download(otherPath, { token: other.downloadTokens }));
  });

  it("enforces server-only sandbox_passes with bounded 12-hour TTL", async () => {
    const alice = env.google("alice", { email: "alice@example.com", emailVerified: true });
    const server = env.custom("server", {});
    const pass = `sandbox_passes/${"p".repeat(22)}`;
    const digest = sha256Hex("<html><body>hi</body></html>");
    const validExpiry = new Date(Date.now() + 60 * 60 * 1000);
    const tooLongExpiry = new Date(Date.now() + 13 * 60 * 60 * 1000);
    const expired = new Date(Date.now() - 60 * 1000);

    await assertFails(
      alice.setDoc(pass, { sha256: digest, expiresAt: validExpiry }),
    );
    await assertFails(
      server.setDoc(pass, { sha256: digest, expiresAt: tooLongExpiry }),
    );
    await assertFails(
      server.setDoc(pass, { sha256: digest, expiresAt: expired }),
    );
    await assertFails(
      server.setDoc(pass, { sha256: digest, expiresAt: validExpiry.toISOString() }),
    );
    await assertFails(
      server.setDoc(pass, { sha256: "short", expiresAt: validExpiry }),
    );

    await assertSucceeds(
      server.setDoc(pass, { sha256: digest, expiresAt: validExpiry }),
    );
    const passDoc = await assertSucceeds(server.getDoc(pass));
    assert.equal(passDoc?.sha256, digest);
    await assertFails(alice.getDoc(pass));
    await assertFails(server.deleteDoc(pass));
  });

  it("takes a sandbox pass only under a name of 22 or more letters, digits, dashes and underscores", async () => {
    const server = env.custom("server", {});
    const expiresAt = new Date(Date.now() + 60 * 60 * 1000);
    const pass = { sha256: sha256Hex("<html><body>hi</body></html>"), expiresAt };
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
