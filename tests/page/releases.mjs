// What's new on the home page: its button, its dot and the notes it opens. The log is as releases/ has it in the first
// part, so that this holds with each release that is written, and one made up here in the second.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { group } from "../../crux/chrome/harness.ts";

const read = (file) => JSON.parse(readFileSync(new URL(`../../${file}`, import.meta.url), "utf8"));
const { id, name, log } = read("products.json").products.find((product) => product.page === "/");

// Each part opens the page itself, once what the server answers is settled.
const test = group("releases", { covers: ["src", "products.json", "releases"], each: true, open: () => {}, why: "the part's script shows the button, once the page has loaded" });

test("What's new shows only where the log has a release", async ({ page, base }) => {
  const newest = (log && read(`releases/${id}.json`).releases[0]?.date) || null;
  await page.goto(base);
  await page.waitForFunction(() => window.nerdReleases);
  assert.equal(await page.evaluate((id) => nerdReleases.newest(id), id), newest);
  assert.equal(await page.locator("#whats-new").isVisible(), newest !== null);
});

test("a new release has a dot, and What's new opens its notes", async ({ page, base }) => {
  const date = new Date().toISOString().slice(0, 10);
  const release = { date, features: [{ title: "Say hello", words: "Open **Hello**." }], also: [], fixes: [] };
  await page.route(`**/nerd/releases/${id}/newest.json`, (route) => route.fulfill({ json: { date } }));
  await page.route(`**/nerd/releases/${id}.json`, (route) => route.fulfill({ json: { name, releases: [release] } }));
  await page.goto(base);
  const dot = page.locator("#whats-new [data-nerd-dot]");
  await dot.waitFor();
  await page.locator("#whats-new").click();
  await page.getByRole("dialog").getByText("Say hello").waitFor();
  await dot.waitFor({ state: "detached" });
});
