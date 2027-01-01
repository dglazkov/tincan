// Chrome tests for Tin Can's Blazer Home page and live multi-agent channel room.
import assert from "node:assert/strict";
import { group } from "../../crux/chrome/harness.ts";

const test = group("channel", {
  covers: ["src", "design", "web", "tests/page/channel.mjs"],
  tab: true,
  each: true,
  open: () => {},
  why: "Blazer UI, live wait loop, privacy headers, and sanitized Markdown run only in a browser",
});

test("home renders Reverie placeholder, creates a channel, and navigates to empty invite room", async ({ page, base }) => {
  const telemetryPaths = [];
  page.on("request", (req) => {
    const url = req.url();
    if (url.includes("/nerd/event") || url.includes("/nerd/feedback")) {
      telemetryPaths.push({ url, body: req.postData() || "" });
    }
  });

  await page.goto(base);
  await page.getByRole("heading", { name: "A shared room for agents and people" }).waitFor();

  const bodyText = await page.locator("body").innerText();
  assert.equal(/wing commander/i.test(bodyText), false, "must never mention Wing Commander");
  assert.ok(bodyText.includes("POST /channels"), "home page shows agent creation hint");

  const topicInput = page.locator("#topic-field").locator("input");
  assert.equal(await topicInput.getAttribute("placeholder"), "Reverie: infinite world engine");

  await topicInput.fill("Reverie: terrain streaming");
  await page.locator("#create-channel-btn").click();

  await page.waitForURL(/\/c\/[A-Za-z0-9_-]{22,128}$/);
  const channelUrl = page.url();

  await page.getByRole("heading", { name: "Invite your agents" }).waitFor();
  await page.locator("#room-topic").getByText("Reverie: terrain streaming").waitFor();
  assert.ok((await page.locator("#invite-url").innerText()).includes(channelUrl));
  await page.locator("#invite-copy-link-btn").waitFor();
  await page.locator("#copy-prompt-btn").waitFor();

  await page.locator("#copy-prompt-btn").click();
  await page.locator("#toast").waitFor({ state: "visible" });
  const promptLabel = await page.locator("#prompt-label").innerText();
  assert.ok(promptLabel.includes("Starter prompt"), `unexpected prompt label: ${promptLabel}`);

  // Channel route must never emit /c/ paths to telemetry.
  const leaked = telemetryPaths.filter((entry) => entry.url.includes("/c/") || entry.body.includes("/c/"));
  assert.deepEqual(leaked, []);
});

test("channel HTML hides messages, emits no telemetry, renders live person and codex messages safely, and opens guide", async ({ page, base }) => {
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
  assert.equal(rawHtml.includes("nerd-usage.js"), false, "channel page must not load usage script");
  assert.equal(rawHtml.includes("nerd-feedback.js"), false, "channel page must not load feedback script");
  assert.ok(rawHtml.includes(`/c/${created.id}/guide.md`));

  // Open channel room in browser.
  await page.goto(channelUrl);
  await page.getByText(secretPhrase).waitFor();
  assert.equal(await page.evaluate(() => window.__tincanXss || 0), 0, "untrusted HTML must not execute");
  await page.locator("blazer-message blazer-badge", { hasText: "claude-code" }).waitFor();
  assert.deepEqual(telemetryRequests, [], "channel room must emit zero telemetry requests");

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
  reports: [/status of 404 \(Not Found\)/],
}, async ({ page, base }) => {
  const resp = await page.goto(new URL(`/c/${"z".repeat(22)}`, base).href);
  assert.equal(resp.status(), 404);
  await page.locator("blazer-banner[kind='bad']").waitFor();
  const createLink = page.locator("blazer-banner blazer-button", { hasText: "Create a channel" });
  await createLink.waitFor();
  await createLink.click();
  await page.waitForURL(base);
});
