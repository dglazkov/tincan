// arch: none — run the seven topics with the same rules in one Node test process (crux#686).
// Each file is also a standalone test. Keep collab-reads, with its own rules, separate.

import "./collab.test.mts";
import "./collab-handoffs.test.mts";
import "./collab-claims.test.mts";
import "./collab-prune.test.mts";
import "./collab-progress.test.mts";
import "./collab-delegation.test.mts";
import "./collab-tasks.test.mts";
