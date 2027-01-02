// The home page. An error it throws, or writes to its console (including favicon 404s), fails the part it came in.
import assert from "node:assert/strict";
import { group } from "../../crux/chrome/harness.ts";

const test = group("home", {
  covers: ["web/favicon.ico", "web/favicon.svg"],
  // Navigate inside the test after attaching favicon response/console listeners.
  open: async () => {},
  why: "a page's errors and favicon loads show only as it runs",
});

test("it opens with no error in it", async ({ page, base }) => {
  const faviconFailures = [];
  page.on("response", (resp) => {
    const pathname = new URL(resp.url()).pathname;
    if ((pathname === "/favicon.ico" || pathname === "/favicon.svg") && resp.status() >= 400) {
      faviconFailures.push(`${resp.status()} ${pathname}`);
    }
  });
  page.on("console", (msg) => {
    if (msg.type() === "error" && /favicon/i.test(`${msg.text()} ${msg.location().url}`)) {
      faviconFailures.push(`console: ${msg.text()}`);
    }
  });

  await page.goto(base, { waitUntil: "networkidle" });
  await page.locator("h1").waitFor();

  const iconLinks = await page.evaluate(() =>
    Array.from(document.querySelectorAll('link[rel="icon"]')).map((el) => ({
      href: el.getAttribute("href"),
      type: el.getAttribute("type"),
      sizes: el.getAttribute("sizes"),
    })),
  );
  assert.ok(
    iconLinks.some((l) => l.href === "/favicon.ico" && l.sizes === "16x16 32x32"),
    `missing /favicon.ico link: ${JSON.stringify(iconLinks)}`,
  );
  assert.ok(
    iconLinks.some((l) => l.href === "/favicon.svg" && l.type === "image/svg+xml"),
    `missing /favicon.svg link: ${JSON.stringify(iconLinks)}`,
  );

  for (const [path, expectedType] of [
    ["/favicon.ico", "image/x-icon"],
    ["/favicon.svg", "image/svg+xml"],
  ]) {
    const resp = await fetch(new URL(path, base));
    assert.equal(resp.status, 200, `${path} status`);
    assert.equal(resp.headers.get("content-type"), expectedType, `${path} content-type`);
    assert.equal(resp.headers.get("x-content-type-options"), "nosniff", `${path} nosniff`);
    assert.equal(resp.headers.get("cache-control"), "public, max-age=300", `${path} cache-control`);
    assert.ok((await resp.arrayBuffer()).byteLength > 0, `${path} non-empty`);
  }

  assert.deepEqual(faviconFailures, [], `unexpected favicon failures: ${faviconFailures.join(", ")}`);
});
