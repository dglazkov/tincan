// The pages of examples/releases_page.rs, served for a test in Chrome: `cargo run -p releases --example releases_page`,
// on a port of its own.

import { spawn } from "node:child_process";
import { join } from "node:path";
import { createInterface } from "node:readline";

/** What `cargo test -p releases` alone holds, so that a change to it runs no case in Chrome. */
export const CARGO_TESTS = ["src/tests.rs", "tests/example.rs", "tests/history.rs", "tests/week", "examples/history.rs"];
/** What chooses and reports every case in Chrome, which their own tests hold: that they run at all, any one case shows. */
export const RUNS_BY = ["../chrome/touches.mts", "../chrome/report.mjs"];

/** Starts them: where they are, and what ends them. */
export async function pages(): Promise<{ base: string; end(): void }> {
  const server = spawn("cargo", ["run", "--locked", "-q", "-p", "releases", "--example", "releases_page"], {
    cwd: join(import.meta.dirname, ".."),
    env: { ...process.env, PORT: "0" },
    stdio: ["ignore", "pipe", "pipe"],
    detached: true,
  });
  // What the server says of itself, less each request, which it prints as Cloud Run logs it.
  createInterface({ input: server.stderr }).on("line", (line) => line.startsWith('{"httpRequest"') || console.error(line));
  const end = () => {
    try { process.kill(-server.pid!, "SIGKILL"); } catch {}
  };
  const base = await new Promise<string>((resolve, reject) => {
    server.on("exit", (code) => reject(new Error(`the pages' server ended, ${code}`)));
    createInterface({ input: server.stdout }).on("line", (line) => {
      const at = line.match(/^listening on (http:\/\/\S+)/);
      if (at) resolve(at[1].replace("0.0.0.0", "127.0.0.1"));
    });
  });
  return { base, end };
}
