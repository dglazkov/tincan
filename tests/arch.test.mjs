// arch: none — verifies Tin Can's single-home store declarations via `nerd project arch --json`.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";

const rootDir = join(dirname(fileURLToPath(import.meta.url)), "..");

function readArch() {
  const out = execFileSync("nerd", ["project", "arch", "--json"], {
    cwd: rootDir,
    encoding: "utf8",
  });
  return JSON.parse(out);
}

function listRustFiles(dir) {
  const out = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...listRustFiles(full));
    } else if (entry.name.endsWith(".rs")) {
      out.push(full);
    }
  }
  return out;
}

function stripComments(raw) {
  return raw
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/\/\/[^\n]*/g, "");
}

describe("architecture decisions", () => {
  it("reports zero mismatches, zero undeclared files, and zero faults", () => {
    const map = readArch();
    assert.deepEqual(map.mismatches, []);
    assert.deepEqual(map.undeclared, []);
    assert.deepEqual(map.faults, []);
  });

  it("keeps channel, message, channel-file, and sandbox-pass in server layer and channel-blob in uploads layer", () => {
    const map = readArch();
    const layersByName = new Map(map.layers.map((l) => [l.name, l]));

    assert.equal(layersByName.has("web"), false, "web layer must be removed");
    const serverLayer = layersByName.get("server");
    assert.ok(serverLayer, "server layer must exist");
    assert.equal(serverLayer.as, "server");
    assert.deepEqual(serverLayer.places, ["src/store.rs"]);

    const uploadsLayer = layersByName.get("uploads");
    assert.ok(uploadsLayer, "uploads layer must exist");
    assert.equal(uploadsLayer.as, "owner");
    assert.deepEqual(uploadsLayer.places, ["src/uploads/mod.rs"]);

    const kindsByName = new Map(map.kinds.map((k) => [k.name, k]));
    assert.equal(kindsByName.has("upload-grant"), false, "upload-grant kind must be removed");

    for (const [kindName, expectedHome] of [
      ["channel", "channels/{channel}"],
      ["message", "channels/{channel}/messages/{seq}"],
      ["channel-file", "channels/{channel}/files/{file}"],
      ["sandbox-pass", "sandbox_passes/{pass}"],
    ]) {
      const kind = kindsByName.get(kindName);
      assert.ok(kind, `missing kind ${kindName}`);
      assert.deepEqual(kind.homes, [expectedHome]);
      assert.ok(kind.writers.length > 0, `${kindName} must declare writers`);
      assert.ok(kind.readers.length > 0, `${kindName} must declare readers`);
      for (const access of [...kind.writers, ...kind.readers]) {
        assert.equal(access.layer, "server", `${kindName} accessed by non-server layer ${access.layer}`);
        assert.equal(access.path, expectedHome, `${kindName} accessed at unexpected path ${access.path}`);
        assert.ok(access.at.startsWith("src/store.rs:"), `${kindName} accessed outside src/store.rs: ${access.at}`);
      }
    }

    const blobKind = kindsByName.get("channel-blob");
    assert.ok(blobKind, "missing kind channel-blob");
    assert.deepEqual(blobKind.homes, ["bucket:blobs/channels/{sha256}"]);
    assert.ok(blobKind.writers.length > 0, "channel-blob must declare writers");
    assert.ok(blobKind.readers.length > 0, "channel-blob must declare readers");
    for (const access of [...blobKind.writers, ...blobKind.readers]) {
      assert.equal(access.layer, "uploads", `channel-blob accessed by non-uploads layer ${access.layer}`);
      assert.equal(access.path, "bucket:blobs/channels/{sha256}", `channel-blob accessed at unexpected path ${access.path}`);
      assert.ok(access.at.startsWith("src/uploads/mod.rs:"), `channel-blob accessed outside src/uploads/mod.rs: ${access.at}`);
    }
  });

  it("has no starter web/store.ts and keeps crux/store isolated to src/store.rs and src/uploads/mod.rs", () => {
    assert.equal(existsSync(join(rootDir, "web/store.ts")), false);
    assert.equal(existsSync(join(rootDir, "src/uploads/mod.rs")), true);

    const srcDir = join(rootDir, "src");
    const storeFile = join(srcDir, "store.rs");
    const uploadsFile = join(srcDir, "uploads/mod.rs");

    for (const file of listRustFiles(srcDir)) {
      if (file === storeFile || file === uploadsFile) continue;
      const codeOnly = stripComments(readFileSync(file, "utf8"));
      assert.equal(
        /((?<!crate)::store::|\buse\s+(::)?store::|\bFirestore\b|\bStorage\b|\bTokenSource\b|\bsandbox_router\b|\bcrux\/store\b)/.test(codeOnly),
        false,
        `${file} must not reference crux/store directly`,
      );
    }

    const storeCode = stripComments(readFileSync(storeFile, "utf8"));
    assert.equal(
      /(upload_content_addressed|upload_blob|upload_object|\.download\(|prune_unreferenced|blobs\/channels)/.test(storeCode),
      false,
      "src/store.rs must not touch Storage blob operations directly",
    );

    const uploadsCode = stripComments(readFileSync(uploadsFile, "utf8"));
    assert.equal(
      /(\bFirestore\b|\bsandbox_router\b)/.test(uploadsCode),
      false,
      "src/uploads/mod.rs must not touch Firestore or sandbox_router",
    );
  });
});
