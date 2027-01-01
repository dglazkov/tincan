// Shared polite live-region announcer (crux#285): creates a single visually hidden `aria-live="polite"` region on first
// use and waits 1000 ms before announcing an in-flight pending action.

import type { ReactiveController, ReactiveControllerHost } from "lit";

export const PENDING_ANNOUNCEMENT_DELAY = 1000;
export const DEFAULT_PENDING_ANNOUNCEMENT = "Loading";

let region: HTMLElement | null = null;
let reannounceTimer: ReturnType<typeof setTimeout> | undefined;

function ensureRegion(): HTMLElement | null {
  if (typeof document === "undefined") return null;
  if (region && region.isConnected) return region;
  const host = document.body ?? document.documentElement;
  if (!host) return null;
  region = document.createElement("div");
  region.setAttribute("aria-live", "polite");
  region.setAttribute("aria-atomic", "true");
  region.setAttribute("data-blazer-announcer", "");
  region.style.cssText =
    "position:fixed;width:1px;height:1px;margin:-1px;padding:0;border:0;overflow:hidden;clip-path:inset(50%);white-space:nowrap;pointer-events:none;";
  host.append(region);
  return region;
}

/** Announces `message` in the shared polite live region, creating it lazily on first use. */
export function announce(message: string): void {
  const text = message.trim();
  if (!text) return;
  const el = ensureRegion();
  if (!el) return;
  clearTimeout(reannounceTimer);
  reannounceTimer = undefined;
  if (el.textContent === text) {
    el.textContent = "";
    reannounceTimer = setTimeout(() => {
      reannounceTimer = undefined;
      if (el.isConnected) el.textContent = text;
    }, 0);
  } else {
    el.textContent = text;
  }
}

/** Waits 1000 ms while `pending` stays true and announces `pendingAnnouncement` unless cleared or disconnected sooner. */
export class PendingAnnouncer implements ReactiveController {
  private readonly host: ReactiveControllerHost & HTMLElement;
  private readonly isPending: () => boolean;
  private readonly getAnnouncement: () => string | null;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private announced = false;

  constructor(
    host: ReactiveControllerHost & HTMLElement,
    isPending: () => boolean,
    getAnnouncement: () => string | null,
  ) {
    this.host = host;
    this.isPending = isPending;
    this.getAnnouncement = getAnnouncement;
    host.addController(this);
  }

  hostConnected() {
    this.sync();
  }

  hostUpdated() {
    this.sync();
  }

  hostDisconnected() {
    this.cancel();
  }

  /** Synchronizes the 1000 ms announcement timer with the host's current `pending` and connection state. */
  sync() {
    if (this.isPending() && this.host.isConnected) {
      if (this.timer === undefined && !this.announced) {
        this.timer = setTimeout(() => {
          this.timer = undefined;
          if (!this.isPending() || !this.host.isConnected) return;
          this.announced = true;
          const raw = this.getAnnouncement();
          announce(raw === null ? DEFAULT_PENDING_ANNOUNCEMENT : raw);
        }, PENDING_ANNOUNCEMENT_DELAY);
      }
    } else {
      this.cancel();
    }
  }

  private cancel() {
    clearTimeout(this.timer);
    this.timer = undefined;
    this.announced = false;
  }
}
