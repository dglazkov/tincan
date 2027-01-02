// What's new on the home page: its button, its dot and the notes it opens. The log is as releases/ has it in the first
// part, so that this holds with each release that is written, and one made up here in the second.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { group } from "../../crux/chrome/harness.ts";

const read = (file) => JSON.parse(readFileSync(new URL(`../../${file}`, import.meta.url), "utf8"));
const { id, name, log } = read("products.json").products.find((product) => product.page === "/");

// Each part opens the page itself, once what the server answers is settled.
const test = group("releases", {
  covers: ["src", "design", "web", "products.json", "releases"],
  each: true,
  open: () => {},
  why: "the part's script shows the button, once the page has loaded",
});

const VIEWPORTS = [
  { name: "desktop light", width: 1440, height: 900, colorScheme: "light" },
  { name: "desktop dark", width: 1440, height: 900, colorScheme: "dark" },
  { name: "phone light", width: 390, height: 844, colorScheme: "light" },
  { name: "phone dark", width: 390, height: 844, colorScheme: "dark" },
];

async function assertDotSpacing(page) {
  for (const vp of VIEWPORTS) {
    await page.setViewportSize({ width: vp.width, height: vp.height });
    await page.emulateMedia({ colorScheme: vp.colorScheme });
    const layout = await page.evaluate(() => {
      const button = document.querySelector("#whats-new");
      const dot = button?.querySelector("[data-nerd-dot]");
      const textNode = [...(button?.childNodes || [])].find(
        (node) => node.nodeType === Node.TEXT_NODE && node.textContent.trim().length > 0,
      );
      if (!button || !dot || !textNode) return null;
      const range = document.createRange();
      range.selectNodeContents(textNode);
      const text = range.getBoundingClientRect();
      const mark = dot.getBoundingClientRect();
      const feedback = document.querySelector("#feedback")?.getBoundingClientRect() || null;
      const overlapX = Math.max(0, Math.min(text.right, mark.right) - Math.max(text.left, mark.left));
      const overlapY = Math.max(0, Math.min(text.bottom, mark.bottom) - Math.max(text.top, mark.top));
      const probe = document.createElement("span");
      probe.style.backgroundColor = "var(--blazer-color-accent)";
      probe.style.position = "absolute";
      probe.style.visibility = "hidden";
      document.body.append(probe);
      const accentColor = getComputedStyle(probe).backgroundColor;
      probe.remove();
      const dotStyle = getComputedStyle(dot);
      return {
        overlapX,
        overlapY,
        gapX: mark.left - text.right,
        dotPosition: dotStyle.position,
        dotWidth: mark.width,
        dotHeight: mark.height,
        dotColor: dotStyle.backgroundColor,
        accentColor,
        dotCenterDeltaY: Math.abs((text.top + text.bottom) / 2 - (mark.top + mark.bottom) / 2),
        feedbackCenterDeltaY: feedback
          ? Math.abs((text.top + text.bottom) / 2 - (feedback.top + feedback.bottom) / 2)
          : null,
      };
    });
    assert.ok(layout, `${vp.name}: missing #whats-new text or [data-nerd-dot]`);
    assert.equal(
      layout.overlapX * layout.overlapY,
      0,
      `${vp.name}: expected 0px text/dot overlap, got ${layout.overlapX}x${layout.overlapY}px`,
    );
    assert.ok(
      layout.gapX >= 4,
      `${vp.name}: expected >=4px gap between text and dot, got ${layout.gapX}px`,
    );
    assert.equal(layout.dotPosition, "static", `${vp.name}: dot should sit inline`);
    assert.equal(layout.dotWidth, 6, `${vp.name}: expected 6px dot width`);
    assert.equal(layout.dotHeight, 6, `${vp.name}: expected 6px dot height`);
    assert.equal(layout.dotColor, layout.accentColor, `${vp.name}: dot should use --blazer-color-accent`);
    assert.ok(
      layout.dotCenterDeltaY <= 1,
      `${vp.name}: dot should align vertically with text (delta ${layout.dotCenterDeltaY}px)`,
    );
    if (layout.feedbackCenterDeltaY !== null) {
      assert.ok(
        layout.feedbackCenterDeltaY <= 1,
        `${vp.name}: What's new should align vertically with Feedback (delta ${layout.feedbackCenterDeltaY}px)`,
      );
    }
  }
}

test("What's new shows only where the log has a release", async ({ page, base }) => {
  const newest = (log && read(`releases/${id}.json`).releases[0]?.date) || null;
  await page.goto(base);
  await page.waitForFunction(() => window.nerdReleases);
  assert.equal(await page.evaluate((id) => nerdReleases.newest(id), id), newest);
  assert.equal(await page.locator("#whats-new").isVisible(), newest !== null);
});

test("What's new stays hidden when the log has no release", async ({ page, base }) => {
  await page.route(`**/nerd/releases/${id}/newest.json`, (route) => route.fulfill({ json: { date: null } }));
  const settled = page.waitForResponse(`**/nerd/releases/${id}/newest.json`);
  await page.goto(base);
  await page.waitForFunction(() => window.nerdReleases);
  await settled;
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  assert.equal(await page.evaluate((id) => nerdReleases.newest(id), id), null);
  const button = page.locator("#whats-new");
  assert.equal(await button.getAttribute("hidden"), "");
  assert.equal(await button.isVisible(), false);
  assert.equal(await button.evaluate((el) => getComputedStyle(el).display), "none");
});

test("a new release has a dot, and What's new opens its notes", async ({ page, base }) => {
  const date = new Date().toISOString().slice(0, 10);
  const release = { date, features: [{ title: "Say hello", words: "Open **Hello**." }], also: [], fixes: [] };
  await page.route(`**/nerd/releases/${id}/newest.json`, (route) => route.fulfill({ json: { date } }));
  await page.route(`**/nerd/releases/${id}.json`, (route) => route.fulfill({ json: { name, releases: [release] } }));
  await page.goto(base);
  const dot = page.locator("#whats-new [data-nerd-dot]");
  await dot.waitFor();
  await assertDotSpacing(page);
  await page.locator("#whats-new").click();
  await page.getByRole("dialog").getByText("Say hello").waitFor();
  await dot.waitFor({ state: "detached" });
});
