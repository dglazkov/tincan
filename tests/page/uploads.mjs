import assert from "node:assert/strict";
import { group } from "../../crux/chrome/harness.ts";

const test = group("uploads", {
  covers: ["src", "design", "web", "tests/page/uploads.mjs"],
  each: true,
  context: { hasTouch: true, isMobile: true },
  open: () => {},
  why: "Only browser hit testing shows whether the notice takes the first tap on a file or Send",
});

for (const width of [360, 390]) {
  test(`upload notices leave the composer usable at ${width}px`, {
    context: { viewport: { width, height: 800 } },
    reports: [/status of 400/, /status of 503/],
  }, async ({ page, base }) => {
    const response = await fetch(new URL("/channels", base), {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ topic: "Reverie terrain review" }),
    });
    assert.equal(response.status, 201);
    const { id } = await response.json();
    await page.goto(new URL(`/c/${id}`, base).href);
    await page.getByRole("heading", { name: "Invite people and agents" }).waitFor();

    const input = page.locator("#attach-input");
    const chips = page.locator("#pending-attachments blazer-chip");
    const toast = page.locator("#toast[open]");
    const thread = page.locator("#room-thread");
    const attach = (name, contents = "Terrain notes") => input.setInputFiles({
      name, mimeType: "text/plain", buffer: Buffer.from(contents),
    });
    async function checkNotice() {
      // Measure after the browser has painted the resized draft.
      await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
      const box = await toast.boundingBox();
      const composer = await thread.locator('[part="composer"]').boundingBox();
      assert.ok(box.x >= 0 && box.x + box.width <= width && box.y >= 0, "notice fits on screen");
      assert.ok(box.y + box.height < composer.y, "notice clears the entire composer");
    }

    const name = "reverie-terrain-streaming-review-notes-for-the-northern-mountains.txt";
    await attach(name);
    await toast.getByText(`Attached ${name}.`).waitFor();
    // A locator tap would retry until the confirmation timed out, masking an intercepted tap.
    const chip = await chips.boundingBox();
    await page.touchscreen.tap(chip.x + chip.width / 2, chip.y + chip.height / 2);
    assert.equal(await chips.count(), 0, "one tap removes the attachment");
    assert.ok(chip.x >= 0 && chip.x + chip.width <= width, "file fits on screen");
    assert.equal(await toast.isVisible(), true, "confirmation stays open");
    await checkNotice();
    await toast.getByRole("button", { name: "Close" }).tap();
    assert.equal(await toast.count(), 0);

    await attach(name);
    await chips.waitFor();
    await checkNotice();
    await attach("reverie-mountain-elevation-data.txt");
    await chips.nth(1).waitFor();
    assert.ok((await chips.last().boundingBox()).y > (await chips.first().boundingBox()).y);
    await thread.locator("textarea").fill("Check the peaks.\nCompare the slopes.\nReview the seams.");
    await checkNotice();

    // Empty uploads fail. Fail the next send too, adding an inline error to the draft.
    await attach("valley.txt", "");
    await toast.getByText("Could not upload attachment right now.").waitFor();
    await checkNotice();
    await page.route(`**/c/${id}/messages?attach=*`, (route) => route.fulfill({ status: 503 }));
    await thread.getByRole("button", { name: "Send" }).tap();
    await thread.getByText("Could not send your message. Try again.").waitFor();
    await checkNotice();
    await toast.getByRole("button", { name: "Close" }).tap();
    assert.equal(await toast.count(), 0);
  });
}
