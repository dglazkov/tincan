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

describe("architecture decisions", () => {
  it("reports zero mismatches, zero undeclared files, and zero faults", () => {
    const map = readArch();
    assert.deepEqual(map.mismatches, []);
    assert.deepEqual(map.undeclared, []);
    assert.deepEqual(map.faults, []);
  });

  it("keeps channel, message, and sandbox-pass exclusively in server layer src/store.rs", () => {
    const map = readArch();
    const layersByName = new Map(map.layers.map((l) => [l.name, l]));

    assert.equal(layersByName.has("web"), false, "web layer must be removed");
    const serverLayer = layersByName.get("server");
    assert.ok(serverLayer, "server layer must exist");
    assert.equal(serverLayer.as, "server");
    assert.deepEqual(serverLayer.places, ["src/store.rs"]);

    const kindsByName = new Map(map.kinds.map((k) => [k.name, k]));
    assert.equal(kindsByName.has("upload-grant"), false, "upload-grant kind must be removed");

    for (const [kindName, expectedHome] of [
      ["channel", "channels/{channel}"],
      ["message", "channels/{channel}/messages/{seq}"],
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
  });

  it("has no starter web/store.ts or uploads/mod.rs and no crux/store import outside src/store.rs", () => {
    assert.equal(existsSync(join(rootDir, "web/store.ts")), false);
    assert.equal(existsSync(join(rootDir, "src/uploads/mod.rs")), false);

    const srcDir = join(rootDir, "src");
    for (const file of listRustFiles(srcDir)) {
      if (file === join(srcDir, "store.rs")) continue;
      const raw = readFileSync(file, "utf8");
      const codeOnly = raw
        .replace(/\/\*[\s\S]*?\*\//g, "")
        .replace(/\/\/[^\n]*/g, "");
      assert.equal(
        /((?<!crate)::store::|\buse\s+(::)?store::|\bFirestore\b|\bTokenSource\b|\bcrux\/store\b)/.test(codeOnly),
        false,
        `${file} must not reference crux/store directly`,
      );
    }
  });
});
