// What usage.json counts, heard as the page posts it. Where you add a probe, do here what sets it off, as a person does
// it: this fails for one that never goes off. crux/usage/GUIDE.md says more, under "Test it".
import { readFileSync } from "node:fs";
import { group } from "../../crux/chrome/harness.ts";
import { heard } from "../../crux/usage/heard.ts";

const LIST = JSON.parse(readFileSync(new URL("../../usage.json", import.meta.url), "utf8"));

// A tab each, as only a tab can be hidden, which is when a page posts the last it counted. The part opens the page itself,
// once it is heard.
const test = group("usage", { covers: ["usage.json", "products.json"], tab: true, each: true, open: () => {}, why: "a probe is counted by the page's script alone" });

test("each probe of usage.json goes off", async ({ page, base }) => {
  const usage = await heard(page, LIST);
  await page.goto(base);
  await usage.all();
});
