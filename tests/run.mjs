// The project's page tests, on crux's part chrome, each suite a directory here. Written by nerd new from crux's scaffold
// (crux.toml's server); it is the project's now. Run from the project's root, after `sh crux/chrome/ready.sh`:
//
//   crux/chrome/node_modules/.bin/tsx tests/run.mjs page
import { run } from "../crux/chrome/harness.ts";

await run({ root: new URL("..", import.meta.url), tests: new URL(".", import.meta.url) });
