// arch: none — emulator-free tests of where collab-cli sends a caller's own bearer token (crux#632): never in clear text
// off this machine, and to the emulator a leftover FIRESTORE_EMULATOR_HOST names only with one line on standard error.
// Its cases run in order in one process: the warning is said once for each process, so the case that wants silence
// runs before the one that wants the line.

import assert from "node:assert/strict";
import { createServer, type IncomingHttpHeaders } from "node:http";
import type { AddressInfo } from "node:net";
import { after, before, describe, it } from "node:test";
import { CollabCliError } from "./collab-cli.mjs";

/** The two internals of collab-cli-firestore.mjs these cases call; that module has no declarations of its own. */
interface Endpoint {
  origin: string;
}
interface Internals {
  resolveEndpoint(options: Record<string, unknown>): Endpoint;
  firestoreGetDoc(endpoint: Endpoint, docPath: string): Promise<unknown>;
}
const internalsPath: string = "./collab-cli-firestore.mjs";
const { resolveEndpoint, firestoreGetDoc } = (await import(internalsPath)) as Internals;

const PROJECT_ID = "real-project";
const TOKEN = "ya29.PROBE-REAL-OAUTH-TOKEN";

interface Seen {
  url: string;
  headers: IncomingHttpHeaders;
}

const seen: Seen[] = [];
const server = createServer((req, res) => {
  seen.push({ url: req.url ?? "", headers: req.headers });
  res.writeHead(404, { "content-type": "application/json" });
  res.end("{}");
});
let host = "";

/** Runs `body` with standard error's writes caught, and gives back what was written. */
async function catchingStderr(body: () => Promise<void>): Promise<string> {
  const written: string[] = [];
  const write = process.stderr.write;
  process.stderr.write = ((chunk: string | Uint8Array) => {
    written.push(typeof chunk === "string" ? chunk : Buffer.from(chunk).toString("utf8"));
    return true;
  }) as typeof process.stderr.write;
  try {
    await body();
  } finally {
    process.stderr.write = write;
  }
  return written.join("");
}

/** Runs `body` with FIRESTORE_EMULATOR_HOST set to `value`, and puts back what it was. */
async function withVariable(value: string, body: () => Promise<void>): Promise<void> {
  const was = process.env.FIRESTORE_EMULATOR_HOST;
  process.env.FIRESTORE_EMULATOR_HOST = value;
  try {
    await body();
  } finally {
    if (was === undefined) delete process.env.FIRESTORE_EMULATOR_HOST;
    else process.env.FIRESTORE_EMULATOR_HOST = was;
  }
}

describe("a caller's bearer token and the emulator origin (crux#632)", () => {
  before(async () => {
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    host = `127.0.0.1:${(server.address() as AddressInfo).port}`;
  });
  after(async () => {
    await new Promise<void>((resolve) => server.close(() => resolve()));
  });

  it("refuses a token for a plain-HTTP host off this machine, naming the origin and not the token", () => {
    for (const options of [
      { projectId: PROJECT_ID, token: TOKEN, host: "10.0.0.5:8080" },
      { projectId: PROJECT_ID, token: TOKEN, host: "http://user:secret@10.0.0.5:8080" },
      { projectId: PROJECT_ID, getToken: async () => TOKEN, baseUrl: "http://10.0.0.5:8080/" },
    ]) {
      assert.throws(
        () => resolveEndpoint(options),
        (err: unknown) => {
          assert.ok(err instanceof CollabCliError, `a CollabCliError, not ${String(err)}`);
          assert.match(err.message, /http:\/\/10\.0\.0\.5:8080/);
          assert.ok(!err.message.includes(TOKEN), `the token is in: ${err.message}`);
          assert.ok(!err.message.includes("secret"), `the URL's password is in: ${err.message}`);
          return true;
        },
      );
    }
  });

  it("refuses a token for a plain-HTTP host off this machine that FIRESTORE_EMULATOR_HOST names", async () => {
    await withVariable("10.0.0.5:8080", async () => {
      assert.throws(() => resolveEndpoint({ projectId: PROJECT_ID, token: TOKEN }), /http:\/\/10\.0\.0\.5:8080/);
    });
  });

  it("lets loopback hosts, HTTPS, and the emulator's own owner token go", () => {
    for (const given of ["127.0.0.1:8080", "localhost:8080", "[::1]:8080", "http://LOCALHOST:8080", "https://10.0.0.5"]) {
      assert.doesNotThrow(() => resolveEndpoint({ projectId: PROJECT_ID, token: TOKEN, host: given }), given);
    }
    assert.doesNotThrow(() => resolveEndpoint({ projectId: PROJECT_ID, host: "10.0.0.5:8080" }));
    assert.equal(resolveEndpoint({ projectId: PROJECT_ID, token: TOKEN, host: "" }).origin, "https://firestore.googleapis.com");
  });

  it("sends a token given with a loopback host to it, and writes nothing to standard error", async () => {
    seen.length = 0;
    const stderr = await catchingStderr(async () => {
      // The variable names another host: an explicit host wins, and says nothing.
      await withVariable("127.0.0.1:1", async () => {
        const endpoint = resolveEndpoint({ projectId: PROJECT_ID, token: TOKEN, host });
        assert.equal(await firestoreGetDoc(endpoint, "handoffs/h1"), undefined);
      });
    });
    assert.equal(seen.length, 1);
    assert.equal(seen[0].headers.authorization, `Bearer ${TOKEN}`);
    assert.equal(stderr, "");
  });

  it("sends a token to the loopback emulator FIRESTORE_EMULATOR_HOST names, saying so once on standard error", async () => {
    seen.length = 0;
    const stderr = await catchingStderr(async () => {
      await withVariable(host, async () => {
        for (let i = 0; i < 2; i++) {
          const endpoint = resolveEndpoint({ projectId: PROJECT_ID, token: TOKEN });
          assert.equal(endpoint.origin, `http://${host}`);
          assert.equal(await firestoreGetDoc(endpoint, "handoffs/h1"), undefined);
        }
      });
    });
    assert.equal(seen.length, 2);
    assert.equal(seen[0].url, `/v1/projects/${PROJECT_ID}/databases/(default)/documents/handoffs/h1`);
    const lines = stderr.split("\n").filter(Boolean);
    assert.equal(lines.length, 1, `standard error: ${JSON.stringify(stderr)}`);
    assert.ok(lines[0].includes(`http://${host}`), lines[0]);
    assert.ok(lines[0].includes("FIRESTORE_EMULATOR_HOST"), lines[0]);
    assert.ok(!stderr.includes(TOKEN), `the token is in: ${stderr}`);
  });
});
