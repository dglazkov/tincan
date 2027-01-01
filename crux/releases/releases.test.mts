// The part releases in Chrome (crux#812): nerd-releases.js is what releases.ts builds to, and small; and what a page
// shows of its log, on the pages of examples/releases_page.rs, which show it by the lines that GUIDE.md gives: the dot and
// when it goes, what is asked for and when, the clips as they are scrolled to, paused and played, the card at a laptop's size and a
// phone's, and what a page is with a log of odd words, no storage, no server, or a strict policy.
//
// A test puts its own log in the way of the server's by a route, and its own clock in the page, so none waits for a day. It
// waits for each thing to be so. With CARD_SHOTS set to a directory, the card's pictures are kept there.
//
// Run for what changed, only the cases that claim it run, and the rest are reported skipped (crux#829), as the part chrome's
// touches.mts says: releases.ts and this file are read a declaration at a time, and any other file as a whole. A case's
// claims are what it is there to test: files, by their paths from here in crux, and declarations of releases.ts.
//
// sh ../chrome/ready.sh, then: CHROME=... ../chrome/node_modules/.bin/tsx --test releases.test.mts   (from anywhere: it
// runs `cargo run -p releases --example releases_page` in its directory, and installs the part's esbuild by ready.sh)

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { after, before, test as one } from "node:test";
import { setTimeout as sleep } from "node:timers/promises";
import { gzipSync } from "node:zlib";
import { launch } from "../chrome/launch.ts";
import { chosen, type Held, toldFrom } from "../chrome/touches.mts";
import { CARGO_TESTS, pages, RUNS_BY } from "./tests/pages.mts";

type Browser = Awaited<ReturnType<typeof launch>>;
type Options = NonNullable<Parameters<Browser["newContext"]>[0]>;

const here = import.meta.dirname;
/** The date of Dusk's newest release in the example, and what a browser keeps of it. */
const NEWEST = "2026-12-26";
const KEPT = "nerd-releases.dusk";
const NOTES = "/nerd/releases/";

/** What the pages' server answers a log, its newest date and its clips by, and is built of. */
const SERVED = [
  ...["lib", "log", "clip", "words"].map((name) => `src/${name}.rs`), "Cargo.toml",
  ...["Cargo.toml", "Cargo.lock", "crates/product", "crates/server", "crates/telemetry"].map((path) => `../../${path}`),
];

const cases: Held[] = [];
/** Holds a case, with what it claims, until all are read. */
const test = (...held: Held) => void cases.push(held);

/** How long, in ms, what is awaited of a page may take, where Playwright gives 30 s: these pages are small and served here, and
 * a break that leaves one waiting fails its case by then (crux#837). */
const WAIT = 10_000;

let browser: Browser, base: string, end: () => void;

/** Waits for `what` to be so. */
async function until(what: () => boolean | Promise<boolean>, words: string) {
  for (let i = 0; i < 400; i++) {
    if (await what()) return;
    await sleep(25);
  }
  assert.fail(`never: ${words}`);
}

/** A browser that keeps nothing yet, and a tab of it at `path`, its clock at `now`: what it asks for of the part's, in
 * order, "loaded" among it, and each error in its console or thrown in it. */
async function tab(path: string, { now = `${NEWEST}T18:00:00Z`, ready, ...options }: Options & { now?: string; ready?: (page: Tab["page"]) => Promise<unknown> } = {}) {
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, ...options });
  context.setDefaultTimeout(WAIT);
  const page = await context.newPage();
  const asked: string[] = [], errors: string[] = [];
  page.on("request", (request) => {
    const { pathname } = new URL(request.url());
    if (pathname.startsWith("/nerd")) asked.push(pathname);
  });
  page.on("console", (message) => {
    if (message.text() === "loaded") asked.push("loaded");
    else if (message.type() === "error" || message.type() === "warning") errors.push(message.text());
  });
  page.on("pageerror", (error) => errors.push(String(error)));
  await page.addInitScript(`addEventListener("load", () => console.log("loaded"), true)`);
  await page.clock.setFixedTime(new Date(now));
  await ready?.(page);
  await page.goto(base + path);
  const button = page.locator("#whats-new"), card = page.locator("#nerd-releases .panel");
  return {
    context, page, asked, errors, button, card,
    dot: button.locator("[data-nerd-dot]"),
    video: card.locator("video"),
    /** Opens the card, and waits for its notes. */
    async open() {
      await button.click();
      await card.locator("article").first().waitFor();
    },
    /** What the browser keeps of what was opened. */
    kept: () => page.evaluate((key) => localStorage.getItem(key), KEPT),
  };
}
type Tab = { page: Awaited<ReturnType<Awaited<ReturnType<Browser["newContext"]>>["newPage"]>> };

type Release = { date: string; features: { title: string; words: string; clip?: string; alt?: string }[]; also: string[]; fixes: string[] };
/** Has the page answered this log of Dusk's, in place of the server's. */
async function answers(page: Tab["page"], releases: Release[]) {
  await page.route(`**${NOTES}dusk/newest.json`, (route) => route.fulfill({ json: { date: releases[0]?.date ?? null } }));
  await page.route(`**${NOTES}dusk.json`, (route) => route.fulfill({ json: { name: "Dusk", releases } }));
}
const release = (date: string, more: Partial<Release> = {}): Release => ({ date, features: [], also: ["A line."], fixes: [], ...more });

/** What Chrome itself says of a request that failed, which no script can keep it from saying. */
const theirs = (errors: string[]) => errors.filter((error) => !error.startsWith("Failed to load resource"));

/** Whether the video is playing: its time moves. */
const playing = (video: ReturnType<Awaited<ReturnType<typeof tab>>["video"]["nth"]>) =>
  video.evaluate((v: HTMLVideoElement) => !v.paused && v.currentTime > 0);
/** Waits for the clip's button to say `word`, which it does as the video tells of it, a moment after. */
const says = (button: { innerText(): Promise<string> }, word: string) => until(async () => (await button.innerText()) === word, `the button saying ${word}`);
const paused = (video: Parameters<typeof playing>[0]) => video.evaluate((v: HTMLVideoElement) => v.paused);

test("nerd-releases.js is what releases.ts builds to, and small", ["releases.ts", "nerd-releases.js", "package.json", "package-lock.json", "ready.sh", ...RUNS_BY], () => {
  const ready = spawnSync("sh", ["ready.sh"], { cwd: here, encoding: "utf8" });
  assert.equal(ready.status, 0, ready.stderr);
  const built = spawnSync(join(here, "node_modules/.bin/esbuild"), ["releases.ts", "--minify", "--format=iife", "--target=es2020", "--log-level=error"], { cwd: here, encoding: "utf8" });
  assert.equal(built.status, 0, built.stderr);
  assert.equal(readFileSync(join(here, "nerd-releases.js"), "utf8"), built.stdout, "build it again, as releases.ts says");
  // Every page with a log fetches it, though after it has loaded: it was about 3,050 bytes as it was written,
  // and 3,260 once it marked what was asked for (crux#827).
  const size = gzipSync(built.stdout).length;
  assert.ok(size <= 3300, `it is ${size} bytes gzipped, where 3300 is the most`);
});

test("the dot is there until the notes are opened, and again with a newer release", ["key", "last", "fresh", "dots", "redraw", "opened"], async () => {
  const t = await tab("/dusk/");
  await t.dot.waitFor();
  assert.equal(await t.button.getAttribute("aria-description"), "Something new");
  await t.open();
  await t.dot.waitFor({ state: "detached" });
  assert.equal(await t.button.getAttribute("aria-description"), null);
  assert.equal(await t.kept(), NEWEST);

  await t.page.reload();
  await t.button.waitFor();
  assert.equal(await t.dot.count(), 0, "opened before");

  // A newer release: the dot in two tabs, and gone from both as one opens the notes.
  const next = [release("2026-12-27"), release(NEWEST)];
  const other = await t.context.newPage();
  for (const page of [t.page, other]) {
    await answers(page, next);
    await page.goto(base + "/dusk/");
    await page.locator("[data-nerd-dot]").waitFor();
  }
  await t.open();
  await t.dot.waitFor({ state: "detached" });
  await other.locator("[data-nerd-dot]").waitFor({ state: "detached" });
  assert.equal(await t.kept(), "2026-12-27");

  // The other tab opens an older log, as a server on its way to the new one may still answer: the newer stays opened.
  await answers(other, [release(NEWEST)]);
  await other.locator("#whats-new").click();
  await other.locator("#nerd-releases article").waitFor();
  await other.evaluate(() => window.nerdReleases.opened("dusk"));
  assert.equal(await t.kept(), "2026-12-27");
  assert.deepEqual(t.errors, []);
  await t.context.close();
});

test("where nothing was opened, a release is new for 14 days, by the page's clock", ["SPAN", "key", "last", "fresh", "newest"], async () => {
  for (const [now, is] of [["2027-01-08T23:59:59Z", true], ["2027-01-09T00:00:01Z", false]] as const) {
    const t = await tab("/dusk/", { now });
    await t.button.waitFor();
    assert.equal(await t.dot.count(), is ? 1 : 0, now);
    assert.equal(await t.page.evaluate(() => window.nerdReleases.isNew("dusk")), is, now);
    // Once an earlier one was opened here, the next is new however old.
    await t.page.evaluate((key) => localStorage.setItem(key, "2026-12-23"), KEPT);
    await t.page.reload();
    await t.dot.waitFor();
    await t.context.close();
  }
});

test("only the script and the newest date are asked for until the notes are opened, once the page has loaded", [...SERVED, "ask", "dates", "newest", "logs", "get"], async () => {
  const t = await tab("/dusk/");
  await t.dot.waitFor();
  await t.page.waitForLoadState("networkidle");
  const first = ["loaded", "/nerd-releases.js", `${NOTES}dusk/newest.json`];
  assert.deepEqual(t.asked, first);
  await t.open();
  // The clip in view, with its picture, and none of the notes further down: the card is made short here.
  await until(() => t.asked.some((path) => path.endsWith(".mp4")), "a clip");
  assert.equal(t.asked[3], `${NOTES}dusk.json`);
  assert.ok(t.asked.slice(4).every((path) => /^\/nerd\/releases\/dusk\/(keys|video)-[0-9a-f]+\.(mp4|jpg)$/.test(path)), `${t.asked}`);
  await t.context.close();
});

test("a clip far from the view is not asked for until it is scrolled to", ["clip", "get"], async () => {
  const far = { title: "Far", words: "Words." };
  const t = await tab("/dusk/", {
    ready: (page) => answers(page, [release(NEWEST, { features: [...Array(5).fill(far), { ...far, clip: "keys-0" }], also: Array(60).fill("A line.") }),
      release("2026-12-20", { features: [{ ...far, clip: "video-0" }] })]),
  });
  await t.open();
  await until(() => t.asked.some((path) => path.includes("keys-0")), "the clip near the view");
  assert.ok(!t.asked.some((path) => path.includes("video-0")), `${t.asked}`);
  await t.video.nth(1).scrollIntoViewIfNeeded();
  await until(() => t.asked.includes(`${NOTES}dusk/video-0.jpg`), "the clip scrolled to");
  await t.context.close();
});

test("a button stays hidden where there is no log", [...SERVED, "examples/releases/dawn.json", "examples/releases/desk.json", "examples/releases/desk", "ask", "newest", "open"], async () => {
  for (const path of ["/dawn/", "/jam/", "/desk/"]) {
    const t = await tab(path);
    await t.page.waitForLoadState("networkidle");
    assert.ok(t.asked.some((asked) => asked.endsWith("/newest.json")), path);
    assert.equal(await t.button.isHidden(), true, path);
    assert.deepEqual(theirs(t.errors), [], path);
    if (path === "/desk/") {
      // Signed in, a private log is shown as any other, and its clip plays.
      await t.page.getByText("Sign in").click();
      await t.open();
      assert.equal(await t.card.locator("h2").innerText(), "What's new in Private page");
      await until(() => playing(t.video.nth(0)), "the private clip playing");
    } else {
      // Opened all the same, by a page's own call, the card says that there is nothing.
      await t.page.evaluate((id) => window.nerdReleases.open(id), path.slice(1, -1));
      await t.card.getByText("There's nothing new yet.").waitFor();
    }
    await t.context.close();
  }
});

test("a clip plays in view, goes round with no sound, stops out of view and by Pause, and plays again by Play", ["../chrome/launch.ts", "clip", "drawn"], async () => {
  const t = await tab("/dusk/");
  await t.open();
  const video = t.video.nth(0), button = t.card.locator("figure button").nth(0);
  await until(() => playing(video), "the clip playing in view");
  assert.deepEqual(await video.evaluate((v: HTMLVideoElement) => [v.muted, v.loop, v.controls]), [true, true, false]);
  await says(button, "Pause");
  assert.equal(await video.getAttribute("aria-label"), "Chords and melody keys lighting up in Dusk as they are played from a keyboard");

  const last = t.card.locator("article").last();
  await last.scrollIntoViewIfNeeded();
  await until(() => paused(video), "stopped out of view");
  await video.scrollIntoViewIfNeeded();
  await until(() => playing(video), "playing again in view");

  // Scrolled away a little at a time, as by a wheel, it stops as well, and well before it is gone.
  await video.evaluate(async (v) => {
    const panel = (v.getRootNode() as ShadowRoot).querySelector(".panel")!;
    const { top, height } = v.getBoundingClientRect();
    const past = panel.scrollTop + top - panel.querySelector(".head")!.getBoundingClientRect().bottom + 0.8 * height;
    while (panel.scrollTop < past) {
      panel.scrollTop += 6;
      await new Promise(requestAnimationFrame);
    }
  });
  await until(() => paused(video), "stopped as it is scrolled away slowly");
  await video.scrollIntoViewIfNeeded();
  await until(() => playing(video), "playing once more");

  await button.click();
  await until(() => paused(video), "stopped by Pause");
  await says(button, "Play");
  // Away and back, and it waits, as the person stopped it. The other clip plays meanwhile, so the view was judged.
  await t.video.nth(1).scrollIntoViewIfNeeded();
  await until(() => playing(t.video.nth(1)), "the second clip playing");
  await last.scrollIntoViewIfNeeded();
  await until(() => paused(t.video.nth(1)), "the second clip stopped");
  await video.scrollIntoViewIfNeeded();
  await until(() => inView(video), "back in view");
  assert.equal(await paused(video), true, "it waits for Play");
  await button.click();
  await until(() => playing(video), "playing by Play");
  await says(button, "Pause");
  assert.deepEqual(t.errors, []);
  await t.context.close();
});

/** Whether an observer of the page's own, made after the script's, has said that all of `video` is in view: the script's was
 * told by then. */
const inView = (video: Parameters<typeof playing>[0]) =>
  video.evaluate((v) => new Promise<boolean>((resolve) => {
    new IntersectionObserver(([entry], observer) => (observer.disconnect(), requestAnimationFrame(() => setTimeout(() => resolve(entry.intersectionRatio > 0.9))))).observe(v);
  }));

test("a clip plays though the page is told that it is in view before it is told that it is near", ["clip"], async () => {
  // Chrome tells the two observers of a clip in either order. Here what is near is told last, once the clip was to play.
  const t = await tab("/dusk/", {
    ready: (page) => page.addInitScript(() => {
      const Real = IntersectionObserver;
      window.IntersectionObserver = class extends Real {
        constructor(told: IntersectionObserverCallback, options?: IntersectionObserverInit) {
          super(options && "scrollMargin" in options ? (all, of) => setTimeout(() => {
            told(all, of);
            (window as { near?: boolean }).near = true;
          }, 200) : told, options);
        }
      };
    }),
  });
  await t.open();
  await t.page.waitForFunction("window.near");
  await until(() => playing(t.video.nth(0)), "the clip playing");
  await t.context.close();
});

test("where less motion is asked for, a clip waits for Play", ["clip"], async () => {
  const t = await tab("/dusk/", { reducedMotion: "reduce" });
  await t.open();
  const video = t.video.nth(0), button = t.card.locator("figure button").nth(0);
  await video.scrollIntoViewIfNeeded();
  await until(() => inView(video), "in view");
  assert.equal(await paused(video), true);
  assert.ok(!t.asked.some((path) => path.endsWith(".mp4")), "nor is it fetched");
  await says(button, "Play");
  await button.click();
  await until(() => playing(video), "playing by Play");
  await button.click();
  await until(() => paused(video), "stopped by Pause");
  await t.context.close();
});

test("words of a log are shown as they are written, a control's name bold, and a clip's name is no address", ["words", "drawn", "get"], async () => {
  const bad = '<img src=x onerror="window.ran = 1"> & <b>bold</b>';
  const t = await tab("/dusk/", {
    ready: (page) => answers(page, [release(NEWEST, {
      features: [{ title: bad, words: `${bad} **Save** or **${bad}**, 2 ** 3 and **`, clip: "../../../elsewhere?a#b", alt: bad }],
      also: [bad], fixes: [`Click **OK**.`],
    })]),
  });
  await t.open();
  assert.equal(await t.card.locator("h4").first().innerText(), bad);
  assert.equal(await t.card.locator("section p").innerText(), `${bad} Save or ${bad}, 2 ** 3 and **`);
  assert.deepEqual(await t.card.locator("b").allInnerTexts(), ["Save", bad, "OK"]);
  assert.deepEqual(await t.card.locator("li").allInnerTexts(), [bad, "Click OK."]);
  assert.equal(await t.card.locator("img, a").count(), 0);
  await until(() => t.asked.some((path) => path.endsWith(".jpg")), "the clip's picture");
  for (const path of t.asked.slice(4)) assert.match(path, /^\/nerd\/releases\/dusk\/\.\.%2F\.\.%2F\.\.%2Felsewhere%3Fa%23b\.(jpg|mp4)$/);
  assert.equal(await t.page.evaluate("window.ran"), undefined);
  assert.deepEqual(theirs(t.errors), []);
  // The clip that isn't there is left with Play, to try again.
  await until(() => t.video.evaluate((v: HTMLVideoElement) => !!v.error), "the clip failing");
  await says(t.card.locator("figure button"), "Play");
  await t.context.close();
});

/** The mark, and what a browser keeps of the notes sent from it: two of Dusk's log asked for its third feature and its second
 * fix, by the ids in examples/releases/dusk.json, among others that led to nothing. */
const MARK = "You asked for this";
const sent = (...ids: string[]) => ({ ready: (page: Tab["page"]) => page.addInitScript((ids) => localStorage.setItem("nerd-feedback.asked", ids), ids.join(" ")) });

test("what was asked for from this browser is marked, a feature and a fix, and nothing for anyone else", [...SERVED, "ASKED", "kept", "get", "mark", "drawn"], async () => {
  const [feature, fix] = ["Play your own riff through Samples", "Dusk keeps your recording if the page closes while it records."];
  for (const [ids, want] of [
    [["1111111111111", "2v6hq0t9wd1xk", "3kq9d5n2ha8tu"], [feature, fix]],
    [["0m4rz81yb7cqe"], [fix]],
    // Another's, and a part of one that is there: neither is the one in the log.
    [["1111111111111", "2v6hq0t9", "2v6hq0t9wd1xk2"], []],
    [[], []],
  ] as const) {
    const t = await tab("/dusk/", sent(...ids));
    await t.open();
    const marks = t.card.getByText(MARK, { exact: true });
    assert.deepEqual(await marks.evaluateAll((all) => all.map((mark) => {
      const of = mark.closest("li") ?? mark.closest("section")!;
      return of.querySelector("h4")?.textContent ?? of.firstChild!.textContent;
    })), want, `${ids}`);

    // A page that draws the notes itself is told the same.
    await t.page.goto(base + "/own/");
    await t.page.locator("#help").click();
    await t.page.locator("#notes h2").first().waitFor();
    assert.equal(await t.page.locator("#notes p", { hasText: MARK }).count(), want.length, `${ids}, in its own look`);
    assert.deepEqual(t.errors, []);
    await t.context.close();
  }
});

test("with storage refused, the dot goes as the notes are opened, and nothing is said in the console", ["seen", "key", "last", "fresh", "redraw", "opened", "kept"], async () => {
  const t = await tab("/dusk/", {
    ready: (page) => page.addInitScript(`Object.defineProperty(window, "localStorage", { get() { throw new DOMException("refused", "SecurityError"); } })`),
  });
  await t.dot.waitFor();
  await t.open();
  await t.dot.waitFor({ state: "detached" });
  assert.equal(await t.page.evaluate(() => window.nerdReleases.isNew("dusk")), false);
  assert.equal(await t.card.getByText(MARK).count(), 0, "nor is anything marked");
  assert.deepEqual(t.errors, []);
  await t.context.close();
});

test("with the server gone, the page is as it was and its console has nothing of the script's", ["WAIT", "ask", "dates", "newest", "get", "opened", "open"], async () => {
  // Gone before the script, before the newest date, and before the notes; and answering a page of its own for them.
  const gone: [string, string[]][] = [["the script", ["**/nerd-releases.js"]], ["the date", [`**${NOTES}**`]]];
  for (const [what, paths] of gone) {
    const t = await tab("/dusk/", { ready: async (page) => { for (const path of paths) await page.route(path, (route) => route.abort()); } });
    await t.page.waitForLoadState("networkidle");
    assert.equal(await t.button.isHidden(), true, what);
    if (what === "the date") {
      const said = await t.page.evaluate(async () => {
        const { newest, isNew, get, opened } = window.nerdReleases;
        return [await newest("dusk"), await isNew("dusk"), await get("dusk"), (await opened("dusk")) ?? null];
      });
      assert.deepEqual(said, [null, false, null, null]);
      // Asked again once it is back.
      await t.page.unroute(paths[0]);
      assert.equal(await t.page.evaluate(() => window.nerdReleases.newest("dusk")), NEWEST);
    }
    assert.deepEqual(theirs(t.errors), [], what);
    await t.context.close();
  }
  for (const answer of ["gone", "a page"]) {
    const t = await tab("/dusk/");
    await t.dot.waitFor();
    await t.page.route(`**${NOTES}dusk.json`, (route) => (answer === "gone" ? route.abort() : route.fulfill({ contentType: "text/html", body: "<h1>Sign in</h1>" })));
    await t.button.click();
    await t.card.getByText("The notes can't be loaded now.").waitFor();
    assert.equal(await t.dot.count(), 1, "nothing was read, so it is still new");
    assert.equal(await t.kept(), null);
    await t.page.keyboard.press("Escape");
    await t.card.waitFor({ state: "detached" });
    assert.deepEqual(theirs(t.errors), [], answer);
    await t.context.close();
  }
});

test("the card is a dialog of its own, closed by Escape and by its button, the focus back where it was", ["STYLE", "day", "drawn", "card", "CARD", "open"], async () => {
  const t = await tab("/dusk/");
  // A page's own keys, and its own style, which would reach the card if it could.
  await t.page.evaluate(() => {
    document.addEventListener("keydown", (e) => ((window as { keys?: string }).keys = ((window as { keys?: string }).keys ?? "") + e.key));
    document.head.append(Object.assign(document.createElement("style"), { textContent: "* { color: red !important; font-size: 40px !important }" }));
  });
  await t.open();
  const dialog = t.page.getByRole("dialog", { name: "What's new in Dusk" });
  await dialog.waitFor();
  assert.deepEqual(await dialog.getByRole("heading").allInnerTexts(), [
    "What's new in Dusk", "December 26, 2026", "Play from your computer keyboard", "Save a recording as a video",
    "Play your own riff through Samples", "Also new", "Fixes", "December 23, 2026", "Meet Dusk",
  ]);
  assert.equal(await dialog.locator("p").first().evaluate((p) => getComputedStyle(p).fontSize), "14px");
  const focused = () => t.page.evaluate(() => document.activeElement!.shadowRoot?.activeElement?.getAttribute("aria-label") ?? document.activeElement!.id);
  assert.equal(await focused(), "Close");
  // A click on its words leaves the keys with the card.
  await dialog.locator("h3").first().click();
  await t.page.keyboard.press("a");
  await t.page.keyboard.press("Escape");
  await dialog.waitFor({ state: "detached" });
  assert.equal(await focused(), "whats-new");
  assert.equal(await t.page.evaluate("window.keys"), undefined, "the page heard none of its keys");

  await t.open();
  // Pressed again while it is open, it is the same card, where it was read to.
  await t.card.evaluate((panel) => (panel.id = "same"));
  await t.button.press("Enter");
  assert.equal(await t.card.count(), 1);
  assert.equal(await t.card.getAttribute("id"), "same");
  assert.equal(await focused(), "Close");
  await dialog.getByRole("button", { name: "Close" }).click();
  await dialog.waitFor({ state: "detached" });
  assert.equal(await focused(), "whats-new");

  // Opened by the page's own call, from an element in a shadow root.
  await t.page.evaluate(() => {
    const host = document.body.appendChild(document.createElement("div"));
    const inner = host.attachShadow({ mode: "open" }).appendChild(document.createElement("button"));
    inner.setAttribute("aria-label", "inner");
    inner.addEventListener("click", () => window.nerdReleases.open("dusk"));
    inner.focus();
    inner.click();
  });
  await dialog.waitFor();
  await t.page.keyboard.press("Escape");
  await dialog.waitFor({ state: "detached" });
  assert.equal(await focused(), "inner");
  assert.deepEqual(t.errors, []);
  await t.context.close();
});

test("under the policy that the guide gives, nothing is refused", ["GUIDE.md", "STYLE", "open"], async () => {
  const guide = readFileSync(join(here, "GUIDE.md"), "utf8");
  const policy = guide.match(/`(default-src 'none'; [^`]+)`/)![1];
  const t = await tab("/dusk/", {
    ready: (page) => page.route("**/dusk/", async (route) => {
      const response = await route.fetch();
      // The page's own line is inline, and is allowed by its hash in a product, or by a file.
      const [, line] = (await response.text()).match(/<script>([^]*?)<\/script>/)!;
      const hash = Buffer.from(await crypto.subtle.digest("SHA-256", Buffer.from(line))).toString("base64");
      await route.fulfill({ response, headers: { ...response.headers(), "content-security-policy": policy.replace("script-src", `script-src 'sha256-${hash}'`) } });
    }),
  });
  await t.dot.waitFor();
  await t.open();
  await until(() => playing(t.video.nth(0)), "the clip playing");
  assert.equal(await t.dot.count(), 0);
  // The page's icon is a data: address, and no part of this.
  assert.deepEqual(t.errors.filter((error) => !error.includes("data:,")), []);
  await t.context.close();
});

test("a page that draws the notes itself, as the guide says", ["words", "clip", "fresh", "logs", "get", "opened"], async () => {
  const t = await tab("/own/");
  const dot = t.page.locator("#dot"), notes = t.page.locator("#notes");
  await dot.waitFor();
  assert.ok(!t.asked.includes(`${NOTES}dusk.json`));
  await t.page.locator("#help").click();
  await dot.waitFor({ state: "hidden" });
  assert.deepEqual(await notes.locator("h2").allInnerTexts(), [NEWEST, "2026-12-23"]);
  assert.equal(await notes.locator("b").first().innerText(), "Shift");
  await until(() => playing(notes.locator("video").nth(0)), "its clip playing");
  await says(notes.locator("button").first(), "Pause");
  assert.equal(await t.kept(), NEWEST);
  assert.equal(await t.card.count(), 0);
  assert.deepEqual(t.errors, []);
  await t.context.close();
});

test("a log as long as one may be is drawn as it is scrolled to, and not before", ["STYLE", "drawn"], async () => {
  // As many releases, features and lines as GUIDE.md's limits let in, a day apart.
  const line = "Words that go on for as long as a line may. ".repeat(3), feature = { title: line.slice(0, 60), words: line.repeat(2) };
  const releases = Array.from({ length: 100 }, (_, at) => release(new Date(Date.parse(NEWEST) - at * 864e5).toISOString().slice(0, 10),
    { features: Array(5).fill(feature), also: Array(8).fill(line), fixes: Array(8).fill(line) }));
  const t = await tab("/dusk/", { viewport: { width: 400, height: 860 }, ready: (page) => answers(page, releases) });
  await t.open();
  // Laid out and drawn, or passed over as it is far from the view.
  const drawn = () => t.card.locator("article h3").evaluateAll((all) => all.map((e) => e.checkVisibility({ contentVisibilityAuto: true })));
  const first = await drawn();
  assert.equal(first.length, 100);
  assert.ok(first[0], "the newest");
  assert.ok(first.filter(Boolean).length <= 5, `${first.filter(Boolean).length} of them are drawn as the card opens`);
  // As a person gets there: each release is as tall as it is once it is near, so the end moves on until it is reached.
  const oldest = t.card.locator("article").last();
  await until(async () => {
    await t.card.evaluate((panel) => panel.scrollTo(0, panel.scrollHeight));
    return (await drawn()).at(-1)!;
  }, "the oldest drawn");
  assert.equal(await oldest.locator("h3").textContent(), "September 18, 2026");
  assert.deepEqual(t.errors, []);
  await t.context.close();
});

test("the card fits a laptop and a phone, light and dark, with no sideways scroll", ["STYLE", "drawn"], async () => {
  const long = "Donaudampfschifffahrtselektrizitaetenhauptbetriebswerkbauunterbeamtengesellschaft";
  for (const [width, height] of [[1280, 800], [400, 860], [320, 480]] as const)
    for (const colorScheme of ["light", "dark"] as const) {
      const t = await tab("/dusk/", { viewport: { width, height }, colorScheme });
      await t.open();
      await until(() => playing(t.video.nth(0)), "the clip playing");
      const at = (await t.card.boundingBox())!;
      const words = `${width} ${colorScheme}: ${JSON.stringify(at)}`;
      assert.ok(at.x >= 0 && at.y >= 0 && at.x + at.width <= width && at.y + at.height <= height, words);
      const wide = () => t.page.evaluate(() => [document.documentElement, ...document.querySelector("#nerd-releases")!.shadowRoot!.querySelectorAll("*")]
        .filter((e) => e.scrollWidth > e.clientWidth && e.clientWidth).map((e) => e.className || e.tagName));
      assert.deepEqual(await wide(), [], words);
      // The heading and Close stay as the notes are scrolled.
      const shots = process.env.CARD_SHOTS;
      const shoot = (name: string) => shots && t.page.screenshot({ path: join(shots, `${width}-${colorScheme}-${name}.png`) });
      await shoot("top");
      await t.card.getByText("Fixes").scrollIntoViewIfNeeded();
      const close = (await t.card.getByRole("button", { name: "Close" }).boundingBox())!;
      assert.ok(close.y >= at.y && close.y < at.y + 20, words);
      await shoot("fixes");
      await t.card.evaluate((panel) => panel.scrollTo(0, panel.scrollHeight));
      await shoot("end");
      await t.page.keyboard.press("Escape");
      await answers(t.page, [release(NEWEST, { features: [{ title: long, words: long }], also: [`**${long}**`] })]);
      await t.open();
      assert.deepEqual(await wide(), [], `${words}, with a long word`);
      await t.context.close();
    }
});

// What every page here runs on, so that a change to one runs every case: the pages, their list, Dusk's log and its clips,
// and the Playwright that opens them. nerd-releases.js is among them, but where releases.ts changed with it: what that
// touched says then what runs, and the first case that it is built of it.
const told = toldFrom(here);
const { run: runs, given } = chosen(cases, {
  files: [
    "nerd-releases.js", "tests/pages.mts", "examples/releases_page.rs", "examples/products.json", "examples/releases/dusk.json", "examples/releases/dusk",
    "../chrome/package.json", "../chrome/package-lock.json", "../chrome/ready.sh",
  ],
  declarations: ["doc", "address", "el"],
  helpers: ["cases", "test", "here", "browser", "until", "tab", "WAIT", "NEWEST", "NOTES", "KEPT"],
}, {
  dir: here,
  tests: "releases.test.mts",
  modules: ["releases.ts"],
  others: [...CARGO_TESTS, "record.ts", "record.test.mts"],
  // `playing`, by which a case waits for a clip to play, is what 7 of the 17 are written with.
  most: 0.42,
}, told.filter((file) => file !== "nerd-releases.js" || !told.includes("releases.ts")));

// Every case but the first opens a page.
if (cases.slice(1).some(([name]) => runs.has(name))) {
  before(async () => {
    ({ base, end } = await pages());
    browser = await launch();
  }, { timeout: 300_000 });
  after(async () => {
    await browser?.close();
    end?.();
  });
}
for (const [name, how, fn] of given) one(name, how, fn);
