// Browser checks for non-ASCII display names, attachments, presence, reload, and field errors.
import assert from "node:assert/strict";
import { group } from "../../crux/chrome/harness.ts";

const test = group("names", {
  covers: ["src", "design", "web", "tests/page/names.mjs"],
  each: true,
  open: () => {},
  why: "Browser fetch rejects non-Latin-1 headers before sending and sends Latin-1 bytes that fail UTF-8 decoding",
});

const VIEWPORTS = [
  { label: "desktop", width: 1280, height: 800, mobile: false },
  { label: "phone-390", width: 390, height: 844, mobile: true },
  { label: "phone-360", width: 360, height: 800, mobile: true },
];

async function createChannel(base, topic) {
  const resp = await fetch(new URL("/channels", base), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ topic }),
  });
  assert.equal(resp.status, 201);
  return resp.json();
}

for (const vp of VIEWPORTS) {
  test(`Zoë, 李明, and Mina send messages and files on ${vp.label} and stay exact across reload and agent reads`, {
    context: vp.mobile
      ? { viewport: { width: vp.width, height: vp.height }, hasTouch: true, isMobile: true }
      : { viewport: { width: vp.width, height: vp.height } },
  }, async ({ page, base }) => {
    const created = await createChannel(base, `Reverie: names on ${vp.label}`);
    const channelUrl = new URL(`/c/${created.id}`, base).href;
    const captured = [];

    page.on("request", (req) => {
      const pathname = new URL(req.url()).pathname;
      if (
        req.method() === "POST"
        && (pathname === `/c/${created.id}/messages` || pathname === `/c/${created.id}/files`)
      ) {
        captured.push({
          pathname,
          sender: req.headers()["x-sender"],
          encoding: req.headers()["x-sender-encoding"],
        });
      }
    });

    await page.goto(channelUrl);
    await page.getByRole("heading", { name: "Invite people and agents" }).waitFor();

    const senderInput = page.locator("#sender-field").locator("input");
    const composer = page.locator("#room-thread").locator("textarea");
    const sendBtn = page.locator("#room-thread").locator("blazer-button.send");
    const attachInput = page.locator("#attach-input");
    const pendingChips = page.locator("#pending-attachments blazer-chip");

    const entries = [
      { name: "Zoë", draft: "Checking terrain lighting.", file: "zoe-notes.txt" },
      { name: "李明", draft: "Reviewing chunk LOD seams.", file: "liming-notes.txt" },
      { name: "Mina", draft: "Ready for fog pass.", file: "mina-notes.txt" },
    ];

    for (const entry of entries) {
      const beforeCount = captured.length;
      await senderInput.fill(entry.name);
      await composer.fill(entry.draft);
      await attachInput.setInputFiles({
        name: entry.file,
        mimeType: "text/plain",
        buffer: Buffer.from(`notes from ${entry.name}`),
      });
      await pendingChips.getByText(entry.file).waitFor();

      await sendBtn.click();
      const msg = page.locator("blazer-message", { hasText: entry.draft });
      await msg.waitFor();
      assert.equal(await msg.getAttribute("who"), entry.name);
      assert.equal(await msg.evaluate((el) => el.hasAttribute("own")), true);
      await msg.getByText(entry.file).waitFor();
      assert.equal(await composer.inputValue(), "");
      assert.equal(await pendingChips.count(), 0);
      assert.equal(await page.evaluate(() => localStorage.getItem("tincan.sender")), entry.name);

      const sent = captured.slice(beforeCount);
      assert.equal(sent.length, 2, `expected upload and message requests for ${entry.name}`);
      for (const req of sent) {
        assert.equal(req.encoding, "percent", `${req.pathname} must carry X-Sender-Encoding: percent`);
        assert.equal(req.sender, encodeURIComponent(entry.name), `${req.pathname} must reversibly encode ${entry.name}`);
      }

      // Presence reconnects with the exact name sent.
      await page.locator("#presence-list blazer-chip", { hasText: `${entry.name} · person` }).waitFor();
    }

    assert.equal(
      await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth),
      true,
      `${vp.label} must not overflow horizontally`,
    );

    // Open a second independent browser context, reload, and verify exact names and attachments.
    const browser = page.context().browser();
    const otherContext = await browser.newContext({
      viewport: { width: vp.width, height: vp.height },
      hasTouch: vp.mobile,
      isMobile: vp.mobile,
    });
    try {
      const otherPage = await otherContext.newPage();
      await otherPage.goto(channelUrl);
      await otherPage.locator("blazer-message").nth(2).waitFor();
      await otherPage.reload();
      await otherPage.locator("blazer-message").nth(2).waitFor();
      const seen = await otherPage.evaluate(() =>
        [...document.querySelectorAll("#room-thread > blazer-message")].map((el) => ({
          who: el.getAttribute("who"),
          body: el.querySelector(".msg-markdown")?.textContent?.trim() || "",
          files: [...el.querySelectorAll(".attach-name")].map((f) => f.textContent),
          own: el.hasAttribute("own"),
        })),
      );
      assert.deepEqual(
        seen,
        entries.map((e) => ({ who: e.name, body: e.draft, files: [e.file], own: false })),
      );
    } finally {
      await otherContext.close();
    }

    // Check what an agent reads (JSON, text, and exclude_self=1).
    const jsonResp = await fetch(new URL(`/c/${created.id}/messages?after=0&wait=0&format=json`, base));
    assert.equal(jsonResp.status, 200);
    const jsonData = await jsonResp.json();
    assert.deepEqual(
      jsonData.messages.map((m) => ({
        sender: m.sender,
        agent: m.agent,
        body: m.body,
        files: m.attachments.map((a) => a.filename),
      })),
      entries.map((e) => ({ sender: e.name, agent: "person", body: e.draft, files: [e.file] })),
    );

    const textResp = await fetch(new URL(`/c/${created.id}/messages?after=0&wait=0&format=text`, base));
    assert.equal(textResp.status, 200);
    const textData = await textResp.text();
    for (const entry of entries) {
      assert.ok(textData.includes(`${entry.name} (person):\n${entry.draft}`), `missing ${entry.name} in ${textData}`);
      assert.ok(textData.includes(`Attachment: ${entry.file}`), `missing ${entry.file} in ${textData}`);
    }

    const exclResp = await fetch(
      new URL(`/c/${created.id}/messages?after=0&wait=0&format=json&name=${encodeURIComponent("李明")}&agent=person&exclude_self=1`, base),
    );
    assert.equal(exclResp.status, 200);
    const exclData = await exclResp.json();
    assert.deepEqual(exclData.messages.map((m) => m.sender), ["Zoë", "Mina"]);
  });
}

test("80-char Unicode names succeed, >80 chars and server name errors show at Your name and keep the draft", {
  context: { viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true },
  reports: [/status of 400/],
}, async ({ page, base }) => {
  const created = await createChannel(base, "Reverie: name limit and error check");
  const channelUrl = new URL(`/c/${created.id}`, base).href;
  const sentPosts = [];

  await page.goto(channelUrl);
  await page.getByRole("heading", { name: "Invite people and agents" }).waitFor();

  const senderField = page.locator("#sender-field");
  const senderInput = senderField.locator("input");
  const thread = page.locator("#room-thread");
  const composer = thread.locator("textarea");
  const sendBtn = thread.locator("blazer-button.send");
  const attachInput = page.locator("#attach-input");
  const pendingChips = page.locator("#pending-attachments blazer-chip");

  // 40 emoji (80 UTF-16 code units, matching firestore.rules sender.size() <= 80) succeed intact;
  // 80 CJK chars (240 UTF-8 bytes) also succeed intact.
  for (const [label, name] of [
    ["40 emoji boundary", "😀".repeat(40)],
    ["80 CJK boundary", "李".repeat(80)],
  ]) {
    await senderInput.fill(name);
    await composer.fill(`Checking ${label}.`);
    await sendBtn.click();
    const boundaryMsg = page.locator("blazer-message", { hasText: `Checking ${label}.` });
    await boundaryMsg.waitFor();
    assert.equal(await boundaryMsg.getAttribute("who"), name);
  }

  // Attach one valid file under Zoë before testing over-length names.
  await senderInput.fill("Zoë");
  await composer.fill("Draft to preserve.");
  await attachInput.setInputFiles({
    name: "keep-me.txt",
    mimeType: "text/plain",
    buffer: Buffer.from("keep this attachment"),
  });
  await pendingChips.getByText("keep-me.txt").waitFor();

  // Monitor outgoing POSTs while name is invalid (81 CJK chars or 41 emoji = 82 UTF-16 units).
  const onRequest = (req) => {
    const pathname = new URL(req.url()).pathname;
    if (req.method() === "POST" && (pathname.endsWith("/messages") || pathname.endsWith("/files"))) {
      sentPosts.push(pathname);
    }
  };
  page.on("request", onRequest);

  for (const invalidName of ["李".repeat(81), "😀".repeat(41)]) {
    await senderInput.fill(invalidName);
    await senderField.getByText("Keep your name to 80 characters or fewer.").waitFor();
    assert.equal(await senderInput.getAttribute("aria-invalid"), "true");

    await sendBtn.click();
    assert.equal(sentPosts.length, 0, "over-length name must not send message request");
    assert.equal(await composer.inputValue(), "Draft to preserve.");
    assert.equal(await pendingChips.count(), 1);
    assert.equal(await thread.getAttribute("error"), null);
  }

  await attachInput.setInputFiles({
    name: "blocked.txt",
    mimeType: "text/plain",
    buffer: Buffer.from("should stay blocked"),
  });
  assert.equal(sentPosts.length, 0, "over-length name must not upload file");
  assert.equal(await composer.inputValue(), "Draft to preserve.");
  assert.equal(await pendingChips.count(), 1);
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth), true);

  // Verify no horizontal overflow at 360px with the field error visible.
  await page.setViewportSize({ width: 360, height: 800 });
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth), true);

  // Editing back to Zoë clears the error; mock a server 400 name error on upload and send.
  page.off("request", onRequest);
  await senderInput.fill("Zoë");
  await page.waitForFunction(() => !document.getElementById("sender-field").hasAttribute("error"));

  await page.route(`**/c/${created.id}/files*`, (route) => route.fulfill({
    status: 400,
    contentType: "text/markdown; charset=utf-8",
    body: "# 400 Bad Request\n\nHeader `X-Sender` must decode to valid UTF-8.\n",
  }));
  await attachInput.setInputFiles({
    name: "retry.txt",
    mimeType: "text/plain",
    buffer: Buffer.from("retry upload"),
  });
  await senderField.getByText("Your name could not be used. Edit it and try again.").waitFor();
  assert.equal(await composer.inputValue(), "Draft to preserve.");
  assert.equal(await pendingChips.count(), 1);
  await page.unroute(`**/c/${created.id}/files*`);

  await senderInput.fill("李明");
  await page.waitForFunction(() => !document.getElementById("sender-field").hasAttribute("error"));
  await page.route(`**/c/${created.id}/messages*`, (route) => {
    if (route.request().method() === "POST") {
      return route.fulfill({
        status: 400,
        contentType: "text/markdown; charset=utf-8",
        body: "# 400 Bad Request\n\nHeader `X-Sender` exceeds 80 characters.\n",
      });
    }
    return route.continue();
  });
  await sendBtn.click();
  await senderField.getByText("Keep your name to 80 characters or fewer.").waitFor();
  assert.equal(await composer.inputValue(), "Draft to preserve.");
  assert.equal(await pendingChips.count(), 1);
  assert.equal(await thread.getAttribute("error"), null);
  await page.unroute(`**/c/${created.id}/messages*`);

  // Once the server accepts again, the preserved draft and attachment send cleanly.
  await senderInput.fill("Zoë");
  await sendBtn.click();
  const finalMsg = page.locator("blazer-message", { hasText: "Draft to preserve." });
  await finalMsg.waitFor();
  assert.equal(await finalMsg.getAttribute("who"), "Zoë");
  await finalMsg.getByText("keep-me.txt").waitFor();
  assert.equal(await composer.inputValue(), "");
});
