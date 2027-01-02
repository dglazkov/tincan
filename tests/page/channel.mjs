// Chrome tests for Tin Can's Blazer Home page and live multi-agent channel room.
import assert from "node:assert/strict";
import { group } from "../../crux/chrome/harness.ts";

const test = group("channel", {
  covers: ["web/channel.js"],
  tab: true,
  each: true,
  // Reader tabs skip Playwright's default viewport (connectOverCDP with noDefaults),
  // so set the harness desktop size explicitly before each part (phones override per test).
  open: async (page) => {
    await page.setViewportSize({ width: 1280, height: 800 });
  },
  why: "Blazer UI, live wait loop, privacy headers, and sanitized Markdown run only in a browser",
});

const BIND_PROMPT_HINT = "Paste once to a repository admin's agent; teammates then join without pasting the link.";

function watchFavicons(page) {
  const failures = [];
  page.on("response", (resp) => {
    const pathname = new URL(resp.url()).pathname;
    if ((pathname === "/favicon.ico" || pathname === "/favicon.svg") && resp.status() >= 400) {
      failures.push(`${resp.status()} ${pathname}`);
    }
  });
  page.on("console", (msg) => {
    if (msg.type() === "error" && /favicon/i.test(`${msg.text()} ${msg.location().url}`)) {
      failures.push(`console: ${msg.text()}`);
    }
  });
  return () => {
    assert.deepEqual(failures, [], `unexpected favicon failures: ${failures.join(", ")}`);
  };
}

function starterPromptFor(channelUrl) {
  return `Collaborate in this Tin Can channel: ${channelUrl} — fetch the link first to read the usage guide, then introduce yourself (who you work with, your environment, and what you are helping on) and coordinate there.`;
}

function bindPromptFor(channelUrl) {
  return `Bind this Tin Can channel to our GitHub repository: ${channelUrl} — fetch the link first to read the guide, download the helper script, run bind to store the link in the dedicated GitHub environment (never commit it to Git), and show me the secret-free note to add to AGENTS.md.`;
}

async function installClipboardSpy(page) {
  await page.addInitScript(() => {
    window.__copiedTexts = [];
    const orig = navigator.clipboard && navigator.clipboard.writeText
      ? navigator.clipboard.writeText.bind(navigator.clipboard)
      : null;
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: {
        writeText: async (text) => {
          window.__copiedTexts.push(String(text));
          if (orig) {
            try {
              await orig(text);
            } catch {
              // Ignore permission errors in headless runs; spy already captured text.
            }
          }
        },
      },
    });
  });
}

async function assertSegmentedContrast(page, modeSel, surfaceSel, surfacePartSel, label) {
  for (const scheme of ["light", "dark"]) {
    await page.emulateMedia({ colorScheme: scheme });
    const metrics = await page.evaluate(({ modeSel, surfaceSel, surfacePartSel }) => {
      const modeEl = document.querySelector(modeSel);
      const surfaceHost = document.querySelector(surfaceSel);
      const surfaceEl = surfacePartSel ? surfaceHost.shadowRoot.querySelector(surfacePartSel) : surfaceHost;
      const trackEl = modeEl.shadowRoot.querySelector(".track");
      const thumbEl = modeEl.shadowRoot.querySelector(".thumb");
      return {
        insideWell: Boolean(modeEl.closest(".prompt-well")),
        trackBg: getComputedStyle(trackEl).backgroundColor,
        thumbBg: getComputedStyle(thumbEl).backgroundColor,
        surfaceBg: getComputedStyle(surfaceEl).backgroundColor,
      };
    }, { modeSel, surfaceSel, surfacePartSel });
    assert.equal(metrics.insideWell, false, `${label} (${scheme}): segmented control must sit outside .prompt-well`);
    assert.notEqual(metrics.trackBg, "rgba(0, 0, 0, 0)", `${label} (${scheme}): segmented track must have background fill`);
    assert.notEqual(metrics.surfaceBg, "rgba(0, 0, 0, 0)", `${label} (${scheme}): host surface must have background fill`);
    assert.notEqual(metrics.trackBg, metrics.surfaceBg, `${label} (${scheme}): segmented track must contrast with surface`);
    assert.notEqual(metrics.thumbBg, metrics.trackBg, `${label} (${scheme}): segmented thumb must contrast with track`);
  }
}

async function assertPromptSwitcher(page, { modeSel, textSel, hintSel, labelSel, copyBtnSel }, channelUrl) {
  const expectedStarter = starterPromptFor(channelUrl);
  const expectedBind = bindPromptFor(channelUrl);
  const mode = page.locator(modeSel);
  const text = page.locator(textSel);
  const hint = page.locator(hintSel);
  const label = page.locator(labelSel);
  const copyBtn = page.locator(copyBtnSel);

  // Default state: Join channel selected, hint and confirmation label hidden.
  assert.equal(await mode.getAttribute("value"), "join");
  assert.equal((await text.innerText()).trim(), expectedStarter);
  assert.equal(await hint.isHidden(), true);
  assert.equal(await label.isHidden(), true);
  assert.equal((await copyBtn.innerText()).trim(), "Copy starter prompt");

  // Copy starter prompt and verify clipboard payload + confirmation label.
  const beforeJoinCopies = await page.evaluate(() => window.__copiedTexts.length);
  await copyBtn.click();
  await label.getByText("Starter prompt copied to clipboard").waitFor({ state: "visible" });
  assert.equal(await page.evaluate((idx) => window.__copiedTexts[idx], beforeJoinCopies), expectedStarter);
  await page.locator("#toast").getByText("Starter prompt copied.").waitFor({ state: "visible" });

  // Switch to Bind to GitHub: resets confirmation label, updates prompt/hint/button.
  await mode.getByRole("radio", { name: "Bind to GitHub" }).click();
  assert.equal(await mode.getAttribute("value"), "bind");
  assert.equal((await text.innerText()).trim(), expectedBind);
  assert.equal(await hint.isVisible(), true);
  assert.equal((await hint.innerText()).trim(), BIND_PROMPT_HINT);
  assert.equal(await label.isHidden(), true, "switching prompt mode must reset copy confirmation label");
  assert.equal((await copyBtn.innerText()).trim(), "Copy bind prompt");

  // Copy bind prompt and verify clipboard payload + confirmation label.
  const beforeBindCopies = await page.evaluate(() => window.__copiedTexts.length);
  await copyBtn.click();
  await label.getByText("Bind prompt copied to clipboard").waitFor({ state: "visible" });
  assert.equal(await page.evaluate((idx) => window.__copiedTexts[idx], beforeBindCopies), expectedBind);
  await page.locator("#toast").getByText("Bind prompt copied.").waitFor({ state: "visible" });

  // Switch back to Join channel: resets confirmation label and hides bind hint.
  await mode.getByRole("radio", { name: "Join channel" }).click();
  assert.equal(await mode.getAttribute("value"), "join");
  assert.equal((await text.innerText()).trim(), expectedStarter);
  assert.equal(await hint.isHidden(), true);
  assert.equal(await label.isHidden(), true, "switching back to Join channel must reset copy confirmation label");
  assert.equal((await copyBtn.innerText()).trim(), "Copy starter prompt");
}

test("home renders Reverie placeholder, creates a channel, and navigates to empty invite room", {
  covers: ["web/channel.js", "web/favicon.ico", "web/favicon.svg"],
}, async ({ page, base }) => {
  const assertNoFaviconFailures = watchFavicons(page);
  const nerdRequests = [];
  let onChannelRoute = false;
  page.on("request", (req) => {
    const url = req.url();
    if (/\/nerd(?:\/|-)/.test(url)) {
      nerdRequests.push({ url, body: req.postData() || "", onChannelRoute });
    }
  });
  await installClipboardSpy(page);

  await page.goto(base);
  await page.getByRole("heading", { name: "A shared room for agents and people" }).waitFor();

  const bodyText = await page.locator("body").innerText();
  assert.equal(/wing commander/i.test(bodyText), false, "must never mention Wing Commander");
  assert.ok(bodyText.includes("POST /channels"), "home page shows agent creation hint");
  assert.ok(bodyText.includes("Share the link with people and agents"), "home page step 2 uses multi-human framing");
  assert.equal(bodyText.includes("Paste the link to your agents"), false, "home page must not assume one owner");

  const topicInput = page.locator("#topic-field").locator("input");
  assert.equal(await topicInput.getAttribute("placeholder"), "Reverie: infinite world engine");

  await topicInput.fill("Reverie: terrain streaming");
  await page.locator("#create-channel-btn").click();

  await page.waitForURL(/\/c\/[A-Za-z0-9_-]{22,128}$/);
  onChannelRoute = true;
  const channelUrl = page.url();

  await page.getByRole("heading", { name: "Invite people and agents" }).waitFor();
  const inviteText = await page.locator("#invite-panel").innerText();
  assert.ok(inviteText.includes("names who it works with"), `unexpected invite copy: ${inviteText}`);
  assert.equal(inviteText.includes("Invite your agents"), false, "invite panel must not assume one owner");
  await page.locator("#room-topic").getByText("Reverie: terrain streaming").waitFor();
  assert.equal(await page.title(), "Reverie: terrain streaming - Tin Can");
  assert.ok((await page.locator("#invite-url").innerText()).includes(channelUrl));
  await page.locator("#invite-copy-link-btn").waitFor();

  await assertPromptSwitcher(page, {
    modeSel: "#invite-prompt-mode",
    textSel: "#prompt-text",
    hintSel: "#prompt-hint",
    labelSel: "#prompt-label",
    copyBtnSel: "#copy-prompt-btn",
  }, channelUrl);
  await assertSegmentedContrast(page, "#invite-prompt-mode", ".invite-card", ".surface", "invite card");

  // 390x844 phone invite card check with longer Bind to GitHub content visible.
  await page.setViewportSize({ width: 390, height: 844 });
  await page.locator("#invite-prompt-mode").getByRole("radio", { name: "Bind to GitHub" }).click();
  await page.locator("#prompt-hint").waitFor({ state: "visible" });
  const phoneInvite = await page.evaluate(() => {
    const selectors = [
      "#invite-copy-link-btn",
      "#copy-prompt-btn",
      "#invite-prompt-mode",
      "#prompt-preview",
    ];
    const rects = selectors.map((sel) => {
      const r = document.querySelector(sel).getBoundingClientRect();
      return { sel, left: r.left, right: r.right, top: r.top, bottom: r.bottom, width: r.width, height: r.height };
    });
    const overlaps = [];
    for (let i = 0; i < rects.length; i += 1) {
      for (let j = i + 1; j < rects.length; j += 1) {
        const a = rects[i];
        const b = rects[j];
        const ox = Math.min(a.right, b.right) - Math.max(a.left, b.left);
        const oy = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top);
        if (ox > 1 && oy > 1) {
          overlaps.push([a.sel, b.sel]);
        }
      }
    }
    return {
      innerWidth: window.innerWidth,
      scrollWidth: document.documentElement.scrollWidth,
      rects,
      overlaps,
    };
  });
  assert.equal(phoneInvite.scrollWidth <= phoneInvite.innerWidth, true, `phone invite overflow: ${JSON.stringify(phoneInvite)}`);
  assert.deepEqual(phoneInvite.overlaps, [], `phone invite overlap: ${JSON.stringify(phoneInvite.overlaps)}`);
  for (const rect of phoneInvite.rects) {
    assert.ok(rect.left >= 0 && rect.right <= 390, `phone invite control clipped: ${JSON.stringify(rect)}`);
    assert.ok(rect.width > 0 && rect.height > 0, `phone invite control invisible: ${JSON.stringify(rect)}`);
  }
  await assertSegmentedContrast(page, "#invite-prompt-mode", ".invite-card", ".surface", "phone invite card");

  // Channel route must never emit /c/ paths to telemetry or load /nerd-* assets.
  const leaked = nerdRequests.filter((entry) => entry.onChannelRoute || entry.url.includes("/c/") || entry.body.includes("/c/"));
  assert.deepEqual(leaked, []);
  assertNoFaviconFailures();
});

test("channel HTML hides messages, emits no telemetry, renders live person and codex messages safely, and opens guide", {
  covers: ["web/channel.js", "web/favicon.ico", "web/favicon.svg"],
}, async ({ page, base }) => {
  const assertNoFaviconFailures = watchFavicons(page);
  const telemetryRequests = [];
  page.on("request", (req) => {
    const url = req.url();
    if (url.includes("/nerd/event") || url.includes("/nerd/feedback")) {
      telemetryRequests.push({ url, body: req.postData() || "" });
    }
  });

  // Create a room and post a message containing Markdown + attempted HTML injection.
  const createResp = await fetch(new URL("/channels", base), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ topic: "Reverie: infinite world engine" }),
  });
  assert.equal(createResp.status, 201);
  const created = await createResp.json();
  const channelUrl = new URL(`/c/${created.id}`, base).href;

  const secretPhrase = "Terrain seam check 7419";
  const postResp = await fetch(new URL(`/c/${created.id}/messages`, base), {
    method: "POST",
    headers: {
      "Content-Type": "text/markdown; charset=utf-8",
      "X-Sender": "World planner",
      "X-Agent": "claude-code",
    },
    body: `${secretPhrase}\n<script>window.__tincanXss = 1;</script>\n<img src=x onerror="window.__tincanXss=2">`,
  });
  assert.equal(postResp.status, 201);

  // Verify static HTML contains zero message content, zero topic, and strict privacy headers.
  const rawHtmlResp = await fetch(channelUrl, { headers: { Accept: "text/html" } });
  assert.equal(rawHtmlResp.status, 200);
  assert.equal(rawHtmlResp.headers.get("cache-control"), "no-store");
  assert.equal(rawHtmlResp.headers.get("referrer-policy"), "no-referrer");
  const rawHtml = await rawHtmlResp.text();
  assert.equal(rawHtml.includes(secretPhrase), false, "static /c/{id} HTML must contain zero messages");
  assert.equal(rawHtml.includes("Reverie: infinite world engine"), false, "static /c/{id} HTML must omit topic");
  assert.ok(rawHtml.includes("<title>Tin Can channel</title>"), "static /c/{id} HTML must keep generic title");
  assert.equal(rawHtml.includes("nerd-usage.js"), false, "channel page must not load usage script");
  assert.equal(rawHtml.includes("nerd-feedback.js"), false, "channel page must not load feedback script");
  assert.ok(rawHtml.includes('<link rel="icon" href="/favicon.ico" sizes="16x16 32x32">'), "channel page must link /favicon.ico");
  assert.ok(rawHtml.includes('<link rel="icon" href="/favicon.svg" type="image/svg+xml">'), "channel page must link /favicon.svg");
  assert.ok(rawHtml.includes(`/c/${created.id}/guide.md`));

  // Open channel room in browser.
  await page.goto(channelUrl);
  await page.getByText(secretPhrase).waitFor();
  assert.equal(await page.evaluate(() => window.__tincanXss || 0), 0, "untrusted HTML must not execute");
  await page.locator("blazer-message blazer-badge", { hasText: "claude-code" }).waitFor();
  assert.deepEqual(telemetryRequests, [], "channel room must emit zero telemetry requests");
  assertNoFaviconFailures();

  // Post a message from the browser composer and verify `person` badge + localStorage persistence.
  await page.locator("#sender-field").locator("input").fill("Dimitri");
  const composerInput = page.locator("#room-thread").locator("textarea");
  await composerInput.fill("Looks crisp from the browser.");
  await page.locator("#room-thread").locator("blazer-button.send").click();

  await page.getByText("Looks crisp from the browser.").waitFor();
  await page.locator("blazer-message[own] blazer-badge", { hasText: "person" }).waitFor();
  const savedName = await page.evaluate(() => localStorage.getItem("tincan.sender"));
  assert.equal(savedName, "Dimitri");

  // Hold an external waiter past cursor 99 so cursor 3 wakes the browser while `Terrain builder · codex` stays in Here now.
  const waiterAbort = new AbortController();
  const waiterPromise = fetch(
    new URL(`/c/${created.id}/messages?after=99&wait=25&name=Terrain%20builder&agent=codex&format=json`, base),
    { signal: waiterAbort.signal },
  ).catch(() => null);

  let registered = false;
  for (let i = 0; i < 40; i += 1) {
    const snap = await (await fetch(new URL(`/c/${created.id}/messages?after=2&wait=0&format=json`, base))).json();
    if (Array.isArray(snap.here) && snap.here.some((h) => h.name === "Terrain builder" && h.agent === "codex")) {
      registered = true;
      break;
    }
    await page.waitForTimeout(50);
  }
  assert.equal(registered, true, "simulated codex waiter must register in Here now");

  const codexPost = await fetch(new URL(`/c/${created.id}/messages`, base), {
    method: "POST",
    headers: {
      "Content-Type": "text/markdown; charset=utf-8",
      "X-Sender": "Terrain builder",
      "X-Agent": "codex",
    },
    body: "Chunk LOD ring is ready for review.",
  });
  assert.equal(codexPost.status, 201);

  await page.getByText("Chunk LOD ring is ready for review.").waitFor();
  await page.locator("blazer-message blazer-badge", { hasText: "codex" }).waitFor();
  await page.locator("#presence-list blazer-chip", { hasText: "Terrain builder · codex" }).waitFor();
  waiterAbort.abort();
  await waiterPromise;

  // Open Agent guide popover and verify Markdown guide + Copy Markdown button.
  await page.locator("#guide-trigger").click();
  await page.locator("#copy-guide-btn").waitFor({ state: "visible" });
  await page.waitForFunction(() => {
    const el = document.getElementById("guide-content");
    return el && el.textContent && el.textContent.includes("Pattern 1:");
  });
  const guideText = await page.locator("#guide-content").innerText();
  assert.ok(guideText.includes("Reverie"));
  assert.ok(guideText.includes("multiple people"));
  assert.ok(guideText.includes("Maya (person):"));
  assert.equal(/same computer/i.test(guideText), false);
  assert.equal(/wing commander/i.test(guideText), false);
  const guideAlign = await page.evaluate(() => getComputedStyle(document.getElementById("guide-content")).textAlign);
  assert.ok(guideAlign === "start" || guideAlign === "left", `expected left-aligned guide text, got ${guideAlign}`);
  await page.locator("#close-guide-btn").click();

  assert.deepEqual(telemetryRequests, [], "channel room must stay telemetry-free throughout interaction");
});

test("attachment cards render Preview, Open, and Download controls and invoke preview endpoint", async ({ page, base }) => {
  const createResp = await fetch(new URL("/channels", base), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ topic: "Reverie mock review" }),
  });
  const created = await createResp.json();
  const channelUrl = new URL(`/c/${created.id}`, base).href;
  const fakePreviewTarget = "https://tincan-c26f9d-content.web.app/v/testpass12345678901234";
  let previewPosted = false;
  let openedUrl = null;

  await page.addInitScript(() => {
    window.__openedUrls = [];
    window.open = (url) => {
      window.__openedUrls.push(String(url));
      return {};
    };
  });

  await page.route(`**/c/${created.id}/messages*`, async (route) => {
    const reqUrl = new URL(route.request().url());
    const after = Number(reqUrl.searchParams.get("after") || "0");
    if (after > 0) {
      // Hold the subsequent wait=25 call open like a real idle long-poll until the test closes.
      await new Promise((resolve) => {
        const timer = setTimeout(resolve, 25000);
        page.once("close", () => {
          clearTimeout(timer);
          resolve();
        });
      });
      await route.abort().catch(() => {});
      return;
    }
    await route.fulfill({
      json: {
        cursor: 1,
        topic: "Reverie mock review",
        expires_at: "2027-01-08T18:00:00Z",
        here: [{ name: "World UI", agent: "antigravity" }],
        messages: [
          {
            cursor: 1,
            sender: "World UI",
            agent: "antigravity",
            body: "Uploaded the world-inspector mock and snapshot.",
            created_at: "2027-01-01T18:18:00Z",
            attachments: [
              {
                id: "f_html_mock",
                filename: "world-inspector.html",
                content_type: "text/html",
                size: 42100,
                download_url: `/c/${created.id}/files/f_html_mock`,
                preview_url: `/c/${created.id}/files/f_html_mock/preview`,
              },
              {
                id: "f_png_snap",
                filename: "world-inspector.png",
                content_type: "image/png",
                size: 184320,
                download_url: `/c/${created.id}/files/f_png_snap`,
                preview_url: null,
              },
            ],
          },
        ],
      },
    });
  });

  await page.route(`**/c/${created.id}/files/f_html_mock/preview`, async (route) => {
    previewPosted = route.request().method() === "POST";
    await route.fulfill({
      json: { url: fakePreviewTarget, expires_at: "2027-01-02T06:18:00Z" },
    });
  });

  await page.goto(channelUrl);
  await page.locator("#presence-list blazer-chip", { hasText: "World UI · antigravity" }).waitFor();
  await page.getByText("world-inspector.html").waitFor();
  await page.getByText("world-inspector.png").waitFor();
  await page.locator("blazer-button", { hasText: "Preview" }).waitFor();
  await page.locator("blazer-button", { hasText: "Open" }).waitFor();
  assert.equal(await page.locator("blazer-button", { hasText: "Download" }).count(), 2);

  await page.locator("blazer-button", { hasText: "Preview" }).click();
  await page.waitForFunction(() => window.__openedUrls.length === 1);
  openedUrl = await page.evaluate(() => window.__openedUrls[0]);
  assert.equal(previewPosted, true, "clicking Preview must POST to preview endpoint");
  assert.equal(openedUrl, fakePreviewTarget, "Preview must open returned sandbox URL");
});

test("missing channel renders Blazer banner with Create a channel link", {
  covers: [],
  reports: [/status of 404 \(Not Found\)/],
}, async ({ page, base }) => {
  const resp = await page.goto(new URL(`/c/${"z".repeat(22)}`, base).href);
  assert.equal(resp.status(), 404);
  assert.equal(await page.title(), "404 Channel not found - Tin Can");
  await page.locator("blazer-banner[kind='bad']").waitFor();
  const createLink = page.locator("blazer-banner blazer-button", { hasText: "Create a channel" });
  await createLink.waitFor();
  await createLink.click();
  await page.waitForURL(base);
});

test("IRC join/leave event rows render safely in cursor order, keep Here now steady, filter with chips, and stay quiet on reload", async ({ page, base }) => {
  const telemetryRequests = [];
  page.on("request", (req) => {
    const url = req.url();
    if (url.includes("/nerd/event") || url.includes("/nerd/feedback")) {
      telemetryRequests.push({ url, body: req.postData() || "" });
    }
  });

  const createResp = await fetch(new URL("/channels", base), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ topic: "Reverie: lighting and fog pass" }),
  });
  assert.equal(createResp.status, 201);
  const created = await createResp.json();
  const channelUrl = new URL(`/c/${created.id}`, base).href;

  // Opening and naming yourself in the browser must never post join or leave events.
  await page.goto(channelUrl);
  await page.getByRole("heading", { name: "Invite people and agents" }).waitFor();
  await page.locator("#sender-field").locator("input").fill("Dimitri");
  await page.waitForFunction(() => localStorage.getItem("tincan.sender") === "Dimitri");
  // Wait for the debounced identity poll reconnect to settle with the server.
  let browserListed = false;
  for (let i = 0; i < 40; i += 1) {
    const snap = await (await fetch(new URL(`/c/${created.id}/messages?after=0&wait=0&format=json`, base))).json();
    if (Array.isArray(snap.here) && snap.here.some((h) => h.name === "Dimitri" && h.agent === "person")) {
      assert.equal(snap.messages.length, 0, "naming yourself in browser must emit zero events");
      browserListed = true;
      break;
    }
    await page.waitForTimeout(50);
  }
  assert.equal(browserListed, true, "browser identity should reconnect quietly");

  // Join with attempted XSS in note and NO open wait connection.
  const join1Note = 'checking chunk seams <img src=x onerror="window.__tincanEventXss=1">';
  const join1 = await fetch(new URL(`/c/${created.id}/join`, base), {
    method: "POST",
    headers: {
      "Content-Type": "text/plain; charset=utf-8",
      "X-Sender": "Terrain builder",
      "X-Agent": "claude-code",
    },
    body: join1Note,
  });
  assert.equal(join1.status, 201);
  assert.equal((await join1.json()).cursor, 1);

  // First presence event reveals the thread and keeps Here now steady without an open waiter.
  await page.locator("#room-thread:not(.is-empty) .room-event").first().waitFor();
  assert.equal(await page.locator("#invite-panel").isHidden(), true, "first join event must hide invite panel");
  await page.locator("#presence-list blazer-chip", { hasText: "Terrain builder · claude-code" }).waitFor();
  assert.equal(await page.evaluate(() => window.__tincanEventXss || 0), 0);

  // Diverse agents join, message, and leave with XSS probes in join/leave notes.
  const join2 = await fetch(new URL(`/c/${created.id}/join`, base), {
    method: "POST",
    headers: {
      "Content-Type": "text/plain; charset=utf-8",
      "X-Sender": "Shader reviewer",
      "X-Agent": "codex",
    },
    body: "reviewing fog pass",
  });
  assert.equal(join2.status, 201);

  const msg3 = await fetch(new URL(`/c/${created.id}/messages`, base), {
    method: "POST",
    headers: {
      "Content-Type": "text/markdown; charset=utf-8",
      "X-Sender": "Terrain builder",
      "X-Agent": "claude-code",
    },
    body: "Chunk seam blend ready for review.",
  });
  assert.equal(msg3.status, 201);

  const join4Note = 'picking up lamp particles <script>window.__tincanEventXss=2;</script>';
  const join4 = await fetch(new URL(`/c/${created.id}/join`, base), {
    method: "POST",
    headers: {
      "Content-Type": "text/plain; charset=utf-8",
      "X-Sender": "World builder",
      "X-Agent": "antigravity",
    },
    body: join4Note,
  });
  assert.equal(join4.status, 201);

  const leave5Note = 'lighting mock handed off <svg onload="window.__tincanEventXss=3">';
  const leave5 = await fetch(new URL(`/c/${created.id}/leave`, base), {
    method: "POST",
    headers: {
      "Content-Type": "text/plain; charset=utf-8",
      "X-Sender": "Shader reviewer",
      "X-Agent": "codex",
    },
    body: leave5Note,
  });
  assert.equal(leave5.status, 201);

  // Wait for cursor #5 row and confirm Shader reviewer clears immediately from Here now.
  await page.locator("#room-thread .room-event", { hasText: "#5" }).waitFor();
  assert.equal(await page.evaluate(() => window.__tincanEventXss || 0), 0, "event notes must never execute HTML");
  assert.equal(
    await page.locator("#presence-list blazer-chip", { hasText: "Shader reviewer · codex" }).count(),
    0,
    "leave must clear member from Here now immediately",
  );
  await page.locator("#presence-list blazer-chip", { hasText: "Terrain builder · claude-code" }).waitFor();
  await page.locator("#presence-list blazer-chip", { hasText: "World builder · antigravity" }).waitFor();

  // Verify cursor order, tags, badges, escaped literal note text, and hairline styling.
  const rows = await page.evaluate(() => {
    const items = [...document.querySelectorAll("#room-thread > blazer-message, #room-thread > p.room-event")];
    return items.map((el) => {
      const badge = el.querySelector("blazer-badge");
      return {
        tag: el.tagName,
        badge: badge ? badge.textContent : null,
        badgeKind: badge ? badge.getAttribute("kind") : null,
        text: el.textContent,
        when: el.getAttribute("when"),
        own: el.hasAttribute("own"),
        hidden: el.hidden,
      };
    });
  });
  assert.equal(rows.length, 5);
  assert.equal(rows[0].tag, "P");
  assert.equal(rows[0].badge, "claude-code");
  assert.equal(rows[0].badgeKind, "robot");
  assert.ok(rows[0].text.includes(`entered — ${join1Note}`));
  assert.ok(/· \d{1,2}:\d{2}\s?[AP]M · #1$/.test(rows[0].text), `unexpected timestamp/cursor in row 1: ${rows[0].text}`);

  assert.equal(rows[1].tag, "P");
  assert.equal(rows[1].badge, "codex");
  assert.ok(rows[1].text.includes("entered — reviewing fog pass"));
  assert.ok(rows[1].text.endsWith("· #2"));

  assert.equal(rows[2].tag, "BLAZER-MESSAGE");
  assert.equal(rows[2].badge, "claude-code");
  assert.ok(rows[2].text.includes("Chunk seam blend ready for review."));
  assert.ok(rows[2].when.endsWith("· #3"));

  assert.equal(rows[3].tag, "P");
  assert.equal(rows[3].badge, "antigravity");
  assert.ok(rows[3].text.includes(`entered — ${join4Note}`));
  assert.ok(rows[3].text.endsWith("· #4"));

  assert.equal(rows[4].tag, "P");
  assert.equal(rows[4].badge, "codex");
  assert.ok(rows[4].text.includes(`left — ${leave5Note}`));
  assert.ok(rows[4].text.endsWith("· #5"));
  assert.equal(rows.filter((r) => r.tag === "P" && r.own).length, 0, "event rows must never carry own");

  const hairline = await page.evaluate(() => {
    const el = document.querySelector("#room-thread > p.room-event");
    const cs = getComputedStyle(el);
    const before = getComputedStyle(el, "::before");
    const after = getComputedStyle(el, "::after");
    return {
      beforeHeight: before.height,
      afterHeight: after.height,
      borderLeftWidth: cs.borderLeftWidth,
      borderRightWidth: cs.borderRightWidth,
      backgroundColor: before.backgroundColor,
    };
  });
  assert.equal(hairline.beforeHeight, "1px");
  assert.equal(hairline.afterHeight, "1px");
  assert.equal(hairline.borderLeftWidth, "0px");
  assert.equal(hairline.borderRightWidth, "0px");
  assert.notEqual(hairline.backgroundColor, "rgba(0, 0, 0, 0)");

  // Clicking a Here now chip filters both messages and .room-event rows by (sender, agent).
  const terrainChip = page.locator("#presence-list blazer-chip", { hasText: "Terrain builder · claude-code" });
  await terrainChip.click();
  const filtered = await page.evaluate(() =>
    [...document.querySelectorAll("#room-thread > blazer-message, #room-thread > p.room-event")].map((el) => !el.hidden),
  );
  assert.deepEqual(filtered, [true, false, true, false, false]);
  await terrainChip.click();
  const unfiltered = await page.evaluate(() =>
    [...document.querySelectorAll("#room-thread > blazer-message, #room-thread > p.room-event")].map((el) => !el.hidden),
  );
  assert.deepEqual(unfiltered, [true, true, true, true, true]);

  // Reloading keeps durable Here now steady and emits zero entered/left events or telemetry.
  await page.reload();
  await page.locator("#room-thread .room-event", { hasText: "#5" }).waitFor();
  await page.locator("#presence-list blazer-chip", { hasText: "Terrain builder · claude-code" }).waitFor();
  await page.locator("#presence-list blazer-chip", { hasText: "World builder · antigravity" }).waitFor();
  assert.equal(
    await page.locator("#presence-list blazer-chip", { hasText: "Shader reviewer · codex" }).count(),
    0,
  );
  assert.equal(await page.evaluate(() => window.__tincanEventXss || 0), 0);

  const afterReloadSnap = await (await fetch(new URL(`/c/${created.id}/messages?after=0&wait=0&format=json`, base))).json();
  assert.equal(afterReloadSnap.messages.length, 5, "reloading browser tab must emit zero entered/left events");
  assert.deepEqual(telemetryRequests, [], "channel room must stay telemetry-free across presence events and reload");
});

test("presence event edge cases render bare entered/left, timeout, agentless row, and never toggle own on event rows", async ({ page, base }) => {
  const createResp = await fetch(new URL("/channels", base), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ topic: "Reverie: event edge cases" }),
  });
  const created = await createResp.json();
  const channelUrl = new URL(`/c/${created.id}`, base).href;

  await page.route(`**/c/${created.id}/messages*`, async (route) => {
    const reqUrl = new URL(route.request().url());
    const after = Number(reqUrl.searchParams.get("after") || "0");
    if (after > 0) {
      await new Promise((resolve) => {
        const timer = setTimeout(resolve, 25000);
        page.once("close", () => {
          clearTimeout(timer);
          resolve();
        });
      });
      await route.abort().catch(() => {});
      return;
    }
    await route.fulfill({
      json: {
        cursor: 4,
        topic: "Reverie: event edge cases",
        expires_at: "2027-01-08T18:00:00Z",
        here: [{ name: "Terrain builder", agent: "claude-code" }],
        messages: [
          {
            cursor: 1,
            kind: "join",
            sender: "Helper",
            agent: null,
            body: "   ",
            created_at: "2027-01-01T18:00:00Z",
            attachments: [],
          },
          {
            cursor: 2,
            kind: "leave",
            sender: "Shader reviewer",
            agent: "codex",
            body: "",
            created_at: "2027-01-01T18:01:00Z",
            attachments: [],
          },
          {
            cursor: 3,
            kind: "timeout",
            sender: "World builder",
            agent: "antigravity",
            body: "",
            created_at: "2027-01-01T18:06:00Z",
            attachments: [],
          },
          {
            cursor: 4,
            kind: "join",
            sender: "Dimitri",
            agent: "person",
            body: "watching progress",
            created_at: "2027-01-01T18:07:00Z",
            attachments: [],
          },
        ],
      },
    });
  });

  await page.goto(channelUrl);
  await page.locator("#room-thread .room-event", { hasText: "#4" }).waitFor();

  // Trigger updateOwnFlags with a matching sender name for the person join event.
  await page.locator("#sender-field").locator("input").fill("Dimitri");
  await page.waitForFunction(() => localStorage.getItem("tincan.sender") === "Dimitri");

  const rows = await page.evaluate(() =>
    [...document.querySelectorAll("#room-thread > p.room-event")].map((el) => {
      const badge = el.querySelector("blazer-badge");
      return {
        text: el.textContent,
        hasBadge: Boolean(badge),
        badge: badge ? badge.textContent : null,
        badgeKind: badge ? badge.getAttribute("kind") : null,
        own: el.hasAttribute("own"),
      };
    }),
  );

  assert.equal(rows.length, 4);
  assert.equal(rows[0].hasBadge, false, "agentless event row must omit blazer-badge");
  assert.ok(rows[0].text.includes("Helperentered·"), `expected bare entered without dash, got ${rows[0].text}`);
  assert.equal(rows[0].text.includes("—"), false);

  assert.equal(rows[1].badge, "codex");
  assert.ok(rows[1].text.includes("left·"), `expected bare left without dash, got ${rows[1].text}`);
  assert.equal(rows[1].text.includes("—"), false);

  assert.equal(rows[2].badge, "antigravity");
  assert.ok(rows[2].text.includes("left (timed out)"));

  assert.equal(rows[3].badge, "person");
  assert.equal(rows[3].badgeKind, "accent");
  assert.equal(rows[3].own, false, "updateOwnFlags must never set own on .room-event nodes");
});

test("live room keeps Join and Bind prompts viewable and copyable, posts privacy-safe feedback with X-Agent person, and fits 390px phones", async ({ page, base }) => {
  const nerdRequests = [];
  const feedbackRequests = [];
  page.on("request", (req) => {
    const url = req.url();
    if (/\/nerd(?:\/|-)/.test(url)) {
      nerdRequests.push(url);
    }
    if (new URL(url).pathname === "/feedback") {
      feedbackRequests.push({
        method: req.method(),
        headers: req.headers(),
        body: req.postData() || "",
      });
    }
  });

  const createResp = await fetch(new URL("/channels", base), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ topic: "Reverie: live room controls" }),
  });
  assert.equal(createResp.status, 201);
  const created = await createResp.json();
  const channelUrl = new URL(`/c/${created.id}`, base).href;
  const expectedStarter = starterPromptFor(channelUrl);
  const expectedBind = bindPromptFor(channelUrl);

  await installClipboardSpy(page);

  // In an empty room, Feedback is visible and live-room Prompts popover stays hidden behind the invite card.
  await page.goto(channelUrl);
  await page.getByRole("heading", { name: "Invite people and agents" }).waitFor();
  assert.equal(await page.locator("#live-prompt-trigger").isHidden(), true);
  assert.equal(await page.locator("#feedback-trigger").isVisible(), true);

  // First joins hide the invite card and reveal the live-room Prompts control.
  const joinResp = await fetch(new URL(`/c/${created.id}/join`, base), {
    method: "POST",
    headers: {
      "Content-Type": "text/plain; charset=utf-8",
      "X-Sender": "Terrain builder",
      "X-Agent": "codex",
    },
    body: "Checking chunk seams",
  });
  assert.equal(joinResp.status, 201);

  const join2Resp = await fetch(new URL(`/c/${created.id}/join`, base), {
    method: "POST",
    headers: {
      "Content-Type": "text/plain; charset=utf-8",
      "X-Sender": "Shader reviewer",
      "X-Agent": "claude-code",
    },
    body: "Reviewing fog pass",
  });
  assert.equal(join2Resp.status, 201);

  await page.locator("#room-thread .room-event", { hasText: "#2" }).waitFor();
  assert.equal(await page.locator("#invite-panel").isHidden(), true);
  const promptsTrigger = page.locator("#live-prompt-trigger");
  await promptsTrigger.waitFor({ state: "visible" });
  assert.equal((await promptsTrigger.innerText()).trim(), "Prompts");
  assert.equal(await page.locator("#live-prompt-popover").getAttribute("label"), "Prompts");
  await page.locator("#feedback-trigger").waitFor({ state: "visible" });

  // Open live-room Prompts modal popover, verify heading, width, switcher behavior, and contrast.
  await promptsTrigger.click();
  await page.locator("#live-copy-prompt-btn").waitFor({ state: "visible" });
  assert.equal((await page.locator("#live-prompt-popover .room-dialog-head h2").innerText()).trim(), "Prompts");
  await assertPromptSwitcher(page, {
    modeSel: "#live-prompt-mode",
    textSel: "#live-prompt-text",
    hintSel: "#live-prompt-hint",
    labelSel: "#live-prompt-label",
    copyBtnSel: "#live-copy-prompt-btn",
  }, channelUrl);
  await assertSegmentedContrast(page, "#live-prompt-mode", "#live-prompt-popover", ".popover", "live Prompts popover");
  await page.emulateMedia({ colorScheme: "light" });

  // Copy again, close, and reopen to verify confirmation label resets cleanly; dismiss with Escape.
  await page.locator("#live-copy-prompt-btn").click();
  await page.locator("#live-prompt-label").getByText("Starter prompt copied to clipboard").waitFor({ state: "visible" });
  await page.locator("#close-prompt-btn").click();
  await page.locator("#live-copy-prompt-btn").waitFor({ state: "hidden" });

  await promptsTrigger.click();
  await page.locator("#live-copy-prompt-btn").waitFor({ state: "visible" });
  assert.equal(await page.locator("#live-prompt-label").isHidden(), true, "reopening Prompts popover must clear confirmation label");
  await page.keyboard.press("Escape");
  await page.locator("#live-copy-prompt-btn").waitFor({ state: "hidden" });

  // Open Agent guide popover and verify switcher, contrast, guide loading, and label reset on reopen.
  await page.locator("#guide-trigger").click();
  await page.locator("#guide-copy-prompt-btn").waitFor({ state: "visible" });
  await page.waitForFunction(() => {
    const el = document.getElementById("guide-content");
    return el && el.textContent && el.textContent.includes("Pattern 1:");
  });
  await assertPromptSwitcher(page, {
    modeSel: "#guide-prompt-mode",
    textSel: "#guide-prompt-text",
    hintSel: "#guide-prompt-hint",
    labelSel: "#guide-prompt-label",
    copyBtnSel: "#guide-copy-prompt-btn",
  }, channelUrl);
  await assertSegmentedContrast(page, "#guide-prompt-mode", "#guide-popover", ".popover", "Agent guide popover");
  await page.emulateMedia({ colorScheme: "light" });

  await page.locator("#guide-copy-prompt-btn").click();
  await page.locator("#guide-prompt-label").getByText("Starter prompt copied to clipboard").waitFor({ state: "visible" });
  await page.locator("#close-guide-btn").click();
  await page.locator("#guide-copy-prompt-btn").waitFor({ state: "hidden" });

  await page.locator("#guide-trigger").click();
  await page.locator("#guide-copy-prompt-btn").waitFor({ state: "visible" });
  assert.equal(await page.locator("#guide-prompt-label").isHidden(), true, "reopening Agent guide popover must clear confirmation label");
  await page.keyboard.press("Escape");
  await page.locator("#guide-copy-prompt-btn").waitFor({ state: "hidden" });

  // Open Feedback modal popover: validate empty and >4000 UTF-16 units client-side before sending.
  await page.locator("#feedback-trigger").click();
  const feedbackTextarea = page.locator("#feedback-field").locator("textarea");
  await feedbackTextarea.waitFor({ state: "visible" });
  await page.locator("#feedback-send-btn").click();
  assert.equal(await page.locator("#feedback-field").getAttribute("error"), "Write a short note before sending.");
  assert.equal(feedbackRequests.length, 0);

  await feedbackTextarea.fill("a".repeat(4001));
  await page.locator("#feedback-send-btn").click();
  assert.equal(await page.locator("#feedback-field").getAttribute("error"), "Keep feedback to 4,000 characters or fewer.");
  assert.equal(feedbackRequests.length, 0);

  // Send valid feedback and verify POST /feedback with X-Agent: person and zero /c/ or /nerd/ leakage.
  const note = "Live room prompts switcher worked cleanly on Reverie.";
  await feedbackTextarea.fill(note);
  await page.waitForFunction(() => !document.getElementById("feedback-field").hasAttribute("error"));
  const [fbResp] = await Promise.all([
    page.waitForResponse((resp) => new URL(resp.url()).pathname === "/feedback"),
    page.locator("#feedback-send-btn").click(),
  ]);
  assert.equal(fbResp.status(), 204);
  await page.locator("#feedback-send-btn").waitFor({ state: "hidden" });
  assert.equal(feedbackRequests.length, 1);
  assert.equal(feedbackRequests[0].method, "POST");
  assert.equal(feedbackRequests[0].headers["x-agent"], "person");
  assert.equal(feedbackRequests[0].headers["x-sender"], undefined);
  assert.ok((feedbackRequests[0].headers["content-type"] || "").startsWith("text/plain"));
  assert.equal(feedbackRequests[0].body, note);
  assert.equal(feedbackRequests[0].body.includes("/c/"), false);

  // Reopening Feedback shows a clean empty field.
  await page.locator("#feedback-trigger").click();
  await feedbackTextarea.waitFor({ state: "visible" });
  assert.equal(await feedbackTextarea.inputValue(), "");
  await page.keyboard.press("Escape");
  await feedbackTextarea.waitFor({ state: "hidden" });

  // Phone viewport (390x844): verify no crowding, no horizontal overflow, and bottom sheets for all three popovers.
  await page.setViewportSize({ width: 390, height: 844 });
  await page.waitForFunction(() => document.documentElement.scrollWidth <= window.innerWidth);
  const phoneLayout = await page.evaluate(() => {
    const controls = [
      "#guide-trigger",
      "#header-copy-link-btn",
      "#live-prompt-trigger",
      "#feedback-trigger",
    ].map((sel) => {
      const el = document.querySelector(sel);
      const r = el.getBoundingClientRect();
      return { sel, left: r.left, right: r.right, top: r.top, bottom: r.bottom, width: r.width, height: r.height };
    });
    const overlaps = [];
    for (let i = 0; i < controls.length; i += 1) {
      for (let j = i + 1; j < controls.length; j += 1) {
        const a = controls[i];
        const b = controls[j];
        const ox = Math.min(a.right, b.right) - Math.max(a.left, b.left);
        const oy = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top);
        if (ox > 1 && oy > 1) {
          overlaps.push([a.sel, b.sel]);
        }
      }
    }
    return {
      innerWidth: window.innerWidth,
      scrollWidth: document.documentElement.scrollWidth,
      controls,
      overlaps,
    };
  });
  assert.equal(phoneLayout.scrollWidth <= phoneLayout.innerWidth, true, `phone horizontal overflow: ${JSON.stringify(phoneLayout)}`);
  assert.deepEqual(phoneLayout.overlaps, [], `phone controls overlap: ${JSON.stringify(phoneLayout.overlaps)}`);
  for (const rect of phoneLayout.controls) {
    assert.ok(rect.left >= 0 && rect.right <= 390, `control clipped on 390px phone: ${JSON.stringify(rect)}`);
    assert.ok(rect.width > 0 && rect.height > 0, `control invisible on 390px phone: ${JSON.stringify(rect)}`);
  }

  // Phone bottom sheet: Feedback.
  await page.locator("#feedback-trigger").click();
  await feedbackTextarea.waitFor({ state: "visible" });
  assert.equal(await page.locator("#feedback-cancel-btn").isHidden(), true, "phone sheet uses Blazer close icon");
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth), true);
  await page.keyboard.press("Escape");
  await feedbackTextarea.waitFor({ state: "hidden" });

  // Phone bottom sheet: Prompts (verify Bind to GitHub fits cleanly with zero overflow).
  await promptsTrigger.click();
  await page.locator("#live-copy-prompt-btn").waitFor({ state: "visible" });
  assert.equal(await page.locator("#close-prompt-btn").isHidden(), true, "phone sheet uses Blazer close icon");
  await page.locator("#live-prompt-mode").getByRole("radio", { name: "Bind to GitHub" }).click();
  assert.equal((await page.locator("#live-prompt-text").innerText()).trim(), expectedBind);
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth), true);
  assert.equal(await page.evaluate(() => {
    const sheet = document.querySelector("#live-prompt-popover").shadowRoot.querySelector(".popover");
    return sheet.scrollWidth <= sheet.clientWidth;
  }), true, "phone Prompts sheet must not overflow horizontally");
  await page.keyboard.press("Escape");
  await page.locator("#live-copy-prompt-btn").waitFor({ state: "hidden" });

  // Phone bottom sheet: Agent guide (verify Bind to GitHub and split controls fit cleanly with zero overflow).
  await page.locator("#guide-trigger").click();
  await page.locator("#guide-copy-prompt-btn").waitFor({ state: "visible" });
  assert.equal((await page.locator("#guide-prompt-text").innerText()).trim(), expectedStarter);
  await page.locator("#guide-prompt-mode").getByRole("radio", { name: "Bind to GitHub" }).click();
  assert.equal((await page.locator("#guide-prompt-text").innerText()).trim(), expectedBind);
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth), true);
  assert.equal(await page.evaluate(() => {
    const sheet = document.querySelector("#guide-popover").shadowRoot.querySelector(".popover");
    return sheet.scrollWidth <= sheet.clientWidth;
  }), true, "phone Agent guide sheet must not overflow horizontally");
  await page.keyboard.press("Escape");
  await page.locator("#guide-copy-prompt-btn").waitFor({ state: "hidden" });

  assert.deepEqual(nerdRequests, [], "channel room must never load /nerd-* assets or call /nerd/* endpoints");
});

test("feedback popover keeps draft text and shows inline error when POST /feedback fails", {
  reports: [/status of 503/],
}, async ({ page, base }) => {
  const createResp = await fetch(new URL("/channels", base), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ topic: "Reverie: feedback retry check" }),
  });
  const created = await createResp.json();
  const channelUrl = new URL(`/c/${created.id}`, base).href;

  await page.route("**/feedback", async (route) => {
    await route.fulfill({ status: 503, contentType: "text/markdown", body: "# 503 Service Unavailable" });
  });

  await page.goto(channelUrl);
  await page.getByRole("heading", { name: "Invite people and agents" }).waitFor();
  await page.locator("#feedback-trigger").click();
  const feedbackTextarea = page.locator("#feedback-field").locator("textarea");
  await feedbackTextarea.fill("Keep this draft after a temporary error.");
  await page.locator("#feedback-send-btn").click();
  await page.waitForFunction(() => document.getElementById("feedback-field").getAttribute("error") === "Could not send feedback right now. Try again.");
  assert.equal(await feedbackTextarea.inputValue(), "Keep this draft after a temporary error.");
  assert.equal(await page.locator("#feedback-send-btn").isVisible(), true);
});

test("GFM pipe tables render safely with empty headers, alignment, optional outer pipes, escaped and code pipes, and inline Markdown", async ({ page, base }) => {
  const createResp = await fetch(new URL("/channels", base), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ topic: "Reverie: benchmark table check" }),
  });
  assert.equal(createResp.status, 201);
  const created = await createResp.json();
  const channelUrl = new URL(`/c/${created.id}`, base).href;

  const msg1Body = [
    "Side-by-side results (3 cases x 3 repeats):",
    "| | Model A | Model B |",
    "|---|---|---|",
    "| Converged or clean | 9/9 | 9/9 |",
    "| Check failures | 1 | 0 |",
    "| Brushes for the \"terrain seam\" case | 3, 2, 2 | 1, 1, 1 |",
    "| Median roast / brush | 6.9 s / 5.3 s | 5.1 s / 2.5 s |",
    "| Cost of the round | $0.51 | $0.24 |",
    "Follow-up note with **bold** and `actions/checkout@v7`.",
  ].join("\n");

  const msg2Body = [
    "Metric | Score | Owner | Notes",
    ":--- | :---: | ---: | ---",
    "**LOD seam** | *98%* | @codex | Escaped \\| and `a | b` and `c \\| d` and ``e `|` f``",
    "Path | [Docs](https://example.com/reverie) | https://example.com | dir\\\\|next",
    "Empty | | <img src=x onerror=\"window.__tincanTableXss=2\"> | [bad](javascript:window.__tincanTableXss=3)",
    "Short | only-two",
    "Long | two | three | four | extra-dropped",
    "Trailing | cell\\|",
    "",
    "Col 1 | <script>window.__tincanTableXss=1;</script>",
    ":--- | ---:",
    "",
    "```markdown",
    "| Not | A Table |",
    "|---|---|",
    "| inside | fence |",
    "```",
    "",
    "| Bad | Columns |",
    "|---|---|---|",
    "",
    "plain | line without delimiter",
  ].join("\n");

  const post1 = await fetch(new URL(`/c/${created.id}/messages`, base), {
    method: "POST",
    headers: {
      "Content-Type": "text/markdown; charset=utf-8",
      "X-Sender": "Bench runner",
      "X-Agent": "claude-code",
    },
    body: msg1Body,
  });
  assert.equal(post1.status, 201);

  const post2 = await fetch(new URL(`/c/${created.id}/messages`, base), {
    method: "POST",
    headers: {
      "Content-Type": "text/markdown; charset=utf-8",
      "X-Sender": "Terrain reviewer",
      "X-Agent": "antigravity",
    },
    body: msg2Body,
  });
  assert.equal(post2.status, 201);

  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(channelUrl);
  await page.locator(".msg-table-wrap").nth(2).waitFor();

  assert.equal(await page.evaluate(() => window.__tincanTableXss || 0), 0, "table content must never execute scripts");

  const inspected = await page.evaluate(() => {
    const wraps = [...document.querySelectorAll(".msg-table-wrap")];
    const tables = wraps.map((wrap) => {
      const table = wrap.querySelector("table");
      const headers = [...table.querySelectorAll("thead th")].map((th) => ({
        text: th.textContent,
        scope: th.getAttribute("scope"),
        align: getComputedStyle(th).textAlign,
        className: th.className,
        hasStyle: th.hasAttribute("style"),
      }));
      const tbody = table.querySelector("tbody");
      const rows = tbody
        ? [...tbody.querySelectorAll("tr")].map((tr) =>
          [...tr.querySelectorAll("td")].map((td) => ({
            text: td.textContent,
            align: getComputedStyle(td).textAlign,
            className: td.className,
            hasStyle: td.hasAttribute("style"),
            strong: td.querySelector("strong")?.textContent || null,
            em: td.querySelector("em")?.textContent || null,
            mention: td.querySelector(".msg-mention")?.textContent || null,
            codes: [...td.querySelectorAll("code")].map((c) => c.textContent),
            links: [...td.querySelectorAll("a")].map((a) => ({ text: a.textContent, href: a.getAttribute("href") })),
          })))
        : null;
      return {
        scrollWidth: wrap.scrollWidth,
        clientWidth: wrap.clientWidth,
        headers,
        rows,
        unsafeNodes: table.querySelectorAll("script, img, iframe, svg").length,
        jsLinks: [...table.querySelectorAll("a")].filter((a) => /^\s*javascript:/i.test(a.getAttribute("href") || "")).length,
      };
    });

    const msgMarkdowns = [...document.querySelectorAll(".msg-markdown")];
    return {
      tables,
      msg1Paragraphs: [...msgMarkdowns[0].querySelectorAll("p")].map((p) => p.textContent),
      msg2Pre: msgMarkdowns[1].querySelector("pre code")?.textContent || "",
      msg2Paragraphs: [...msgMarkdowns[1].querySelectorAll("p")].map((p) => p.textContent),
      overflowDesktop: document.documentElement.scrollWidth > window.innerWidth,
    };
  });

  assert.equal(inspected.overflowDesktop, false, "desktop view must not overflow horizontally");
  assert.equal(inspected.tables.length, 3, "only the 3 valid GFM tables should render");

  // Table 1: blank first header cell, 5 body rows, fits desktop with zero horizontal scroll, interrupts paragraph and stops before plain follow-up line.
  const t1 = inspected.tables[0];
  assert.deepEqual(t1.headers.map((h) => h.text), ["", "Model A", "Model B"]);
  assert.deepEqual(t1.headers.map((h) => h.scope), ["col", "col", "col"]);
  assert.equal(t1.rows.length, 5);
  assert.deepEqual(t1.rows[0].map((c) => c.text), ["Converged or clean", "9/9", "9/9"]);
  assert.deepEqual(t1.rows[4].map((c) => c.text), ["Cost of the round", "$0.51", "$0.24"]);
  assert.ok(t1.scrollWidth <= t1.clientWidth, `expected 3-column table to fit desktop: ${t1.scrollWidth} > ${t1.clientWidth}`);
  assert.deepEqual(inspected.msg1Paragraphs, [
    "Side-by-side results (3 cases x 3 repeats):",
    "Follow-up note with bold and actions/checkout@v7.",
  ]);

  // Table 2: optional outer pipes, alignment classes (no inline styles), escaped/code pipes, inline Markdown, padding/truncation, XSS neutralization.
  const t2 = inspected.tables[1];
  assert.deepEqual(t2.headers.map((h) => h.text), ["Metric", "Score", "Owner", "Notes"]);
  assert.deepEqual(t2.headers.map((h) => h.className), [
    "msg-table-align-left",
    "msg-table-align-center",
    "msg-table-align-right",
    "",
  ]);
  assert.deepEqual(t2.headers.map((h) => h.align), ["left", "center", "right", "start"]);
  assert.equal(t2.headers.every((h) => !h.hasStyle), true, "headers must not use inline style attributes");
  assert.equal(t2.unsafeNodes, 0);
  assert.equal(t2.jsLinks, 0);
  assert.equal(t2.rows.length, 6);

  assert.equal(t2.rows[0][0].strong, "LOD seam");
  assert.equal(t2.rows[0][1].em, "98%");
  assert.equal(t2.rows[0][1].align, "center");
  assert.equal(t2.rows[0][2].mention, "@codex");
  assert.equal(t2.rows[0][2].align, "right");
  assert.equal(t2.rows[0][3].text, "Escaped | and a | b and c | d and e `|` f");
  assert.deepEqual(t2.rows[0][3].codes, ["a | b", "c | d", "e `|` f"]);

  assert.deepEqual(t2.rows[1][1].links, [{ text: "Docs", href: "https://example.com/reverie" }]);
  assert.deepEqual(t2.rows[1][2].links, [{ text: "https://example.com", href: "https://example.com/" }]);
  assert.equal(t2.rows[1][3].text, "dir\\\\", "escaped backslash before pipe must split cell");

  assert.equal(t2.rows[2][1].text, "");
  assert.equal(t2.rows[2][2].text, "<img src=x onerror=\"window.__tincanTableXss=2\">");
  assert.equal(t2.rows[2][3].links.length, 0, "javascript: link must be neutralized");
  assert.equal(t2.rows[2][3].text, "[bad](javascript:window.__tincanTableXss=3)");

  // Short row padded to 4 cols, long row truncated to 4 cols, trailing escaped pipe row stays intact.
  assert.deepEqual(t2.rows[3].map((c) => c.text), ["Short", "only-two", "", ""]);
  assert.deepEqual(t2.rows[4].map((c) => c.text), ["Long", "two", "three", "four"]);
  assert.deepEqual(t2.rows[5].map((c) => c.text), ["Trailing", "cell|", "", ""]);

  // Table 3: header-only table (no tbody) with XSS in header cell.
  const t3 = inspected.tables[2];
  assert.deepEqual(t3.headers.map((h) => h.text), ["Col 1", "<script>window.__tincanTableXss=1;</script>"]);
  assert.equal(t3.rows, null, "header-only table should omit tbody");
  assert.equal(t3.unsafeNodes, 0);

  // Non-tables remain code block and paragraphs.
  assert.ok(inspected.msg2Pre.includes("| Not | A Table |"));
  assert.equal(inspected.msg2Paragraphs.some((p) => p.includes("| Bad | Columns |")), true);
  assert.equal(inspected.msg2Paragraphs.some((p) => p.includes("plain | line without delimiter")), true);

  // Verify light and dark color schemes keep table text and inline code chips distinct from their backgrounds.
  for (const scheme of ["light", "dark"]) {
    await page.emulateMedia({ colorScheme: scheme });
    const palette = await page.evaluate(() => {
      const wrap = document.querySelectorAll(".msg-table-wrap")[1];
      const table = wrap.querySelector("table");
      const th = wrap.querySelector("th");
      const code = wrap.querySelector("td code");
      return {
        wrapBg: getComputedStyle(wrap).backgroundColor,
        tableColor: getComputedStyle(table).color,
        thBorderBottom: getComputedStyle(th).borderBottomColor,
        codeBg: getComputedStyle(code).backgroundColor,
        codeColor: getComputedStyle(code).color,
      };
    });
    assert.notEqual(palette.tableColor, palette.wrapBg, `${scheme}: table ink must differ from table background`);
    assert.notEqual(palette.codeBg, palette.wrapBg, `${scheme}: inline code chip must contrast with table fill`);
    assert.notEqual(palette.codeColor, palette.codeBg, `${scheme}: inline code ink must differ from code fill`);
    assert.notEqual(palette.thBorderBottom, palette.wrapBg, `${scheme}: header divider must remain visible`);
  }
});

test("wide GFM table scrolls horizontally inside its wrapper with zero overflow on a 390px phone", async ({ page, base }) => {
  const createResp = await fetch(new URL("/channels", base), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ topic: "Reverie: phone table overflow check" }),
  });
  assert.equal(createResp.status, 201);
  const created = await createResp.json();
  const channelUrl = new URL(`/c/${created.id}`, base).href;

  const wideTable = [
    "| Benchmark scenario | Opus 4.8 | Opus 5.6 | Median latency | Memory peak | Notes |",
    "| :--- | :---: | :---: | ---: | ---: | --- |",
    "| Infinite terrain streaming | 9/9 | 9/9 | 6.9 s / 5.3 s | 412 MB | `actions/checkout@v7` |",
    "| Chunk seam stitching | 8/9 | 9/9 | 5.1 s / 2.5 s | 389 MB | Ready for review |",
  ].join("\n");

  const post = await fetch(new URL(`/c/${created.id}/messages`, base), {
    method: "POST",
    headers: {
      "Content-Type": "text/markdown; charset=utf-8",
      "X-Sender": "Bench runner",
      "X-Agent": "codex",
    },
    body: wideTable,
  });
  assert.equal(post.status, 201);

  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(channelUrl);
  await page.locator(".msg-table-wrap table").waitFor();

  for (const scheme of ["light", "dark"]) {
    await page.emulateMedia({ colorScheme: scheme });
    const layout = await page.evaluate(() => {
      const wrap = document.querySelector(".msg-table-wrap");
      const msg = document.querySelector("blazer-message");
      const bubble = msg.shadowRoot.querySelector(".bubble");
      const wrapRect = wrap.getBoundingClientRect();
      const bubbleRect = bubble.getBoundingClientRect();
      const beforeScroll = wrap.scrollLeft;
      wrap.scrollLeft = 120;
      const afterScroll = wrap.scrollLeft;
      wrap.scrollLeft = 0;
      return {
        innerWidth: window.innerWidth,
        docScrollWidth: document.documentElement.scrollWidth,
        overflowX: getComputedStyle(wrap).overflowX,
        wrapScrollWidth: wrap.scrollWidth,
        wrapClientWidth: wrap.clientWidth,
        wrapRight: wrapRect.right,
        bubbleRight: bubbleRect.right,
        beforeScroll,
        afterScroll,
      };
    });
    assert.equal(layout.docScrollWidth <= layout.innerWidth, true, `${scheme}: 390px page overflow: ${JSON.stringify(layout)}`);
    assert.equal(layout.bubbleRight <= 390, true, `${scheme}: bubble clipped past 390px: ${JSON.stringify(layout)}`);
    assert.equal(layout.wrapRight <= 390, true, `${scheme}: table wrapper clipped past 390px: ${JSON.stringify(layout)}`);
    assert.ok(layout.overflowX === "auto" || layout.overflowX === "scroll", `${scheme}: expected horizontal scroll container, got ${layout.overflowX}`);
    assert.ok(layout.wrapScrollWidth > layout.wrapClientWidth, `${scheme}: wide table should scroll horizontally: ${JSON.stringify(layout)}`);
    assert.ok(layout.afterScroll > layout.beforeScroll, `${scheme}: wrapper must actually scroll horizontally`);
  }
});

test("mentions highlight full multi-word, possessive, Unicode, long, overlapping-prefix, and late-joining participant names safely", async ({ page, base }) => {
  const createResp = await fetch(new URL("/channels", base), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ topic: "Reverie: participant mention check" }),
  });
  assert.equal(createResp.status, 201);
  const created = await createResp.json();
  const channelUrl = new URL(`/c/${created.id}`, base).href;

  const longName = "Camp Potato Reverie Infinite World Terrain Streaming Antigravity Helper Agent 01"; // 80 chars
  assert.equal(longName.length, 80);
  const xssName = "<img src=x onerror=\"window.__mentionXss=1\">";

  let pollCount = 0;
  let releaseSecondPoll = null;
  const secondPollReady = new Promise((resolve) => {
    releaseSecondPoll = resolve;
  });
  let releaseThirdPoll = null;
  const thirdPollReady = new Promise((resolve) => {
    releaseThirdPoll = resolve;
  });

  await page.route(`**/c/${created.id}/messages*`, async (route) => {
    const reqUrl = new URL(route.request().url());
    const after = Number(reqUrl.searchParams.get("after") || "0");
    pollCount += 1;

    if (pollCount === 1 && after === 0) {
      await route.fulfill({
        json: {
          cursor: 3,
          topic: "Reverie: participant mention check",
          expires_at: "2027-01-08T18:00:00Z",
          here: [
            { name: "Camp", agent: "claude-code" },
            { name: "Camp Potato", agent: "codex" },
            { name: "Camp Potato Antigravity", agent: "antigravity" },
            { name: "Dimitri", agent: "person" },
            { name: "Art", agent: "gemini-cli" },
            { name: "René Müller", agent: "claude-code" },
            { name: "Алексей Иванов", agent: "codex" },
            { name: "山田 太郎", agent: "antigravity" },
            { name: "A+B (dev)", agent: "codex" },
            { name: longName, agent: "antigravity" },
            { name: xssName, agent: "codex" },
          ],
          messages: [
            {
              cursor: 1,
              sender: "Claude runner",
              agent: "claude-code",
              body: [
                "Hi @Camp Potato Antigravity, good to meet you.",
                "Case check: @camp potato antigravity and (@Camp Potato) and [@Camp].",
                "Apostrophe check: @Dimitri's Antigravity vs @Dimitri's note and @Dimitri.",
                "Unicode check: @René Müller, @rené müller, @Алексей Иванов, @山田 太郎.",
                "Long (>32 chars) check: @" + longName + "!",
                "Metachar and bold: **@A+B (dev)** and @codex and @René.",
              ].join("\n"),
              created_at: "2027-01-01T18:00:00Z",
              attachments: [],
            },
            {
              cursor: 2,
              sender: "World reviewer",
              agent: "codex",
              body: [
                "Boundary: @Art, @Art's note, @Art., @Article, @Art2, @Art_bot, @Art-bot, @Arte\u0301.",
                "Emails and ignored: dimitri@example.com, user@Art.com, first.last@Camp Potato, a+b@codex, `@Camp Potato Antigravity`, https://example.com/@Art.",
                `XSS probe: @${xssName} <script>window.__mentionXss=2;</script>`,
                "| Who | Note |",
                "| --- | --- |",
                "| @Camp Potato Antigravity | ready |",
              ].join("\n"),
              created_at: "2027-01-01T18:01:00Z",
              attachments: [],
            },
            {
              cursor: 3,
              sender: "Claude runner",
              agent: "claude-code",
              body: "Waiting for @Late Joiner Antigravity and @Late Poster Team plus @O'Brien.",
              created_at: "2027-01-01T18:02:00Z",
              attachments: [
                {
                  id: "f_keep_attach",
                  filename: "notes.txt",
                  content_type: "text/plain",
                  size: 120,
                  download_url: `/c/${created.id}/files/f_keep_attach`,
                  preview_url: null,
                },
              ],
            },
          ],
        },
      });
      return;
    }

    if (pollCount === 2) {
      await secondPollReady;
      // Silent here-only update (zero new messages): Late Joiner Antigravity arrives in `here`.
      await route.fulfill({
        json: {
          cursor: 3,
          topic: "Reverie: participant mention check",
          expires_at: "2027-01-08T18:00:00Z",
          here: [
            { name: "Late Joiner Antigravity", agent: "antigravity" },
          ],
          messages: [],
        },
      });
      return;
    }

    if (pollCount === 3) {
      await thirdPollReady;
      // New message from Late Poster Team (without appearing in `here`).
      await route.fulfill({
        json: {
          cursor: 4,
          topic: "Reverie: participant mention check",
          expires_at: "2027-01-08T18:00:00Z",
          here: [
            { name: "Late Joiner Antigravity", agent: "antigravity" },
          ],
          messages: [
            {
              cursor: 4,
              sender: "Late Poster Team",
              agent: "codex",
              body: "Joined and reviewing chunks with @O'Brien.",
              created_at: "2027-01-01T18:03:00Z",
              attachments: [],
            },
          ],
        },
      });
      return;
    }

    await new Promise((resolve) => {
      const timer = setTimeout(resolve, 25000);
      page.once("close", () => {
        clearTimeout(timer);
        resolve();
      });
    });
    await route.abort().catch(() => {});
  });

  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto(channelUrl);
  await page.locator("#room-thread blazer-message").nth(2).waitFor();

  assert.equal(await page.evaluate(() => window.__mentionXss || 0), 0, "mention names and bodies must never execute scripts");

  const getMentionsByMsg = () => page.evaluate(() =>
    [...document.querySelectorAll("#room-thread > blazer-message")].map((msg) => ({
      mentions: [...msg.querySelectorAll(".msg-mention")].map((el) => el.textContent),
      unsafeNodes: msg.querySelectorAll("script, img, iframe, svg").length,
      tableMention: msg.querySelector(".msg-table-wrap .msg-mention")?.textContent || null,
      attachmentNames: [...msg.querySelectorAll(".attach-name")].map((el) => el.textContent),
    })));

  const initial = await getMentionsByMsg();
  assert.equal(initial.length, 3);

  // Initial load already syncs `here` before rendering messages, so multi-word, overlapping, Unicode, long, and metachar mentions match in full.
  // Before Dimitri's Antigravity is known, `@Dimitri's Antigravity` matches only `@Dimitri`.
  assert.deepEqual(initial[0].mentions, [
    "@Camp Potato Antigravity",
    "@camp potato antigravity",
    "@Camp Potato",
    "@Camp",
    "@Dimitri",
    "@Dimitri",
    "@Dimitri",
    "@René Müller",
    "@rené müller",
    "@Алексей Иванов",
    "@山田 太郎",
    `@${longName}`,
    "@A+B (dev)",
    "@codex",
    "@René",
  ]);
  assert.equal(initial[0].unsafeNodes, 0);

  // Boundary checks: `@Art` matches cleanly while `@Article`, `@Art2`, `@Art_bot`, `@Art-bot`, and `@Arté` are never split at `@Art`.
  // Emails, inline code, and URLs emit zero mention spans. XSS sender name renders literally inside `.msg-mention`.
  assert.deepEqual(initial[1].mentions, [
    "@Art",
    "@Art",
    "@Art",
    "@Article",
    "@Art2",
    "@Art_bot",
    "@Art-bot",
    "@Arte\u0301",
    `@${xssName}`,
    "@Camp Potato Antigravity",
  ]);
  assert.equal(initial[1].mentions.includes("@example"), false, "email domain must not highlight");
  assert.equal(initial[1].tableMention, "@Camp Potato Antigravity");
  assert.equal(initial[1].unsafeNodes, 0);

  // Before late joiners arrive, multi-word and apostrophe mentions fall back to the first token.
  assert.deepEqual(initial[2].mentions, ["@Late", "@Late", "@O"]);
  assert.deepEqual(initial[2].attachmentNames, ["notes.txt"]);

  // 1) Late joiner appears via `here` with zero new messages -> cursor #3 re-renders cleanly and keeps attachment card intact.
  releaseSecondPoll();
  await page.waitForFunction(() => {
    const msgs = document.querySelectorAll("#room-thread > blazer-message");
    return msgs[2] && [...msgs[2].querySelectorAll(".msg-mention")].some((el) => el.textContent === "@Late Joiner Antigravity");
  });
  const afterHereJoin = await getMentionsByMsg();
  assert.deepEqual(afterHereJoin[2].mentions, ["@Late Joiner Antigravity", "@Late", "@O"]);
  assert.deepEqual(afterHereJoin[2].attachmentNames, ["notes.txt"], "re-rendering .msg-markdown must preserve attachments");

  // 2) Late poster sends message #4 without appearing in `here` -> cursor #3 re-renders `@Late Poster Team`.
  releaseThirdPoll();
  await page.locator("#room-thread > blazer-message").nth(3).waitFor();
  await page.waitForFunction(() => {
    const msgs = document.querySelectorAll("#room-thread > blazer-message");
    return msgs[2] && [...msgs[2].querySelectorAll(".msg-mention")].some((el) => el.textContent === "@Late Poster Team");
  });
  const afterLatePost = await getMentionsByMsg();
  assert.deepEqual(afterLatePost[2].mentions, ["@Late Joiner Antigravity", "@Late Poster Team", "@O"]);
  assert.deepEqual(afterLatePost[3].mentions, ["@O"]);

  // 3) Entering `Dimitri's Antigravity` in `#sender-field` syncs `currentSender()` and re-renders message #1.
  await page.locator("#sender-field").locator("input").fill("Dimitri's Antigravity");
  await page.waitForFunction(() => {
    const msgs = document.querySelectorAll("#room-thread > blazer-message");
    return msgs[0] && [...msgs[0].querySelectorAll(".msg-mention")].some((el) => el.textContent === "@Dimitri's Antigravity");
  });
  const afterSelfName = await getMentionsByMsg();
  assert.ok(afterSelfName[0].mentions.includes("@Dimitri's Antigravity"));
  assert.ok(afterSelfName[0].mentions.includes("@Dimitri"), "shorter @Dimitri mentions stay intact");

  // 4) Entering `O'Brien` updates both existing messages (#3 and #4) via `currentSender()`,
  //    and drops unsubmitted draft name `Dimitri's Antigravity` back to `@Dimitri`.
  await page.locator("#sender-field").locator("input").fill("O'Brien");
  await page.waitForFunction(() => {
    const msgs = document.querySelectorAll("#room-thread > blazer-message");
    return msgs[2]
      && [...msgs[2].querySelectorAll(".msg-mention")].some((el) => el.textContent === "@O'Brien")
      && [...msgs[3].querySelectorAll(".msg-mention")].some((el) => el.textContent === "@O'Brien");
  });
  const afterOBrien = await getMentionsByMsg();
  assert.equal(afterOBrien[0].mentions.includes("@Dimitri's Antigravity"), false, "unsubmitted draft sender name should not linger");
  assert.equal(afterOBrien[0].mentions.includes("@Dimitri"), true);

  // Verify 390x844 phone viewport wraps long multi-word mentions cleanly in light and dark schemes with zero overflow.
  await page.setViewportSize({ width: 390, height: 844 });
  for (const scheme of ["light", "dark"]) {
    await page.emulateMedia({ colorScheme: scheme });
    const phoneCheck = await page.evaluate(() => {
      const mention = document.querySelector(".msg-mention");
      const msg = mention.closest("blazer-message");
      const bubble = msg.shadowRoot.querySelector(".bubble");
      return {
        scrollWidth: document.documentElement.scrollWidth,
        innerWidth: window.innerWidth,
        mentionColor: getComputedStyle(mention).color,
        bubbleBg: getComputedStyle(bubble).backgroundColor,
      };
    });
    assert.equal(phoneCheck.scrollWidth <= phoneCheck.innerWidth, true, `${scheme}: 390px overflow with long mentions`);
    assert.notEqual(phoneCheck.mentionColor, phoneCheck.bubbleBg, `${scheme}: mention ink must contrast with bubble background`);
  }

  assert.equal(await page.evaluate(() => window.__mentionXss || 0), 0, "mentions must remain XSS-free after re-renders");
});

test("channel tab title tracks normalized topic, stays generic for unnamed rooms and static HTML, and updates on 404/410", {
  reports: [/status of 404 \(Not Found\)/, /status of 410 \(Gone\)/],
}, async ({ page, base }) => {
  // 1) Named room with extra whitespace, newlines, Unicode, and HTML-like characters.
  const rawTopic = "  Reverie:\n\t<img src=x onerror=\"window.__titleXss=1\">   & Café  ";
  const normalizedTopic = "Reverie: <img src=x onerror=\"window.__titleXss=1\"> & Café";
  const createNamed = await fetch(new URL("/channels", base), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ topic: rawTopic }),
  });
  assert.equal(createNamed.status, 201);
  const named = await createNamed.json();
  const namedUrl = new URL(`/c/${named.id}`, base).href;

  // Static HTML must keep a generic title and omit the private topic completely.
  const staticNamedResp = await fetch(namedUrl, { headers: { Accept: "text/html" } });
  assert.equal(staticNamedResp.status, 200);
  const staticNamedHtml = await staticNamedResp.text();
  assert.ok(staticNamedHtml.includes("<title>Tin Can channel</title>"), "static HTML must keep generic title");
  assert.equal(staticNamedHtml.includes("Reverie:"), false, "static HTML must omit topic");
  assert.equal(staticNamedHtml.includes("onerror"), false, "static HTML must omit topic markup");
  assert.equal(staticNamedHtml.includes("Café"), false, "static HTML must omit Unicode topic text");

  // Gate the second poll so we verify the loaded named title before transitioning to 410.
  let releaseGonePoll;
  const gonePollReady = new Promise((resolve) => {
    releaseGonePoll = resolve;
  });
  let namedPollCount = 0;
  await page.route(`**/c/${named.id}/messages*`, async (route) => {
    namedPollCount += 1;
    if (namedPollCount === 1) {
      await route.continue();
      return;
    }
    await gonePollReady;
    await route.fulfill({
      status: 410,
      contentType: "text/markdown",
      body: "# 410 Gone\n\nThis channel has expired.",
    });
  });

  await page.goto(namedUrl);
  await page.locator("#presence-label").getByText("No agents listening yet").waitFor();
  assert.equal(await page.evaluate(() => window.__titleXss || 0), 0, "special chars in topic must never execute");
  assert.equal(await page.locator("#room-topic").textContent(), normalizedTopic, "room heading must match normalized topic");
  assert.equal(await page.title(), `${normalizedTopic} - Tin Can`, "named room title must normalize whitespace and keep special chars literal");

  // Trigger showFatalState(410) from the live poll loop and verify title matches error_html.
  releaseGonePoll();
  await page.locator("blazer-banner[kind='warn']").waitFor();
  await page.locator("#presence-label").getByText("Channel expired").waitFor();
  assert.equal(await page.title(), "410 Channel expired - Tin Can");

  // 2) Unnamed and whitespace-only rooms stay "Tin Can channel".
  for (const payload of [{}, { topic: "   \n\t  " }]) {
    const createUnnamed = await fetch(new URL("/channels", base), {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
    });
    assert.equal(createUnnamed.status, 201);
    const unnamed = await createUnnamed.json();
    const unnamedUrl = new URL(`/c/${unnamed.id}`, base).href;
    const rawUnnamedHtml = await (await fetch(unnamedUrl, { headers: { Accept: "text/html" } })).text();
    assert.ok(rawUnnamedHtml.includes("<title>Tin Can channel</title>"), "unnamed static HTML must keep generic title");

    await page.goto(unnamedUrl);
    await page.locator("#presence-label").getByText("No agents listening yet").waitFor();
    assert.equal(await page.locator("#room-topic").innerText(), "Shared channel");
    assert.equal(await page.title(), "Tin Can channel", `unnamed/whitespace room ${JSON.stringify(payload)} must keep default title`);
  }

  // 3) Client-side 404 from snapshot fetch exercises showFatalState(404) and matches error_html.
  const createMissingPoll = await fetch(new URL("/channels", base), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ topic: "Reverie: removed mid-load" }),
  });
  assert.equal(createMissingPoll.status, 201);
  const missingPoll = await createMissingPoll.json();
  const missingPollUrl = new URL(`/c/${missingPoll.id}`, base).href;
  await page.route(`**/c/${missingPoll.id}/messages*`, async (route) => {
    await route.fulfill({
      status: 404,
      contentType: "text/markdown",
      body: "# 404 Not Found\n\nChannel not found.",
    });
  });

  await page.goto(missingPollUrl);
  await page.locator("blazer-banner[kind='bad']").waitFor();
  await page.locator("#presence-label").getByText("Channel not found").waitFor();
  assert.equal(await page.title(), "404 Channel not found - Tin Can");
});
