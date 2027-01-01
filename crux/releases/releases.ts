// What a page shows of a product's release log (crux#812): whether something is new, which is the dot, the notes, and a
// plain card of them for a page that draws none of its own. GUIDE.md says how a page uses it; what follows is what a
// change here must keep.
//
// - A page loads this once it has loaded, as GUIDE.md's line does. It asks for the newest release's date alone, once a
//   page. The notes are asked for each time someone opens them, and a clip or its picture as it nears the view.
// - Something is new where the newest release is later than the last one opened in this browser. Where none was opened
//   here, it is for SPAN days from its date, which begins at midnight UTC everywhere.
// - What was opened is kept in localStorage, by the product's ID, as products of one project share a site. Where that is
//   refused, it is kept in memory, so that the dot goes, and comes back with the next page. It never goes back to an
//   earlier date: another tab may have shown a later release.
// - The feedback card (ts/widget) keeps the ids of the last notes sent from this browser, under ASKED, and a feature or a fix
//   may have the ids of the notes that asked for it: where one is in both, the card says You asked for this, and `get` tells
//   a page that draws its own notes (crux#827). It is asked anew each time, as a note may have been sent since. Where the
//   browser keeps nothing, nothing is marked.
// - No call rejects, and nothing is ever said in the console, whatever the server or the browser refuses: without the log,
//   a page is as it was. What Chrome itself says of a request that failed is not this script's.
// - Words of a log are put in as text, `**Name**` as bold (`words`), and a clip's name is encoded into its address: nothing
//   of a log is read as markup or as an address of its own.
// - A clip has no sound, and plays by itself while half of it or more is in view, but where Pause was pressed or the person asks for
//   less motion: then it waits for Play. A page with a look of its own ties its own <video> and button to the same rules by
//   `clip`.
// - The card is made as the feedback widget's is (ts/widget): in a shadow root, its style a sheet made in script, which a
//   content security policy lets be, and the keys pressed in it its own. Its colours are that card's.
// - The feedback card opens in the same corner, so only one of the two shows (crux#820): each says CARD on the window as it
//   is to open, and goes as it hears it. The focus stays where the person put it, and goes back to what opened the card
//   only where it was in the card.
// - A log may be 100 releases long, and a release far from the view is not laid out or drawn (content-visibility) until
//   it is near: with the processor slowed 4 times, such a log at every limit is drawn 0.4 s after it is there, and was
//   1.5 s (crux#825). 480px is about a usual release's height, which stands for its own until it is drawn.
// - The dot is styled on the element, as the button is the page's and may be in a shadow root.
//
// nerd-releases.js is this, built by the part's own esbuild, of its lock, in this directory: `sh ready.sh &&
// node_modules/.bin/esbuild releases.ts --minify --format=iife --target=es2020 --outfile=nerd-releases.js`, which
// releases.test.mts checks, and holds to a size.

/** A feature of a release: where it has a clip, `alt` says what that shows, and `video` and `picture` are its addresses.
 * `asked` is whether a note sent from this browser asked for it. */
type Feature = { title: string; words: string; clip?: string; alt?: string; video?: string; picture?: string; asked: boolean };
/** `fixesAsked` is that of each fix, in their order. */
type Release = { date: string; features: Feature[]; also: string[]; fixes: string[]; fixesAsked: boolean[] };
type Log = { name: string; releases: Release[] };

declare global {
  interface Window {
    nerdReleases: {
      /** The newest release's date, as "2026-12-26": null where the product has no log, or the server can't be asked. */
      newest(id: string): Promise<string | null>;
      /** Whether the product has something new for this browser: whether to show the dot. */
      isNew(id: string): Promise<boolean>;
      /** The product's name and its releases, the newest first, with what was asked for from this browser: null where they
       * can't be read. */
      get(id: string): Promise<Log | null>;
      /** Says that the notes were opened: the newest that `get` gave is new here no more. */
      opened(id: string): Promise<void>;
      /** Words of a log as nodes to put in a page: text, and a control's name in a <b>. */
      words(text: string): (Text | HTMLElement)[];
      /** Has `video` show a feature's clip, and `button` pause and play it, saying which. */
      clip(feature: Feature, video: HTMLVideoElement, button: HTMLElement): void;
      /** Opens the plain card. */
      open(id: string): void;
      /** Ties a page's own button to the log: shown where there is one, with the dot, opening the card. */
      button(id: string, button: HTMLElement): Promise<void>;
    };
  }
}

/** How many days a release is new in a browser that has opened none. */
const SPAN = 14;
/** How long a request may take, in milliseconds. */
const WAIT = 2e4;

const doc = document;
const address = (id: string) => "/nerd/releases/" + encodeURIComponent(id);

/** What the server answers, or null for anything else. */
const ask = async (path: string) => {
  try {
    const answer = await fetch(path, { signal: AbortSignal.timeout(WAIT) });
    return answer.ok ? await answer.json() : null;
  } catch {
    return null;
  }
};

/** What this browser keeps under a name, or nothing where it is refused. */
const kept = (name: string) => {
  try {
    return localStorage.getItem(name);
  } catch {}
};

/** What was opened in this page, for where the browser keeps nothing. */
const seen: Record<string, string> = {};
const key = (id: string) => "nerd-releases." + id;
/** The date of the last release opened in this browser, or "" for none. */
const last = (id: string) => kept(key(id)) || seen[id] || "";

/** Whether a release of this date is new here. */
const fresh = (id: string, date: string | null) =>
  !!date && (last(id) ? date > last(id) : Date.now() - Date.parse(date) < SPAN * 864e5);

const dates: Record<string, Promise<string | null>> = {};
/** Asked once a page, but again where there was none, as a page asks before it is signed in, or with no connection. */
const newest = (id: string) =>
  (dates[id] ||= ask(address(id) + "/newest.json").then((answer) => {
    const date = answer?.date || null;
    if (!date) delete dates[id];
    return date;
  }));

/** Where the feedback card keeps the ids of the last notes sent from this browser, a space between them. */
const ASKED = "nerd-feedback.asked";

/** What `get` gave last, of each product. */
const logs: Record<string, Promise<Log | null>> = {};
const get = (id: string) =>
  (logs[id] = ask(address(id) + ".json").then((log: Log | null) => {
    if (!log?.releases) return null;
    const sent = (kept(ASKED) || "").split(" ");
    // As it is served, what was asked for has the ids of its notes, and a release has a list of them for each fix.
    const asked = (ids: unknown) => !!(ids as string[] | undefined)?.some((id) => sent.includes(id));
    for (const release of log.releases) {
      release.fixesAsked = release.fixes.map((_, at) => asked(release.fixesAsked?.[at]));
      for (const feature of release.features) {
        feature.asked = asked(feature.asked);
        if (!feature.clip) continue;
        const at = address(id) + "/" + encodeURIComponent(feature.clip);
        feature.video = at + ".mp4";
        feature.picture = at + ".jpg";
      }
    }
    return log;
  }));

/** Each button's dot, drawn again as something is opened, in this tab or another. */
const dots: (() => void)[] = [];
const redraw = () => dots.forEach((dot) => dot());
addEventListener("storage", redraw);

const opened = async (id: string) => {
  const date = (await (logs[id] || get(id)))?.releases[0]?.date;
  if (!date || date < last(id)) return;
  seen[id] = date;
  try {
    localStorage.setItem(key(id), date);
  } catch {}
  redraw();
};

const el = <K extends keyof HTMLElementTagNameMap>(tag: K, cls = "", ...inside: (Node | string)[]) => {
  const e = doc.createElement(tag);
  if (cls) e.className = cls;
  e.append(...inside);
  return e;
};

const words = (text: string) =>
  text.split(/\*\*(\S(?:.*?\S)?)\*\*/).map((part, i) => (i % 2 ? el("b", "", part) : doc.createTextNode(part)));

const clip = ({ video: film, picture, alt }: Feature, video: HTMLVideoElement, button: HTMLElement) => {
  const calm = matchMedia("(prefers-reduced-motion: reduce)");
  let held: boolean;
  // The two observers below are told in no order, and an address given to a video that plays stops it: so it has its own first.
  const load = () => {
    if (video.src) return;
    video.poster = picture!;
    video.src = film!;
  };
  const play = () => {
    load();
    video.play().catch(() => {});
  };
  const say = () => (button.textContent = video.paused ? "Play" : "Pause");
  video.muted = video.loop = video.playsInline = true;
  video.preload = "none";
  video.role = "img";
  video.ariaLabel = alt || "";
  for (const type of ["play", "pause"]) video.addEventListener(type, say);
  button.addEventListener("click", () => {
    held = !video.paused;
    if (held) video.pause();
    else play();
  });
  say();
  new IntersectionObserver((all, near) => {
    if (!all.some((entry) => entry.isIntersecting)) return;
    near.disconnect();
    load();
  }, { scrollMargin: "400px" } as IntersectionObserverInit).observe(video);
  // Told as it passes the one threshold, either way, so the threshold is what is compared: in view is half of it or more.
  new IntersectionObserver((all) => {
    if (all.at(-1)!.intersectionRatio < 0.5) video.pause();
    else if (!held && !calm.matches) play();
  }, { threshold: 0.5 }).observe(video);
};

const STYLE = `
:host { all: initial; }
.panel {
  --bg: #ffffff; --fg: #1f1f1f; --dim: #5f6368; --line: rgba(0, 0, 0, 0.12); --well: #f3f4f6; --ring: #1a73e8;
  position: fixed; right: 16px; bottom: 16px; z-index: 2147483647; box-sizing: border-box;
  width: min(480px, calc(100vw - 32px)); max-height: min(760px, calc(100vh - 32px)); max-height: min(760px, calc(100dvh - 32px));
  overflow: hidden auto; overscroll-behavior: contain; border: 1px solid var(--line); border-radius: 14px; outline: 0;
  background: var(--bg); color: var(--fg); box-shadow: 0 8px 28px rgba(0, 0, 0, 0.18), 0 1px 3px rgba(0, 0, 0, 0.1);
  font: 14px/1.5 system-ui, -apple-system, "Segoe UI", Roboto, sans-serif; overflow-wrap: anywhere; color-scheme: light;
}
@media (prefers-color-scheme: dark) {
  .panel {
    --bg: #202124; --fg: #e8eaed; --dim: #9aa0a6; --line: rgba(255, 255, 255, 0.14); --well: #2d2e31; --ring: #8ab4f8;
    box-shadow: 0 8px 28px rgba(0, 0, 0, 0.5); color-scheme: dark;
  }
}
.head { position: sticky; top: 0; z-index: 1; display: flex; align-items: center; justify-content: space-between; gap: 12px;
  padding: 10px 8px 10px 20px; border-bottom: 1px solid var(--line); background: var(--bg); }
h2, h3, h4, p, ul, figure { margin: 0; }
h2 { font-size: 16px; line-height: 1.4; }
h3 { color: var(--dim); font-size: 13px; }
h4 { margin-bottom: 4px; font-size: 15px; line-height: 1.4; }
h2, h3, h4, b { font-weight: 600; }
article { display: grid; grid-template-columns: minmax(0, 1fr); gap: 20px; padding: 16px 20px 24px; }
article + article { border-top: 1px solid var(--line); }
article { content-visibility: auto; contain-intrinsic-size: auto 480px; }
.note { padding: 20px; color: var(--dim); }
.asked { color: var(--ring); font-size: 13px; font-weight: 600; }
ul { padding-left: 18px; }
li + li { margin-top: 6px; }
figure { display: grid; justify-items: end; gap: 6px; margin-top: 10px; }
video { display: block; width: 100%; max-height: 60vh; aspect-ratio: auto 16 / 10; border-radius: 8px; background: var(--well); }
button { all: unset; box-sizing: border-box; padding: 5px 14px; border-radius: 999px; background: var(--well); font-size: 13px;
  font-weight: 600; cursor: pointer; }
button:hover { box-shadow: inset 0 0 0 1px var(--line); }
button:focus-visible { outline: 2px solid var(--ring); outline-offset: 1px; }
.close { flex: none; display: grid; place-items: center; width: 36px; height: 36px; padding: 0; border-radius: 50%;
  background: none; color: var(--dim); font-size: 22px; font-weight: 400; line-height: 1; }
.close:hover { background: var(--well); color: var(--fg); box-shadow: none; }
`;

/** A release's date in words, "December 26, 2026", the same day everywhere. */
const day = (date: string) => new Date(date).toLocaleDateString("en-US", { dateStyle: "long", timeZone: "UTC" });

/** What marks a feature or a fix, where it was asked for from this browser. */
const mark = (asked?: boolean) => (asked ? el("p", "asked", "You asked for this") : "");

const drawn = ({ date, features, also, fixes, fixesAsked }: Release) => {
  const article = el("article", "", el("h3", "", day(date)));
  for (const feature of features) {
    const section = el("section", "", el("h4", "", feature.title), mark(feature.asked), el("p", "", ...words(feature.words)));
    if (feature.clip) {
      const [video, button] = [el("video"), el("button")];
      clip(feature, video, button);
      section.append(el("figure", "", video, button));
    }
    article.append(section);
  }
  for (const [title, lines, asked] of [["Also new", also, []], ["Fixes", fixes, fixesAsked]] as const)
    if (lines.length)
      article.append(el("section", "", el("h4", "", title), el("ul", "", ...lines.map((line, at) => el("li", "", ...words(line), mark(asked[at]))))));
  return article;
};

/** The open card: the product it is of, and how it is closed and gone back to. `aside` is closed for another card. */
let card: { id: string; close(aside?: boolean): void; focus(): void } | undefined;

const CARD = "nerd-card";
addEventListener(CARD, () => card?.close(true));

const open = async (id: string, opener?: HTMLElement) => {
  if (card?.id == id) return card.focus();
  dispatchEvent(new Event(CARD));
  // The element itself, where it is in a shadow root.
  let from = opener || doc.activeElement;
  while (!opener && from?.shadowRoot?.activeElement) from = from.shadowRoot.activeElement;

  const host = el("div");
  host.id = "nerd-releases";
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(STYLE);
  const root = host.attachShadow({ mode: "open" });
  root.adoptedStyleSheets = [sheet];
  const title = el("h2", "", "What's new");
  title.id = "title";
  const x = el("button", "close", "×");
  x.ariaLabel = "Close";
  const note = el("p", "note", "Loading…");
  note.role = "status";
  const panel = el("div", "panel", el("div", "head", title, x), note);
  panel.role = "dialog";
  panel.setAttribute("aria-labelledby", title.id);
  // So that a click on its words leaves the keys with it, Escape among them.
  panel.tabIndex = -1;
  const mine = {
    id,
    close(aside?: boolean) {
      const back = !aside || doc.activeElement == host;
      host.remove();
      card = undefined;
      if (back && from?.isConnected) (from as HTMLElement).focus();
    },
    focus: () => x.focus(),
  };
  x.addEventListener("click", () => mine.close());
  for (const type of ["keydown", "keypress", "keyup"])
    panel.addEventListener(type, (e) => {
      e.stopPropagation();
      if (type == "keydown" && (e as KeyboardEvent).key == "Escape") mine.close();
    });
  root.append(panel);
  doc.body.append(host);
  card = mine;
  x.focus();

  const log = await get(id);
  if (card != mine) return;
  if (log) title.textContent += " in " + log.name;
  if (log?.releases.length) note.replaceWith(...log.releases.map(drawn));
  else note.textContent = log ? "There's nothing new yet." : "The notes can't be loaded now. Close this, and try again later.";
  opened(id);
};

window.nerdReleases ||= {
  newest,
  isNew: async (id) => fresh(id, await newest(id)),
  get,
  opened,
  words,
  clip,
  open: (id) => void open(id),
  async button(id, button) {
    const date = await newest(id);
    if (!date) return;
    const dot = el("span");
    dot.dataset.nerdDot = "";
    dot.style.cssText =
      "position:absolute;top:-3px;right:-3px;width:10px;height:10px;border-radius:50%;background:#1a73e8;pointer-events:none";
    const draw = () => {
      if (fresh(id, date)) {
        button.append(dot);
        button.setAttribute("aria-description", "Something new");
      } else {
        dot.remove();
        button.removeAttribute("aria-description");
      }
    };
    if (getComputedStyle(button).position == "static") button.style.position = "relative";
    button.addEventListener("click", () => open(id, button));
    dots.push(draw);
    draw();
    button.hidden = false;
  },
};

export {};
