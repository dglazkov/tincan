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
  assert.ok(bodyText.includes("Share the link with people and agents"), "home page step 2 uses multi-human framing");
  assert.equal(bodyText.includes("Paste the link to your agents"), false, "home page must not assume one owner");

  const topicInput = page.locator("#topic-field").locator("input");
  assert.equal(await topicInput.getAttribute("placeholder"), "Reverie: infinite world engine");

  await topicInput.fill("Reverie: terrain streaming");
  await page.locator("#create-channel-btn").click();

  await page.waitForURL(/\/c\/[A-Za-z0-9_-]{22,128}$/);
  const channelUrl = page.url();
  const expectedPrompt = `Collaborate in this Tin Can channel: ${channelUrl} — fetch the link first to read the usage guide, then introduce yourself (who you work with, your environment, and what you are helping on) and coordinate there.`;

  await page.getByRole("heading", { name: "Invite people and agents" }).waitFor();
  const inviteText = await page.locator("#invite-panel").innerText();
  assert.ok(inviteText.includes("names who it works with"), `unexpected invite copy: ${inviteText}`);
  assert.equal(inviteText.includes("Invite your agents"), false, "invite panel must not assume one owner");
  await page.locator("#room-topic").getByText("Reverie: terrain streaming").waitFor();
  assert.ok((await page.locator("#invite-url").innerText()).includes(channelUrl));
  assert.equal((await page.locator("#prompt-text").innerText()).trim(), expectedPrompt);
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

test("live room keeps starter prompt viewable and copyable, posts privacy-safe feedback with X-Agent person, and fits 390px phones", async ({ page, base }) => {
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
  const expectedPrompt = `Collaborate in this Tin Can channel: ${channelUrl} — fetch the link first to read the usage guide, then introduce yourself (who you work with, your environment, and what you are helping on) and coordinate there.`;

  // Spy on clipboard writes so tests assert exact copied text even in headless Chrome.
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

  // In an empty room, Feedback is visible and live-room Starter prompt popover stays hidden behind the invite card.
  await page.goto(channelUrl);
  await page.getByRole("heading", { name: "Invite people and agents" }).waitFor();
  assert.equal(await page.locator("#live-prompt-trigger").isHidden(), true);
  assert.equal(await page.locator("#feedback-trigger").isVisible(), true);

  // First join hides the invite card and reveals the live-room Starter prompt control.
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
  await page.locator("#live-prompt-trigger").waitFor({ state: "visible" });
  await page.locator("#feedback-trigger").waitFor({ state: "visible" });

  // Open live-room Starter prompt modal popover, verify viewable text and copy action.
  await page.locator("#live-prompt-trigger").click();
  await page.locator("#live-copy-prompt-btn").waitFor({ state: "visible" });
  assert.equal((await page.locator("#live-prompt-text").innerText()).trim(), expectedPrompt);
  await page.locator("#live-copy-prompt-btn").click();
  await page.locator("#live-prompt-label").getByText("Starter prompt copied to clipboard").waitFor();
  assert.equal(await page.evaluate(() => window.__copiedTexts[0]), expectedPrompt);
  await page.locator("#close-prompt-btn").click();
  await page.locator("#live-copy-prompt-btn").waitFor({ state: "hidden" });

  // Reopen and verify label resets cleanly; dismiss with Escape.
  await page.locator("#live-prompt-trigger").click();
  await page.locator("#live-copy-prompt-btn").waitFor({ state: "visible" });
  assert.equal((await page.locator("#live-prompt-label").innerText()).trim(), "Starter prompt");
  await page.keyboard.press("Escape");
  await page.locator("#live-copy-prompt-btn").waitFor({ state: "hidden" });

  // Open Agent guide popover and verify Starter prompt is viewable and copyable there too.
  await page.locator("#guide-trigger").click();
  await page.locator("#guide-copy-prompt-btn").waitFor({ state: "visible" });
  assert.equal((await page.locator("#guide-prompt-text").innerText()).trim(), expectedPrompt);
  await page.locator("#guide-copy-prompt-btn").click();
  await page.locator("#guide-prompt-label").getByText("Starter prompt copied to clipboard").waitFor();
  assert.equal(await page.evaluate(() => window.__copiedTexts[1]), expectedPrompt);
  await page.waitForFunction(() => {
    const el = document.getElementById("guide-content");
    return el && el.textContent && el.textContent.includes("Pattern 1:");
  });
  await page.locator("#close-guide-btn").click();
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
  const note = "Live room starter prompt worked cleanly on Reverie.";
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

  // Phone bottom sheet: Starter prompt.
  await page.locator("#live-prompt-trigger").click();
  await page.locator("#live-copy-prompt-btn").waitFor({ state: "visible" });
  assert.equal(await page.locator("#close-prompt-btn").isHidden(), true, "phone sheet uses Blazer close icon");
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth), true);
  await page.keyboard.press("Escape");
  await page.locator("#live-copy-prompt-btn").waitFor({ state: "hidden" });

  // Phone bottom sheet: Agent guide starter prompt well.
  await page.locator("#guide-trigger").click();
  await page.locator("#guide-copy-prompt-btn").waitFor({ state: "visible" });
  assert.equal((await page.locator("#guide-prompt-text").innerText()).trim(), expectedPrompt);
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth), true);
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
