#!/usr/bin/env node
// Repeatable local cost check for Tin Can's room cleanup (`sweep_once` / `list_live_blob_hashes`).
//
// Starts a fresh `firestore-emulator` with repo rules behind a local counting HTTP proxy, seeds
// 12 live rooms (11 empty, 1 with 1 file) directly as owner, starts a fresh `app` server, triggers
// the first cleanup with `GET /c/{id}/messages?after=0&wait=0`, waits for cleanup to complete,
// then performs a second `GET /c/{id}/messages?after=0&wait=0` check counted separately.
//
// Usage:
//   node probe/cleanup-cost.mjs --json      # nerd intuition JSON (uses probe/cleanup-cost.json baseline if present)
//   node probe/cleanup-cost.mjs --report    # detailed phase, read/write, and resource breakdown JSON
//   node probe/cleanup-cost.mjs --write-baseline   # writes probe/cleanup-cost.json (only if no baseline or strictly better)
//   node probe/cleanup-cost.mjs --help

import { spawn, execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import { fileURLToPath } from "node:url";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const BASELINE_PATH = path.join(ROOT, "probe", "cleanup-cost.json");
const PROJECT_ID = "tincan-cleanup-cost";
const BUCKET = `${PROJECT_ID}.appspot.com`;
const ROOM_COUNT = 12;
const FILE_PAYLOAD = "Reverie world chunk manifest for cleanup cost check.\n";
const FILE_SHA256 = createHash("sha256").update(FILE_PAYLOAD).digest("hex");
const FILE_ROOM_ID = "f".repeat(22);
const EMPTY_ROOM_IDS = Array.from({ length: ROOM_COUNT - 1 }, (_, i) =>
  `r${String(i).padStart(2, "0")}${"e".repeat(19)}`
);

function usage() {
  process.stdout.write(
    [
      "Usage: node probe/cleanup-cost.mjs [--json | --report | --write-baseline | --help]",
      "",
      "Measures a fresh local Tin Can server with 12 live rooms and 1 file in 1 room.",
      "Counts the first cleanup separately from a second message check.",
      "  --json            Print nerd intuition JSON to stdout (default).",
      "  --report          Print full breakdown (requests, reads, writes, CPU, memory, temp disk).",
      "  --write-baseline  Print --json and save probe/cleanup-cost.json only if better or missing.",
      "  --help            Show this help message.",
      "",
    ].join("\n")
  );
}

function parseArgs(argv) {
  let mode = "json";
  for (const arg of argv) {
    if (arg === "--help" || arg === "-h") {
      usage();
      process.exit(0);
    } else if (arg === "--json") {
      mode = "json";
    } else if (arg === "--report") {
      mode = "report";
    } else if (arg === "--write-baseline") {
      mode = "write-baseline";
    } else {
      process.stderr.write(`Unknown argument: ${arg}\n`);
      usage();
      process.exit(2);
    }
  }
  return mode;
}

function findEmulatorBin() {
  if (process.env.FIRESTORE_EMULATOR_BIN && fs.existsSync(process.env.FIRESTORE_EMULATOR_BIN)) {
    return process.env.FIRESTORE_EMULATOR_BIN;
  }
  try {
    const out = execFileSync("which", ["firestore-emulator"], { encoding: "utf8" }).trim();
    if (out) return out;
  } catch {
    // Fallback to ~/.local/bin below.
  }
  const local = path.join(os.homedir(), ".local", "bin", "firestore-emulator");
  if (fs.existsSync(local)) return local;
  throw new Error("firestore-emulator binary not found");
}

function getClkTck() {
  try {
    const val = Number(execFileSync("getconf", ["CLK_TCK"], { encoding: "utf8" }).trim());
    if (Number.isFinite(val) && val > 0) return val;
  } catch {
    // Linux default below.
  }
  return 100;
}

function ensureAppBinary(env) {
  execFileSync("cargo", ["build", "--bin", "app"], {
    cwd: ROOT,
    env,
    stdio: ["ignore", process.stderr, process.stderr],
  });
  const binPath = path.join(ROOT, "target", "debug", "app");
  if (!fs.existsSync(binPath)) {
    throw new Error(`Expected built binary at ${binPath}`);
  }
  return binPath;
}

function freePort() {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.listen(0, "127.0.0.1", () => {
      const addr = srv.address();
      srv.close((err) => (err ? reject(err) : resolve(addr.port)));
    });
    srv.on("error", reject);
  });
}

function dirSizeBytes(dir) {
  let total = 0;
  let entries;
  try {
    entries = fs.readdirSync(dir, { withFileTypes: true });
  } catch {
    return 0;
  }
  for (const entry of entries) {
    const full = path.join(dir, entry.name);
    try {
      const st = fs.lstatSync(full);
      if (st.isDirectory()) {
        total += dirSizeBytes(full);
      } else {
        total += st.size;
      }
    } catch {
      // File may disappear mid-walk.
    }
  }
  return total;
}

function readProcCpuTicks(pid) {
  try {
    const stat = fs.readFileSync(`/proc/${pid}/stat`, "utf8");
    const closeParen = stat.lastIndexOf(")");
    if (closeParen < 0) return null;
    const fields = stat.slice(closeParen + 2).trim().split(/\s+/);
    const utime = Number(fields[11]);
    const stime = Number(fields[12]);
    if (!Number.isFinite(utime) || !Number.isFinite(stime)) return null;
    return utime + stime;
  } catch {
    return null;
  }
}

function readProcVmHwmKb(pid) {
  try {
    const status = fs.readFileSync(`/proc/${pid}/status`, "utf8");
    const match = status.match(/^VmHWM:\s+(\d+)\s+kB$/m);
    if (match) return Number(match[1]);
    const rss = status.match(/^VmRSS:\s+(\d+)\s+kB$/m);
    return rss ? Number(rss[1]) : 0;
  } catch {
    return 0;
  }
}

function createSampler(pidsFn, tmpDir, clkTck) {
  let lastNs = process.hrtime.bigint();
  const lastTicks = new Map();
  let peakCores = 0;
  const maxRssKb = new Map();
  let peakTmpBytes = dirSizeBytes(tmpDir);

  function sample() {
    const nowNs = process.hrtime.bigint();
    const dtSec = Number(nowNs - lastNs) / 1e9;
    let deltaTicks = 0;
    let haveDelta = false;
    for (const [label, pid] of Object.entries(pidsFn())) {
      if (!pid) continue;
      const ticks = readProcCpuTicks(pid);
      if (ticks !== null) {
        if (lastTicks.has(label)) {
          deltaTicks += Math.max(0, ticks - lastTicks.get(label));
          haveDelta = true;
        }
        lastTicks.set(label, ticks);
      }
      const hwm = readProcVmHwmKb(pid);
      if (hwm > (maxRssKb.get(label) || 0)) {
        maxRssKb.set(label, hwm);
      }
    }
    if (haveDelta && dtSec >= 0.01) {
      const cores = deltaTicks / clkTck / dtSec;
      if (cores > peakCores) peakCores = cores;
      lastNs = nowNs;
    } else if (!haveDelta) {
      lastNs = nowNs;
    }
    const tmpBytes = dirSizeBytes(tmpDir);
    if (tmpBytes > peakTmpBytes) peakTmpBytes = tmpBytes;
  }

  sample();
  const timer = setInterval(sample, 20);
  timer.unref();
  return {
    sample,
    stop() {
      clearInterval(timer);
      sample();
      const totalCpuSec = Array.from(lastTicks.values()).reduce((a, b) => a + b, 0) / clkTck;
      const totalRssKb = Array.from(maxRssKb.values()).reduce((a, b) => a + b, 0);
      return {
        cpu_s: Number(totalCpuSec.toFixed(4)),
        peak_cores: Number(peakCores.toFixed(3)),
        peak_rss_mb: Number((totalRssKb / 1024).toFixed(2)),
        by_process_rss_mb: Object.fromEntries(
          Array.from(maxRssKb.entries()).map(([k, v]) => [k, Number((v / 1024).toFixed(2))])
        ),
        by_process_cpu_s: Object.fromEntries(
          Array.from(lastTicks.entries()).map(([k, v]) => [k, Number((v / clkTck).toFixed(4))])
        ),
        peak_tmp_bytes: peakTmpBytes,
        end_tmp_bytes: dirSizeBytes(tmpDir),
      };
    },
  };
}

function emptyCounts() {
  return {
    room_lists: 0,
    preview_lists: 0,
    file_lists: 0,
    other_lists: 0,
    total_lists: 0,
    db_gets: 0,
    db_queries: 0,
    docs_returned: 0,
    db_reads_billable: 0,
    db_writes: 0,
    storage_lists: 0,
    storage_deletes: 0,
    other_requests: 0,
    paths: [],
  };
}

function countFirestoreResponse(counts, method, pathname, reqBody, resStatus, resBuf) {
  const docPrefix = `/v1/projects/${PROJECT_ID}/databases/(default)/documents`;
  const isStorage = pathname.startsWith(`/storage/v1/b/${BUCKET}/o`);

  if (isStorage) {
    if (method === "GET") {
      counts.storage_lists += 1;
    } else if (method === "DELETE") {
      counts.storage_deletes += 1;
    } else {
      counts.other_requests += 1;
    }
    counts.paths.push(`${method} ${pathname} (${resStatus})`);
    return;
  }

  if (pathname === `${docPrefix}:commit` && method === "POST") {
    let writeCount = 1;
    try {
      const parsed = JSON.parse(reqBody.toString("utf8"));
      if (Array.isArray(parsed.writes)) writeCount = parsed.writes.length;
    } catch {
      // Keep default 1.
    }
    counts.db_writes += writeCount;
    counts.paths.push(`${method} :commit [${writeCount}] (${resStatus})`);
    return;
  }

  if (pathname.endsWith(":runQuery") && method === "POST") {
    let returned = 0;
    try {
      const parsed = JSON.parse(resBuf.toString("utf8"));
      if (Array.isArray(parsed)) {
        returned = parsed.filter((item) => item && item.document).length;
      }
    } catch {
      // Ignore parse error.
    }
    counts.db_queries += 1;
    counts.docs_returned += returned;
    counts.db_reads_billable += Math.max(1, returned);
    counts.paths.push(`${method} ${pathname.slice(docPrefix.length)} [${returned}] (${resStatus})`);
    return;
  }

  if (pathname.startsWith(`${docPrefix}/`)) {
    const rel = pathname.slice(docPrefix.length + 1);
    const segments = rel.split("/").filter(Boolean);
    if (method === "GET") {
      // Odd segment count is a collection list; even segment count is a document get.
      if (segments.length % 2 === 1) {
        let returned = 0;
        try {
          const parsed = JSON.parse(resBuf.toString("utf8"));
          if (Array.isArray(parsed.documents)) returned = parsed.documents.length;
        } catch {
          // Ignore parse error.
        }
        counts.total_lists += 1;
        counts.docs_returned += returned;
        counts.db_reads_billable += Math.max(1, returned);
        if (rel === "channels") {
          counts.room_lists += 1;
        } else if (rel === "sandbox_passes") {
          counts.preview_lists += 1;
        } else if (segments.length === 3 && segments[0] === "channels" && segments[2] === "files") {
          counts.file_lists += 1;
        } else {
          counts.other_lists += 1;
        }
        counts.paths.push(`LIST ${rel} [${returned}] (${resStatus})`);
      } else {
        counts.db_gets += 1;
        counts.docs_returned += resStatus === 200 ? 1 : 0;
        counts.db_reads_billable += 1;
        counts.paths.push(`GET ${rel} (${resStatus})`);
      }
      return;
    }
    if (method === "POST" || method === "PATCH" || method === "DELETE" || method === "PUT") {
      counts.db_writes += 1;
      counts.paths.push(`${method} ${rel} (${resStatus})`);
      return;
    }
  }

  counts.other_requests += 1;
  counts.paths.push(`${method} ${pathname} (${resStatus})`);
}

async function startCountingProxy(targetHost, targetPort) {
  let phase = "idle";
  let inFlight = 0;
  const phases = {
    idle: emptyCounts(),
    first_combined: emptyCounts(),
    second_check: emptyCounts(),
  };
  let onSweepStorageDone = null;

  const server = http.createServer((req, res) => {
    const reqChunks = [];
    const reqPhase = phase;
    inFlight += 1;
    req.on("data", (c) => reqChunks.push(c));
    req.on("end", () => {
      const reqBody = Buffer.concat(reqChunks);
      const urlObj = new URL(req.url, `http://${targetHost}:${targetPort}`);
      const proxyReq = http.request(
        {
          hostname: targetHost,
          port: targetPort,
          path: req.url,
          method: req.method,
          headers: req.headers,
        },
        (proxyRes) => {
          const resChunks = [];
          proxyRes.on("data", (c) => resChunks.push(c));
          proxyRes.on("end", () => {
            const resBody = Buffer.concat(resChunks);
            const bucket = phases[reqPhase] || phases.idle;
            countFirestoreResponse(
              bucket,
              req.method || "GET",
              urlObj.pathname,
              reqBody,
              proxyRes.statusCode || 0,
              resBody
            );
            const doneIsStorageList =
              reqPhase === "first_combined" &&
              req.method === "GET" &&
              urlObj.pathname.startsWith(`/storage/v1/b/${BUCKET}/o`);
            res.writeHead(proxyRes.statusCode || 502, proxyRes.headers);
            res.end(resBody, () => {
              inFlight -= 1;
              if (doneIsStorageList && onSweepStorageDone) {
                const cb = onSweepStorageDone;
                onSweepStorageDone = null;
                cb();
              }
            });
          });
        }
      );
      proxyReq.on("error", (err) => {
        inFlight -= 1;
        res.writeHead(502);
        res.end(String(err));
      });
      if (reqBody.length > 0) proxyReq.write(reqBody);
      proxyReq.end();
    });
  });

  await new Promise((resolve, reject) => {
    server.listen(0, "127.0.0.1", resolve);
    server.on("error", reject);
  });
  const port = server.address().port;

  return {
    host: `127.0.0.1:${port}`,
    setPhase(next) {
      phase = next;
    },
    phases,
    inFlight: () => inFlight,
    waitForSweepStorageList(timeoutMs = 15000) {
      if (phases.first_combined.storage_lists > 0 && inFlight === 0) {
        return Promise.resolve();
      }
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => {
          onSweepStorageDone = null;
          reject(new Error(`Timed out waiting for cleanup storage list after ${timeoutMs}ms`));
        }, timeoutMs);
        onSweepStorageDone = () => {
          clearTimeout(timer);
          resolve();
        };
      });
    },
    close() {
      return new Promise((resolve) => server.close(() => resolve()));
    },
  };
}

async function startEmulator(tmpDir) {
  const bin = findEmulatorBin();
  const child = spawn(
    bin,
    [
      "--host",
      "127.0.0.1",
      "--port",
      "0",
      "--rules",
      path.join(ROOT, "firestore.rules"),
      "--storage-rules",
      path.join(ROOT, "storage.rules"),
    ],
    {
      cwd: ROOT,
      env: { ...process.env, TMPDIR: tmpDir },
      stdio: ["ignore", "pipe", "pipe"],
    }
  );
  let stderr = "";
  child.stderr.on("data", (d) => {
    stderr += d.toString("utf8");
  });
  const endpoint = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`Emulator startup timeout: ${stderr}`)), 15000);
    const rl = readline.createInterface({ input: child.stdout });
    rl.on("line", (line) => {
      if (line.startsWith("API endpoint: http://")) {
        clearTimeout(timer);
        resolve(line.slice("API endpoint: http://".length).replace(/\/+$/, ""));
      }
    });
    child.on("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(`Emulator exited early (${code}): ${stderr}`));
    });
  });
  const [host, portStr] = endpoint.split(":");
  return { child, host, port: Number(portStr), endpoint };
}

async function ownerFetch(url, options = {}) {
  const res = await fetch(url, {
    ...options,
    headers: {
      Authorization: "Bearer owner",
      ...(options.headers || {}),
    },
  });
  if (!res.ok) {
    const text = await res.text();
    throw new Error(`Seed request failed (${res.status}) ${url}: ${text}`);
  }
  return res;
}

async function seedFixtures(endpoint) {
  const base = `http://${endpoint}`;
  const expiresAt = new Date(Date.now() + 7 * 24 * 3600 * 1000 - 60_000).toISOString();
  const createdAt = new Date().toISOString();
  const docsBase = `${base}/v1/projects/${PROJECT_ID}/databases/(default)/documents`;

  await ownerFetch(
    `${base}/upload/storage/v1/b/${BUCKET}/o?uploadType=media&name=${encodeURIComponent(
      `blobs/channels/${FILE_SHA256}`
    )}`,
    {
      method: "POST",
      headers: { "Content-Type": "text/plain; charset=utf-8" },
      body: FILE_PAYLOAD,
    }
  );

  for (const [i, id] of EMPTY_ROOM_IDS.entries()) {
    await ownerFetch(`${docsBase}/channels/${id}`, {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        fields: {
          topic: { stringValue: `Empty room ${i + 1}` },
          nextCursor: { integerValue: "0" },
          messageCount: { integerValue: "0" },
          fileCount: { integerValue: "0" },
          expiresAt: { timestampValue: expiresAt },
          createdAt: { timestampValue: createdAt },
        },
      }),
    });
  }

  await ownerFetch(`${docsBase}/channels/${FILE_ROOM_ID}`, {
    method: "PATCH",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      fields: {
        topic: { stringValue: "Reverie room with file" },
        nextCursor: { integerValue: "0" },
        messageCount: { integerValue: "0" },
        fileCount: { integerValue: "1" },
        expiresAt: { timestampValue: expiresAt },
        createdAt: { timestampValue: createdAt },
      },
    }),
  });

  await ownerFetch(`${docsBase}/channels/${FILE_ROOM_ID}/files/f_costcheck`, {
    method: "PATCH",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      fields: {
        sha256: { stringValue: FILE_SHA256 },
        filename: { stringValue: "chunk-manifest.txt" },
        contentType: { stringValue: "text/plain" },
        size: { integerValue: String(Buffer.byteLength(FILE_PAYLOAD, "utf8")) },
        sender: { stringValue: "Terrain builder" },
        agent: { stringValue: "codex" },
        createdAt: { timestampValue: createdAt },
      },
    }),
  });
}

async function waitForServer(port, child, getStderr, timeoutMs = 15000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (child.exitCode !== null) {
      throw new Error(`app exited early (${child.exitCode}): ${getStderr()}`);
    }
    try {
      const res = await fetch(`http://127.0.0.1:${port}/llms.txt`);
      if (res.ok) return;
    } catch {
      // Not listening yet.
    }
    await new Promise((r) => setTimeout(r, 25));
  }
  throw new Error(`app did not become ready within ${timeoutMs}ms: ${getStderr()}`);
}

function splitFirstCleanup(firstCombined) {
  // The triggering request itself is GET /c/{id}/messages?after=0&wait=0:
  // exactly 1 channel GET (`channels/{FILE_ROOM_ID}`) and 1 message runQuery.
  const cleanup = { ...emptyCounts() };
  cleanup.room_lists = firstCombined.room_lists;
  cleanup.preview_lists = firstCombined.preview_lists;
  cleanup.file_lists = firstCombined.file_lists;
  cleanup.other_lists = firstCombined.other_lists;
  cleanup.total_lists = firstCombined.total_lists;
  cleanup.db_gets = Math.max(0, firstCombined.db_gets - 1);
  cleanup.db_queries = Math.max(0, firstCombined.db_queries - 1);
  cleanup.docs_returned = Math.max(0, firstCombined.docs_returned - 1);
  cleanup.db_reads_billable = Math.max(0, firstCombined.db_reads_billable - 2);
  cleanup.db_writes = firstCombined.db_writes;
  cleanup.storage_lists = firstCombined.storage_lists;
  cleanup.storage_deletes = firstCombined.storage_deletes;
  cleanup.other_requests = firstCombined.other_requests;
  return cleanup;
}

function waitUntilIdle(inFlightFn, quietMs = 60, timeoutMs = 2000) {
  const start = Date.now();
  let quietSince = null;
  return new Promise((resolve) => {
    const tick = () => {
      if (Date.now() - start >= timeoutMs) return resolve();
      if (inFlightFn() === 0) {
        if (quietSince === null) quietSince = Date.now();
        if (Date.now() - quietSince >= quietMs) return resolve();
      } else {
        quietSince = null;
      }
      setTimeout(tick, 10);
    };
    tick();
  });
}

function loadExistingBaseline() {
  if (!fs.existsSync(BASELINE_PATH)) return null;
  return JSON.parse(fs.readFileSync(BASELINE_PATH, "utf8"));
}

function toIntuitionJson(cleanup, secondCheck, existingBaseline) {
  const measured = [
    { name: "file_lists", unit: "lists", value: cleanup.file_lists, ideal: 1 },
    { name: "list_requests", unit: "lists", value: cleanup.total_lists, ideal: 3 },
    { name: "room_lists", unit: "lists", value: cleanup.room_lists, ideal: 1 },
    { name: "preview_lists", unit: "lists", value: cleanup.preview_lists, ideal: 1 },
    { name: "cleanup_reads", unit: "reads", value: cleanup.db_reads_billable, ideal: 14 },
    { name: "cleanup_writes", unit: "writes", value: cleanup.db_writes, ideal: 0 },
    { name: "second_check_lists", unit: "lists", value: secondCheck.total_lists, ideal: 0 },
  ];
  const baseMap = new Map(
    (existingBaseline?.numbers || []).map((n) => [n.name, n.baseline])
  );
  return {
    main: "file_lists",
    numbers: measured.map((m) => ({
      name: m.name,
      unit: m.unit,
      value: m.value,
      spread: [m.value, m.value],
      better: "lower",
      baseline: baseMap.get(m.name) || { value: m.value, worst: m.value },
      ideal: m.ideal,
      noise: 0,
    })),
  };
}

function isBetterBaseline(candidate, existing) {
  if (!existing) return true;
  const oldMap = new Map((existing.numbers || []).map((n) => [n.name, n.baseline?.value]));
  let improved = false;
  for (const n of candidate.numbers) {
    if (!oldMap.has(n.name)) {
      improved = true;
      continue;
    }
    const oldVal = oldMap.get(n.name);
    if (n.value > oldVal) return false;
    if (n.value < oldVal) improved = true;
  }
  return improved;
}

async function stopChild(child) {
  if (!child || child.exitCode !== null) return;
  await new Promise((resolve) => {
    const timer = setTimeout(() => {
      try {
        child.kill("SIGKILL");
      } catch {
        // Already gone.
      }
      resolve();
    }, 3000);
    child.once("exit", () => {
      clearTimeout(timer);
      resolve();
    });
    try {
      child.kill("SIGTERM");
    } catch {
      clearTimeout(timer);
      resolve();
    }
  });
}

async function run() {
  const mode = parseArgs(process.argv.slice(2));
  const clkTck = getClkTck();
  const baseTmp = process.env.TMPDIR || os.tmpdir();
  const runTmp = fs.mkdtempSync(path.join(baseTmp, "tincan-cleanup-cost-"));
  let emu = null;
  let proxy = null;
  let appChild = null;
  let sampler = null;

  try {
    const appBin = ensureAppBinary(process.env);
    emu = await startEmulator(runTmp);
    await seedFixtures(emu.endpoint);
    proxy = await startCountingProxy(emu.host, emu.port);
    const appPort = await freePort();

    let appStderr = "";
    const startNs = process.hrtime.bigint();
    appChild = spawn(appBin, [], {
      cwd: ROOT,
      env: {
        ...process.env,
        PORT: String(appPort),
        TMPDIR: runTmp,
        GOOGLE_CLOUD_PROJECT: PROJECT_ID,
        FIRESTORE_EMULATOR_HOST: proxy.host,
        FIREBASE_STORAGE_EMULATOR_HOST: proxy.host,
      },
      stdio: ["ignore", "pipe", "pipe"],
    });
    appChild.stdout.resume();
    appChild.stderr.on("data", (d) => {
      appStderr += d.toString("utf8");
    });
    sampler = createSampler(
      () => ({ app: appChild.pid, emulator: emu.child.pid }),
      runTmp,
      clkTck
    );

    await waitForServer(appPort, appChild, () => appStderr);

    // Phase 1: trigger first cleanup with a message read on the room containing the file.
    const cleanupStartNs = process.hrtime.bigint();
    proxy.setPhase("first_combined");
    const firstResp = await fetch(
      `http://127.0.0.1:${appPort}/c/${FILE_ROOM_ID}/messages?after=0&wait=0`
    );
    if (!firstResp.ok) {
      throw new Error(`First message check failed: ${firstResp.status} ${await firstResp.text()}`);
    }
    await firstResp.text();
    await proxy.waitForSweepStorageList();
    await waitUntilIdle(proxy.inFlight);
    const cleanupElapsedNs = process.hrtime.bigint() - cleanupStartNs;

    // Phase 2: second message check (counted separately; must not trigger cleanup).
    proxy.setPhase("second_check");
    const secondResp = await fetch(
      `http://127.0.0.1:${appPort}/c/${FILE_ROOM_ID}/messages?after=0&wait=0`
    );
    if (!secondResp.ok) {
      throw new Error(`Second message check failed: ${secondResp.status} ${await secondResp.text()}`);
    }
    await secondResp.text();
    await waitUntilIdle(proxy.inFlight);

    const totalElapsedNs = process.hrtime.bigint() - startNs;
    const resources = sampler.stop();
    sampler = null;

    const cleanup = splitFirstCleanup(proxy.phases.first_combined);
    const secondCheck = proxy.phases.second_check;

    if (mode === "report") {
      const report = {
        fixture: {
          rooms: ROOM_COUNT,
          empty_rooms: EMPTY_ROOM_IDS.length,
          rooms_with_files: 1,
          files: 1,
        },
        elapsed_s: Number((Number(totalElapsedNs) / 1e9).toFixed(4)),
        first_cleanup_elapsed_s: Number((Number(cleanupElapsedNs) / 1e9).toFixed(4)),
        resources,
        first_cleanup: cleanup,
        first_request_plus_cleanup: proxy.phases.first_combined,
        second_message_check: secondCheck,
      };
      process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
      return;
    }

    const existing = loadExistingBaseline();
    const out = toIntuitionJson(cleanup, secondCheck, existing);
    if (mode === "write-baseline") {
      if (isBetterBaseline(out, existing)) {
        const fresh = toIntuitionJson(cleanup, secondCheck, null);
        fs.writeFileSync(BASELINE_PATH, `${JSON.stringify(fresh, null, 1)}\n`);
        process.stderr.write(`Saved better baseline to ${BASELINE_PATH}\n`);
        process.stdout.write(`${JSON.stringify(fresh, null, 1)}\n`);
      } else {
        process.stderr.write(`Kept existing baseline at ${BASELINE_PATH} (not improved)\n`);
        process.stdout.write(`${JSON.stringify(out, null, 1)}\n`);
      }
      return;
    }
    process.stdout.write(`${JSON.stringify(out)}\n`);
  } finally {
    if (sampler) sampler.stop();
    await stopChild(appChild);
    if (proxy) await proxy.close();
    if (emu) await stopChild(emu.child);
    fs.rmSync(runTmp, { recursive: true, force: true });
  }
}

run().catch((err) => {
  process.stderr.write(`${err.stack || err}\n`);
  process.exit(1);
});
