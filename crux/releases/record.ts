// The recorder of a release's clips (crux#813): it films a page while something is done on it, and writes the clip and its
// first picture as the check wants them, so that a robot's script says only what to show. GUIDE.md says when a clip helps,
// what to show in it, and how to look at it: Film a clip.
//
//   import { launch } from "../crux/chrome/launch.ts";
//   import { record } from "../crux/releases/record.ts";
//   const browser = await launch();                            // not { reader: true }, whose pages count as visits
//   const page = await (await browser.newContext({ viewport: { width: 1280, height: 720 } })).newPage();
//   await page.goto("https://music.glazkov.ai/dusk/");
//   ...                                                        // all that comes before what the clip shows
//   console.log(await record(page, "releases/dusk/keys", async () => {
//     ...                                                      // what it shows, 10 seconds at most
//   }));
//   await browser.close();
//
// It films by DevTools' Page.startScreencast, where Chrome gives a picture each time that the page draws, with its time, and
// none while nothing moves. Those are laid out at 24 a second by their times, so a page that draws slowly plays at its own
// pace. The pictures are of the page at one pixel for each of its own, whatever deviceScaleFactor is (Chrome 156), so a
// wide viewport is what makes a sharp clip, and the pointer isn't in them.
//
// It runs ffmpeg, which is on the machine that films and in no image, and runs in no product's page: it doesn't ship.

import { spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import type { launch } from "../chrome/launch.ts";

type Browser = Awaited<ReturnType<typeof launch>>;
type Page = Awaited<ReturnType<Awaited<ReturnType<Browser["newContext"]>>["newPage"]>>;

// What the check takes, by the names that src/lib.rs has them by: record.test.mts holds the two together.
export const CLIP_BYTES = 500_000;
export const CLIP_SECONDS = 10;
export const PICTURE_BYTES = 100_000;

/** The widest a clip is, in pixels: a wider page is made smaller. */
export const WIDTH = 960;
/** Pictures a second. */
export const RATE = 24;

/** The qualities that a film is tried at, x264's crf, the best first: at the last, small words are still read. */
const FILM = [20, 23, 26, 29, 32, 35];
/** And those of its picture, ffmpeg's q of a JPEG. */
const PICTURE = [3, 5, 8, 12, 18];

/** Films `page` while `act` is done on it, and writes the clip `to` names, as `releases/dusk/keys`: `keys.mp4` and its first
 * picture, `keys.jpg`, in place of those that were there. Gives a line that says what it wrote, and how large.
 *
 * It fails, writing neither and leaving those that were there, where `act` fails or takes longer than a clip may last, where
 * nothing on the page moved, where the clip is too large even at the lowest quality, and where there is no ffmpeg. */
export async function record(page: Page, to: string, act: () => Promise<unknown>): Promise<string> {
  const name = basename(to);
  if (!/^[a-z0-9][a-z0-9-]{0,63}$/.test(name)) {
    throw new Error(`${JSON.stringify(name)} is no clip's name: lower-case letters, digits and dashes, 64 at most, as releases/dusk/keys has keys`);
  }
  encoder();
  if (!(await page.evaluate("navigator.webdriver"))) {
    throw new Error("the page takes itself for a reader's, so filming it would count as a visit: open it with launch(), not launch({ reader: true })");
  }
  const { pictures, seconds } = await film(page, act);
  const folder = mkdtempSync(join(tmpdir(), "crux-record-"));
  try {
    const clip = smallest(FILM, CLIP_BYTES, (crf) => join(folder, `${crf}.mp4`), (crf, file) => encode(pictures, file, [
      // No word of what made it, its length in its header, and that header first, so that it plays as it comes. It is made of
      // pictures alone, so it has no sound.
      "-map_metadata", "-1", "-c:v", "libx264", "-preset", "slow", "-crf", `${crf}`, "-profile:v", "high", "-r", `${RATE}`, "-movflags", "+faststart",
      // Chrome's pictures are JPEG's full range and BT.601. A film is BT.709, and says so, or its colors are off beside its picture's.
      ...scaled("out_range=tv:out_color_matrix=bt709,format=yuv420p,setparams=range=tv:colorspace=bt709:color_primaries=bt709:color_trc=bt709"),
    ]));
    if (!clip.fits) {
      throw new Error(`${to}.mp4 would be ${kb(clip.bytes)} at the lowest quality, where ${kb(CLIP_BYTES)} is the most: film less of what moves, for a shorter time or in a smaller viewport`);
    }
    const picture = smallest(PICTURE, PICTURE_BYTES, (q) => join(folder, `${q}.jpg`), (q, file) =>
      encode(pictures.slice(0, 1), file, ["-frames:v", "1", "-map_metadata", "-1", "-q:v", `${q}`, ...scaled("out_range=pc,format=yuvj420p")]));
    if (!picture.fits) throw new Error(`${to}.jpg would be ${kb(picture.bytes)} at the lowest quality, where ${kb(PICTURE_BYTES)} is the most: film a smaller viewport`);
    mkdirSync(dirname(to), { recursive: true });
    copyFileSync(clip.file, `${to}.mp4`);
    copyFileSync(picture.file, `${to}.jpg`);
    const lowered = clip.lowered ? `, its quality lowered ${clip.lowered === 1 ? "once" : `${clip.lowered} times`} to fit` : "";
    return `wrote ${to}.mp4, ${seconds.toFixed(1)} s, ${kb(clip.bytes)}${lowered}, and ${to}.jpg, ${kb(picture.bytes)}`;
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
}

const kb = (bytes: number) => `${Math.ceil(bytes / 1000)} KB`;

/** Makes a film as wide as a clip may be, or as its page where that is less, each side even, as H.264 has it. */
const scaled = (more: string) => ["-vf", `scale=w='trunc(min(${WIDTH},iw)/2)*2':h=-2:flags=lanczos+accurate_rnd+full_chroma_int:in_range=pc:in_color_matrix=bt601:${more}`];

/** The page's pictures while `act` is done on it, laid out at RATE a second. */
async function film(page: Page, act: () => Promise<unknown>): Promise<{ pictures: Buffer[]; seconds: number }> {
  const drawn: { at: number; data: Buffer; size: string }[] = [];
  const cdp = await page.context().newCDPSession(page);
  try {
    let began = Infinity;
    cdp.on("Page.screencastFrame", ({ data, metadata, sessionId }) => {
      // Chrome waits for this before it gives another.
      cdp.send("Page.screencastFrameAck", { sessionId }).catch(() => {});
      const at = metadata.timestamp ?? Date.now() / 1000;
      // Past a clip's length there is no use for more, however long `act` goes on.
      if (at <= began + CLIP_SECONDS + 1) drawn.push({ at, data: Buffer.from(data, "base64"), size: `${metadata.deviceWidth} by ${metadata.deviceHeight}` });
    });
    await cdp.send("Page.startScreencast", { format: "jpeg", quality: 95 });
    // Chrome gives the page as it stands at once, moving or not.
    for (let waited = 0; !drawn.length; waited += 10) {
      if (waited >= 10_000) throw new Error("Chrome gave no picture of the page in 10 s");
      await sleep(10);
    }
    // Chrome's times and these are of one clock, this machine's.
    const start = Date.now();
    began = start / 1000;
    await act();
    const took = (Date.now() - start) / 1000;
    await cdp.send("Page.stopScreencast");
    if (took > CLIP_SECONDS) throw new Error(`what was done on the page took ${took.toFixed(1)} s, where a clip lasts ${CLIP_SECONDS} s at most: show less, or do more of it before the clip`);
    const sizes = [...new Set(drawn.map(({ size }) => size))];
    if (sizes.length > 1) throw new Error(`the page changed its size as it was filmed, from ${sizes.join(" to ")}: set its viewport before`);
    const pictures: Buffer[] = [];
    for (let i = 0, last = 0; i < Math.max(1, Math.round(took * RATE)); i++) {
      while (last + 1 < drawn.length && drawn[last + 1].at <= began + i / RATE) last++;
      pictures.push(drawn[last].data);
    }
    if (pictures.every((picture) => picture.equals(pictures[0]))) throw new Error("nothing moved on the page as it was filmed: wait, in what is done on it, until what the clip shows is seen");
    return { pictures, seconds: pictures.length / RATE };
  } finally {
    await cdp.detach().catch(() => {});
  }
}

/** Fails, saying what is missing, where this machine can't make a clip. */
function encoder() {
  const { error, stdout } = spawnSync("ffmpeg", ["-hide_banner", "-encoders"], { encoding: "utf8", timeout: 60_000 });
  if ((error as NodeJS.ErrnoException | undefined)?.code === "ENOENT") throw new Error("ffmpeg isn't on this machine, and the recorder makes a clip with it: on Ubuntu, `sudo apt install ffmpeg` installs it");
  if (error) throw error;
  if (!stdout.includes(" libx264 ")) throw new Error("this machine's ffmpeg has no libx264, which the recorder makes a clip with");
}

/** Has ffmpeg make `file` of the pictures, RATE of them a second. */
function encode(pictures: Buffer[], file: string, how: string[]) {
  const { error, status, stderr } = spawnSync(
    "ffmpeg",
    ["-hide_banner", "-loglevel", "error", "-y", "-f", "image2pipe", "-c:v", "mjpeg", "-framerate", `${RATE}`, "-i", "-", ...how, file],
    { input: Buffer.concat(pictures), encoding: "utf8", timeout: 120_000 },
  );
  if (error || status !== 0 || !existsSync(file)) throw new Error(`ffmpeg made no ${basename(file)}: ${error?.message ?? stderr}`);
}

/** Makes a file at the best of `qualities` at which it is no larger than `most`, and gives it, with how many better ones it was
 * lowered past; or at the last of them, where it fits at none. As each is smaller than the one before it, not all are tried. */
export function smallest(qualities: number[], most: number, named: (quality: number) => string, make: (quality: number, file: string) => void) {
  const made = (lowered: number) => {
    const file = named(qualities[lowered]);
    make(qualities[lowered], file);
    const bytes = statSync(file).size;
    return { file, bytes, lowered, fits: bytes <= most };
  };
  const first = made(0);
  if (first.fits) return first;
  let best = made(qualities.length - 1);
  for (let over = 0; best.fits && best.lowered - over > 1; ) {
    const between = made(Math.floor((over + best.lowered) / 2));
    if (between.fits) best = between;
    else over = between.lowered;
  }
  return best;
}
