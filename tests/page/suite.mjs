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

// Every group starts the app server against firestore-emulator, loads the three shared HTML shells
// (values.css, app.css, blazer.js), and runs through the server's core modules and middleware.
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
  "src/main.rs",
  "src/channel.rs",
  "src/errors.rs",
  "src/guides.rs",
  "src/script.rs",
  "src/store.rs",
  "src/uploads/mod.rs",
  "design/values.css",
  "web/app.css",
];

// Fails before Chrome starts if any file below is unclaimed or not shared and over 75% of parts
// (17 of 23): web/channel.js is the single module loaded by all 17 /c/{id} parts (73.9%), and
// tests/page/channel.mjs holds 12 of 23 parts (52.2%); home, releases, usage, and missing channel
// stay off web/channel.js.
const granular = {
  files: [
    "Cargo.toml",
    "Cargo.lock",
    "src/**",
    "!src/tests/**",
    "design/values.css",
    "web/**",
    "products.json",
    "usage.json",
    "releases/**",
    "firestore.rules",
    "storage.rules",
    "tests/page/**",
    "tests/run.mjs",
    "crux/store-web/rules-test.mjs",
    "crux/*/Cargo.toml",
    "crux/*/src/**",
    "!crux/*/src/tests/**",
    "!crux/*/src/tests.rs",
    "crux/*/nerd-*.js",
    "crux/blazer/blazer.js",
  ],
  most: 0.75,
};

export default { chrome: { reader: true }, shared, granular, serve, open: (page, base) => page.goto(base) };
