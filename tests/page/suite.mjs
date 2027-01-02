// The suite of the project's pages: starts `firestore-emulator` with the project's real rules,
// then runs the app server against it on an ephemeral port. Every other .mjs here is a group of parts.

import { spawn } from "node:child_process";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { createRulesTestEnv } from "../../crux/store-web/rules-test.mjs";

const rootDir = join(dirname(fileURLToPath(import.meta.url)), "../..");

async function serve() {
  const emu = await createRulesTestEnv({
    projectId: "tincan-page-test",
    firestoreRulesPath: join(rootDir, "firestore.rules"),
    storageRulesPath: join(rootDir, "storage.rules"),
  });
  const server = spawn("cargo", ["run", "-q", "-p", "app"], {
    env: {
      ...process.env,
      PORT: "0",
      FIRESTORE_EMULATOR_HOST: emu.host,
      FIREBASE_STORAGE_EMULATOR_HOST: emu.storageHost,
      GOOGLE_CLOUD_PROJECT: emu.projectId,
    },
    stdio: ["ignore", "pipe", "inherit"],
  });
  const cleanup = () => {
    server.kill();
    emu.close().catch(() => {});
  };
  process.once("exit", cleanup);
  try {
    for await (const line of createInterface({ input: server.stdout })) {
      const address = line.match(/^listening on http:\/\/\S*:(\d+)$/)?.[1];
      if (address) {
        return {
          base: `http://127.0.0.1:${address}/`,
          close: async () => {
            server.kill();
            await emu.close();
          },
        };
      }
    }
    throw new Error("the server ended without saying where it listens");
  } catch (err) {
    cleanup();
    throw err;
  }
}

// Every group starts the app server against firestore-emulator, so these build inputs apply to all of them.
const shared = [
  "Cargo.toml",
  "Cargo.lock",
  "firestore.rules",
  "storage.rules",
  "crux/store-web/rules-test.mjs",
  "crux/*/Cargo.toml",
  "crux/*/src/**",
  "!crux/*/src/tests/**",
  "!crux/*/src/tests.rs",
  "crux/*/nerd-*.js",
  "crux/blazer/blazer.js",
];

export default { chrome: { reader: true }, shared, serve, open: (page, base) => page.goto(base) };
