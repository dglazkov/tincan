// The recorder of clips, record.ts (crux#813): the example's page filmed as its notes open and a clip plays in them, and the
// files read back by ffprobe and held to the check's limits; a page too busy for a clip at the best quality, made to fit or
// refused; and each thing that keeps it from filming, said before anything is written.
//
// Run for what changed, only the cases that claim it run, as releases.test.mts says of its own (crux#829): here record.ts is
// read a declaration at a time, and a case claims those that it names too.
//
// sh ../chrome/ready.sh, then: CHROME=... ../chrome/node_modules/.bin/tsx --test record.test.mts   (it needs ffmpeg)

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, test as one } from "node:test";
import { setTimeout as sleep } from "node:timers/promises";
import { launch } from "../chrome/launch.ts";
import { chosen, type Held } from "../chrome/touches.mts";
import { CLIP_BYTES, CLIP_SECONDS, PICTURE_BYTES, record, smallest } from "./record.ts";
import { CARGO_TESTS, pages, RUNS_BY } from "./tests/pages.mts";

type Browser = Awaited<ReturnType<typeof launch>>;

const cases: Held[] = [];
/** Holds a case, with what it claims, until all are read. */
const test = (...held: Held) => void cases.push(held);

let browser: Browser, base: string, end: () => void, folder: string;

function run(command: string, args: string[]): Buffer {
  const { status, stdout, stderr } = spawnSync(command, args, { maxBuffer: 1 << 28 });
  assert.equal(status, 0, `${command}: ${stderr}`);
  return stdout;
}

/** What ffprobe says of a film. */
function probe(file: string) {
  const { streams, format } = JSON.parse(run("ffprobe", ["-v", "error", "-count_frames", "-show_streams", "-show_format", "-of", "json", file]).toString());
  return { streams, video: streams[0], seconds: Number(format.duration) };
}

/** A picture of a film, or the one a JPEG is, as red, green and blue. */
const picture = (file: string, at = 0) => run("ffmpeg", ["-v", "error", "-i", file, "-vf", `select=eq(n\\,${at})`, "-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"]);
/** How far two pictures are from one another, the mean of all their bytes. */
const apart = (a: Buffer, b: Buffer) => {
  assert.equal(a.length, b.length);
  return a.reduce((sum, byte, i) => sum + Math.abs(byte - b[i]), 0) / a.length;
};

async function open(options: Parameters<Browser["newContext"]>[0] = { viewport: { width: 1280, height: 720 } }) {
  const context = await browser.newContext(options);
  // Playwright gives what is awaited of a page 30 s: a break that leaves one waiting fails its case by this (crux#837).
  context.setDefaultTimeout(10_000);
  return context.newPage();
}

/** A page of squares of noise, `across` pixels each, which no film makes small. `draws` draws 14 pictures of it and no more,
 * so that a slow machine makes a longer film and not a smaller one. */
async function noise(across: number) {
  const page = await open({ viewport: { width: 960, height: 540 } });
  await page.setContent(`<style>body { margin: 0 } canvas { display: block; width: 960px; height: 540px; image-rendering: pixelated }</style><canvas width=${960 / across} height=${540 / across}></canvas><script>
    const g = document.querySelector("canvas").getContext("2d"), of = g.createImageData(g.canvas.width, g.canvas.height), all = new Uint32Array(of.data.buffer);
    let seed = 1;
    async function draws() {
      for (let n = 0; n < 14; n++) {
        for (let i = 0; i < all.length; i++) all[i] = 0xff000000 | (seed = Math.imul(seed, 1664525) + 1013904223) >>> 8;
        g.putImageData(of, 0, 0);
        await new Promise((drawn) => setTimeout(() => requestAnimationFrame(drawn), 50));
      }
    }
  </script>`);
  return { page, draws: () => page.evaluate("draws()") };
}

test("the example's page is filmed as its notes open and a clip plays in them", ["../chrome/launch.ts", "nerd-releases.js", "tests/pages.mts", "examples/releases_page.rs", "examples/products.json", "examples/releases/dusk.json", "examples/releases/dusk", "film", "encode", "scaled", "WIDTH", "RATE", "PICTURE", "kb"], async () => {
  const page = await open();
  await page.goto(`${base}/dusk/`);
  await page.locator("#whats-new").waitFor();
  const to = join(folder, "releases/dusk/notes");
  const said = await record(page, to, async () => {
    await sleep(300);
    await page.locator("#whats-new").click();
    await page.waitForFunction(() => document.querySelector("#nerd-releases")?.shadowRoot?.querySelector("video")?.currentTime);
    await sleep(700);
  });
  assert.deepEqual(readdirSync(join(folder, "releases/dusk")).sort(), ["notes.jpg", "notes.mp4"]);

  const { streams, video, seconds } = probe(`${to}.mp4`);
  assert.equal(streams.length, 1, "a picture and no sound");
  assert.deepEqual([video.codec_name, video.pix_fmt, video.width, video.height, video.r_frame_rate], ["h264", "yuv420p", 960, 540, "24/1"]);
  assert.ok(seconds >= 1 && seconds <= 10, `${seconds} s`);
  const frames = Number(video.nb_read_frames);
  assert.ok(Math.abs(frames / 24 - seconds) < 0.01, `${frames} pictures in ${seconds} s`);
  const [film, still] = [".mp4", ".jpg"].map((end) => statSync(to + end).size);
  assert.ok(film <= CLIP_BYTES && still <= PICTURE_BYTES, `${film} and ${still} bytes`);
  assert.equal(said, `wrote ${to}.mp4, ${seconds.toFixed(1)} s, ${Math.ceil(film / 1000)} KB, and ${to}.jpg, ${Math.ceil(still / 1000)} KB`);

  // Before the card and with it: two pictures that differ. And the JPEG is the first of them, in the same colors.
  const first = picture(`${to}.mp4`);
  assert.ok(apart(first, picture(`${to}.mp4`, frames - 1)) > 5);
  assert.ok(apart(first, picture(`${to}.jpg`)) < 2);
  await page.context().close();
});

test("a film keeps the page's own time and colors, and one of a phone's page is no wider than it", ["film", "encode", "scaled", "WIDTH", "RATE"], async () => {
  const page = await open({ viewport: { width: 401, height: 301 } });
  await page.setContent(`<body style="margin: 0; background: rgb(200, 40, 40)">`);
  const to = join(folder, "turns");
  await record(page, to, async () => {
    await sleep(1000);
    await page.evaluate(`document.body.style.background = "rgb(40, 60, 200)"`);
    await sleep(500);
  });
  const { video } = probe(`${to}.mp4`);
  assert.deepEqual([video.width, video.height], [400, 300]);
  const frames = Number(video.nb_read_frames);
  const middle = (at: number, file = `${to}.mp4`) => [...picture(file, at).subarray(3 * (150 * 400 + 200), 3 * (150 * 400 + 200) + 3)];
  const near = (is: number[], should: number[], what: string) => assert.ok(is.every((v, i) => Math.abs(v - should[i]) <= 6), `${what}: ${is}`);
  near(middle(0), [200, 40, 40], "the first picture");
  near(middle(0, `${to}.jpg`), [200, 40, 40], "the JPEG");
  near(middle(frames - 1), [40, 60, 200], "the last picture");
  // It turned a second in, or later where the machine was slow to do it, and never sooner.
  near(middle(22), [200, 40, 40], "just before it turned");
  await page.context().close();
});

test("a film too large at the best quality is made to fit, and says so", ["smallest", "FILM", "kb"], async () => {
  const { page, draws } = await noise(12);
  const to = join(folder, "busy");
  const said = await record(page, to, draws);
  assert.match(said, /KB, its quality lowered (once|\d times) to fit, and /);
  assert.ok(statSync(`${to}.mp4`).size <= CLIP_BYTES);
  await page.context().close();
});

test("the quality is the best that fits, wherever that is, and none is tried twice", ["smallest"], () => {
  const file = join(folder, "sized"), qualities = [20, 23, 26, 29, 32, 35];
  for (let fits = 0; fits <= qualities.length; fits++) {
    const tried: number[] = [];
    const made = smallest(qualities, 100, () => file, (quality) => {
      tried.push(quality);
      writeFileSync(file, "x".repeat(qualities.indexOf(quality) < fits ? 101 : 100));
    });
    assert.deepEqual([made.fits, made.lowered], [fits < qualities.length, Math.min(fits, qualities.length - 1)], `the first to fit is number ${fits}`);
    assert.ok(tried.length < qualities.length && new Set(tried).size === tried.length, `${tried}`);
  }
});

test("one that fits at no quality fails, says how large it is, and leaves the clip that was there", ["smallest", "FILM", "CLIP_BYTES", "kb"], async () => {
  const { page, draws } = await noise(2);
  const to = join(folder, "noise");
  for (const end of [".mp4", ".jpg"]) writeFileSync(to + end, "before");
  await assert.rejects(record(page, to, draws), /noise\.mp4 would be \d+ KB at the lowest quality, where 500 KB is the most: film less/);
  for (const end of [".mp4", ".jpg"]) assert.equal(readFileSync(to + end, "utf8"), "before");
  await page.context().close();
});

test("what can't be a clip is refused, and nothing is written", ["film"], async () => {
  const page = await open({ viewport: { width: 400, height: 300 } });
  await page.setContent("<p>Still</p>");
  const to = join(folder, "none");
  await assert.rejects(record(page, to, () => sleep(200)), /nothing moved on the page/);
  await assert.rejects(record(page, to, async () => { throw new Error("no such button"); }), /^Error: no such button$/);
  await assert.rejects(record(page, join(folder, "No Name"), () => sleep(0)), /"No Name" is no clip's name/);
  await assert.rejects(record(page, to, async () => {
    await page.setViewportSize({ width: 500, height: 300 });
    await sleep(300);
  }), /changed its size as it was filmed, from 400 by 300 to 500 by 300/);
  await page.context().close();
  assert.ok(!existsSync(`${to}.mp4`) && !existsSync(`${to}.jpg`));
});

test("one of ten seconds is taken, and one longer says how long it is", ["film", "CLIP_SECONDS", "RATE"], async () => {
  // Its clock is the test's, so that neither waits for ten seconds: here only the recorder reads Date.now().
  const page = await open({ viewport: { width: 400, height: 300 } });
  await page.setContent("<p>0</p>");
  const real = Date.now;
  const took = (seconds: number) => {
    const began = real();
    Date.now = () => began;
    return record(page, join(folder, "long"), async () => {
      await page.evaluate(`document.querySelector("p").textContent += "Moved"`);
      await sleep(200);
      Date.now = () => began + seconds * 1000;
    });
  };
  try {
    await assert.rejects(took(10.1), /what was done on the page took 10\.1 s, where a clip lasts 10 s at most/);
    assert.ok(!existsSync(join(folder, "long.mp4")));
    assert.match(await took(10), /long\.mp4, 10\.0 s, /);
    assert.equal(probe(join(folder, "long.mp4")).seconds, 10);
  } finally {
    Date.now = real;
  }
  await page.context().close();
});

test("a reader's page isn't filmed, as it would count as a visit", ["../chrome/launch.ts"], async () => {
  const reader = await launch({ reader: true });
  try {
    const page = await reader.contexts()[0].newPage();
    await assert.rejects(record(page, join(folder, "visit"), () => sleep(0)), /would count as a visit: open it with launch\(\)/);
  } finally {
    await reader.close();
  }
});

test("with no ffmpeg, or one that can't make a clip, it says what is missing before anything is done on the page", ["encoder"], async () => {
  const page = await open();
  const path = process.env.PATH;
  const without = mkdtempSync(join(folder, "path-"));
  const act = async () => assert.fail("it was done");
  try {
    process.env.PATH = without;
    await assert.rejects(record(page, join(folder, "missing"), act), /ffmpeg isn't on this machine.*sudo apt install ffmpeg/);
    writeFileSync(join(without, "ffmpeg"), "#!/bin/sh\necho ' V....D mpeg4  MPEG-4 part 2'\n", { mode: 0o755 });
    await assert.rejects(record(page, join(folder, "missing"), act), /ffmpeg has no libx264/);
  } finally {
    process.env.PATH = path;
  }
  await page.context().close();
});

test("the recorder's limits are the check's", ["src/lib.rs", ...RUNS_BY], () => {
  const check = readFileSync(join(import.meta.dirname, "src/lib.rs"), "utf8");
  for (const [name, is] of Object.entries({ CLIP_BYTES, CLIP_SECONDS, PICTURE_BYTES })) {
    assert.equal(Number(check.match(new RegExp(`pub const ${name}: \\w+ = ([\\d_]+);`))![1].replaceAll("_", "")), is, name);
  }
});

const { run: runs, given } = chosen(cases, {
  // The Playwright that opens a page for all but two of them, and what nearly all of them film by.
  files: ["../chrome/package.json", "../chrome/package-lock.json", "../chrome/ready.sh"],
  declarations: ["record"],
  helpers: ["cases", "test", "browser", "open", "record"],
}, {
  dir: import.meta.dirname,
  tests: "record.test.mts",
  modules: ["record.ts"],
  // releases.test.mts holds the script, its pages and their server.
  others: [
    ...CARGO_TESTS, "releases.ts", "releases.test.mts", "GUIDE.md", "package.json", "package-lock.json", "ready.sh", "Cargo.toml", "src", "examples/releases",
    "../../Cargo.toml", "../../Cargo.lock", "../../crates",
  ],
  // `film`, which has all that is refused of what was filmed, is what 4 of the 10 are about.
  most: 0.4,
});

if (runs.size) {
  before(async () => {
    folder = mkdtempSync(join(tmpdir(), "crux-record-test-"));
    // The first case alone films the example's page, and the fourth and the last open none.
    if (runs.has(cases[0][0])) ({ base, end } = await pages());
    if (cases.some(([name], at) => runs.has(name) && at !== 3 && at !== cases.length - 1)) browser = await launch();
  }, { timeout: 300_000 });
  after(async () => {
    await browser?.close();
    end?.();
    if (folder) rmSync(folder, { recursive: true, force: true });
  });
}
for (const [name, how, fn] of given) one(name, how, fn);
