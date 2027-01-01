// Focus recovery primitives (crux#284): tracks when a bound element or its subtree holds focus across shadow roots,
// and restores focus on a microtask to a configured fallback or nearest surviving focusable sibling when that element
// disconnects or loses focusability, skipping recovery if another control or overlay already took focus.

import type { ReactiveController, ReactiveControllerHost } from "lit";
import { composedContains, getDeepActiveElement, isInActiveOverlay } from "./layers.ts";

export interface FallbackSnapshot {
  container: Node;
  nextSibling: Node | null;
  prevSibling: Node | null;
  index: number;
}

export type FallbackTarget = HTMLElement | null | undefined;
export type FallbackResolver = () => FallbackTarget | FallbackTarget[];

export interface FocusRecoveryTargetOptions {
  /** Explicit fallback element(s) tried in order before nearest surviving focusable sibling. */
  fallback?: FallbackResolver;
  /** Whether focus recovery is currently enabled. Default `true`. */
  enabled?: () => boolean;
  /** Called after focus moves to a recovered element. */
  onRecover?: (target: HTMLElement) => void;
}

export interface FocusRecoveryOptions extends FocusRecoveryTargetOptions {
  /** Single element to track; defaults to the controller's host when neither `target`, `items`, nor `bind()` is used. */
  target?: () => HTMLElement | null;
  /** Dynamic list of elements to track across host updates (for example chips, rows, or tabs). */
  items?: () => HTMLElement[];
}

const FOCUSABLE_SELECTOR =
  'a[href], area[href], button, input:not([type="hidden"]), select, textarea, summary, [contenteditable]:not([contenteditable="false"]), [tabindex]';

export function isElementDisabled(el: HTMLElement): boolean {
  if ((el as HTMLButtonElement).disabled) return true;
  if (el.hasAttribute("disabled") || el.getAttribute("aria-disabled") === "true") return true;
  for (let cur = el.parentElement; cur; cur = cur.parentElement) {
    if (cur instanceof HTMLFieldSetElement && cur.disabled) {
      const legend = [...cur.children].find((child) => child instanceof HTMLLegendElement);
      if (!legend || !legend.contains(el)) return true;
    }
  }
  return false;
}

export function isElementVisibleAndActive(el: HTMLElement): boolean {
  if (!el.isConnected) return false;
  for (let cur: Node | null = el; cur; cur = cur instanceof ShadowRoot ? cur.host : cur.parentNode) {
    if (cur instanceof HTMLElement && (cur.hidden || cur.inert)) return false;
  }
  const style = getComputedStyle(el);
  if (style.display === "none" || style.visibility === "hidden") return false;
  return el.getClientRects().length > 0;
}

export function isFocusableCandidate(el: HTMLElement, requireTabbable: boolean): boolean {
  if (!isElementVisibleAndActive(el) || isElementDisabled(el)) return false;
  if (el.shadowRoot?.delegatesFocus) {
    const inner = [...el.shadowRoot.querySelectorAll<HTMLElement>("*")];
    return inner.some((child) => isFocusableCandidate(child, requireTabbable));
  }
  const tabIndexAttr = el.getAttribute("tabindex");
  if (requireTabbable && tabIndexAttr === "-1") return false;
  if (el.matches(FOCUSABLE_SELECTOR)) {
    if (tabIndexAttr !== null && Number.isNaN(Number(tabIndexAttr))) return false;
    return true;
  }
  return false;
}

export function findFocusableInside(root: Node, exclude: HTMLElement | null, reverse = false): HTMLElement | null {
  if (root instanceof HTMLElement) {
    if (exclude && (root === exclude || composedContains(exclude, root))) return null;
    if (isFocusableCandidate(root, true)) return root;
  }
  const children = root instanceof Element || root instanceof DocumentFragment ? [...root.children] : [];
  if (reverse) children.reverse();
  for (const child of children) {
    const found = findFocusableInside(child, exclude, reverse);
    if (found) return found;
  }
  if (root instanceof Element && root.shadowRoot) {
    const found = findFocusableInside(root.shadowRoot, exclude, reverse);
    if (found) return found;
  }
  return null;
}

/** Collects tabbable elements under `root` in composed DOM and `<slot>` order for modal focus trapping. */
export function collectTabbables(root: Node): HTMLElement[] {
  const result: HTMLElement[] = [];
  const visited = new Set<Node>();

  const walk = (node: Node) => {
    if (visited.has(node)) return;
    visited.add(node);

    if (node instanceof HTMLElement) {
      if (node.hidden || node.inert) return;
      const tabIndexAttr = node.getAttribute("tabindex");
      if (node.shadowRoot) {
        if (tabIndexAttr === "-1") return;
        if (!node.shadowRoot.delegatesFocus && isFocusableCandidate(node, true)) {
          result.push(node);
        }
        walk(node.shadowRoot);
      } else if (isFocusableCandidate(node, true)) {
        result.push(node);
      }
    }

    if (node instanceof HTMLSlotElement) {
      const assigned = node.assignedElements({ flatten: true });
      if (assigned.length > 0) {
        for (const el of assigned) walk(el);
        return;
      }
    }

    if (node instanceof Element || node instanceof DocumentFragment) {
      for (const child of node.children) {
        walk(child);
      }
    }
  };

  walk(root);
  return result;
}

export function captureSnapshots(start: Node | null): FallbackSnapshot[] {
  const snapshots: FallbackSnapshot[] = [];
  let cur: Node | null = start;
  while (cur && cur !== document) {
    const parent: Node | null = cur instanceof ShadowRoot ? cur.host : cur.parentNode;
    if (!parent || parent === document) break;
    if (!(cur instanceof ShadowRoot)) {
      const index = [...parent.childNodes].indexOf(cur as ChildNode);
      snapshots.push({
        container: parent,
        nextSibling: cur.nextSibling,
        prevSibling: cur.previousSibling,
        index: index >= 0 ? index : 0,
      });
    }
    cur = parent;
  }
  return snapshots;
}

export function findSurvivingFocusable(snapshots: FallbackSnapshot[], exclude: HTMLElement | null): HTMLElement | null {
  for (const { container, nextSibling, prevSibling, index } of snapshots) {
    if (!container.isConnected) continue;
    for (let sib: Node | null = nextSibling; sib; sib = sib.nextSibling) {
      const found = findFocusableInside(sib, exclude, false);
      if (found) return found;
    }
    for (let sib: Node | null = prevSibling; sib; sib = sib.previousSibling) {
      const found = findFocusableInside(sib, exclude, true);
      if (found) return found;
    }
    // If immediate siblings also disconnected, scan surviving children around the original index.
    const children = [...container.childNodes];
    for (let i = Math.min(index, children.length); i < children.length; i++) {
      const found = findFocusableInside(children[i]!, exclude, false);
      if (found) return found;
    }
    for (let i = Math.min(index - 1, children.length - 1); i >= 0; i--) {
      const found = findFocusableInside(children[i]!, exclude, true);
      if (found) return found;
    }
    const inside = findFocusableInside(container, exclude, false);
    if (inside) return inside;
  }
  return document.body ? findFocusableInside(document.body, exclude, false) : null;
}

function tryFocus(el: HTMLElement): boolean {
  if (!isFocusableCandidate(el, false)) return false;
  el.focus();
  const active = getDeepActiveElement();
  return !!active && (active === el || composedContains(el, active));
}

function collectRoots(el: HTMLElement): Node[] {
  const roots: Node[] = [];
  let cur: Node | null = el;
  while (cur) {
    const root = cur.getRootNode();
    if (root && !roots.includes(root)) roots.push(root);
    if (root instanceof ShadowRoot) {
      cur = root.host;
    } else {
      break;
    }
  }
  if (!roots.includes(document)) roots.push(document);
  return roots;
}

interface TrackedHandle {
  stop: () => void;
  checkDisconnect: () => void;
}

function createTracker(el: HTMLElement, options: FocusRecoveryTargetOptions): TrackedHandle {
  let disposed = false;
  let holdingFocus = false;
  let recoveryQueued = false;
  let snapshots: FallbackSnapshot[] = [];
  const listeners = new AbortController();
  const observers = new Map<Node, MutationObserver>();

  const recoverNow = () => {
    recoveryQueued = false;
    if (disposed || !holdingFocus) return;
    if (options.enabled && !options.enabled()) {
      holdingFocus = false;
      return;
    }
    const active = getDeepActiveElement();
    // If `el` is still connected, focusable, and still holds focus (e.g. re-parented), skip recovery.
    if (el.isConnected && active && composedContains(el, active) && isFocusableCandidate(el, false)) {
      snapshots = captureSnapshots(el);
      syncObservers();
      return;
    }
    // A newly hidden control can still be active until the browser updates layout.
    // Only a different control taking focus cancels recovery.
    if (active && active !== document.body && active !== document.documentElement && !composedContains(el, active)) {
      holdingFocus = false;
      return;
    }
    if (isInActiveOverlay(active)) {
      holdingFocus = false;
      return;
    }

    holdingFocus = false;
    const raw = options.fallback?.();
    const candidates = Array.isArray(raw) ? raw : raw ? [raw] : [];
    for (const candidate of candidates) {
      if (candidate && candidate !== el && !composedContains(el, candidate) && tryFocus(candidate)) {
        options.onRecover?.(candidate);
        return;
      }
    }
    const surviving = findSurvivingFocusable(snapshots, el);
    if (surviving && tryFocus(surviving)) {
      options.onRecover?.(surviving);
    }
  };

  const scheduleRecovery = () => {
    if (disposed || !holdingFocus || recoveryQueued) return;
    recoveryQueued = true;
    queueMicrotask(recoverNow);
  };

  const onMutation = () => {
    if (disposed || !holdingFocus) return;
    if (!el.isConnected || !isFocusableCandidate(el, false)) {
      recoverNow();
      return;
    }
    const active = getDeepActiveElement();
    if (active && composedContains(el, active)) {
      snapshots = captureSnapshots(el);
    } else if (!active || active === document.body || active === document.documentElement) {
      recoverNow();
    } else {
      holdingFocus = false;
    }
  };

  const syncObservers = () => {
    if (disposed || !el.isConnected) return;
    const desired = new Set(collectRoots(el));
    for (const [root, obs] of observers) {
      if (!desired.has(root)) {
        obs.disconnect();
        observers.delete(root);
      }
    }
    for (const root of desired) {
      if (observers.has(root)) continue;
      const obs = new MutationObserver(onMutation);
      obs.observe(root, {
        childList: true,
        subtree: true,
        attributes: true,
        attributeFilter: ["disabled", "hidden", "inert", "aria-disabled"],
      });
      observers.set(root, obs);
    }
  };

  const refreshFocus = () => {
    const active = getDeepActiveElement();
    if (active && composedContains(el, active)) {
      holdingFocus = true;
      if (el.isConnected) {
        snapshots = captureSnapshots(el);
        syncObservers();
      }
    } else if (active && active !== document.body && active !== document.documentElement) {
      holdingFocus = false;
    }
  };

  if (el.isConnected) {
    snapshots = captureSnapshots(el);
    syncObservers();
  }
  refreshFocus();

  const { signal } = listeners;
  document.addEventListener(
    "focusin",
    () => {
      if (disposed) return;
      const active = getDeepActiveElement();
      if (active && composedContains(el, active)) {
        holdingFocus = true;
        recoveryQueued = false;
        if (el.isConnected) {
          snapshots = captureSnapshots(el);
          syncObservers();
        }
      } else if (active && active !== document.body && active !== document.documentElement) {
        holdingFocus = false;
        recoveryQueued = false;
      }
    },
    { capture: true, signal },
  );

  document.addEventListener(
    "focusout",
    (event) => {
      if (disposed || !holdingFocus) return;
      const next = (event as FocusEvent).relatedTarget as Node | null;
      if (next && !composedContains(el, next)) {
        holdingFocus = false;
        return;
      }
      if (!next) {
        queueMicrotask(() => {
          if (disposed || !holdingFocus) return;
          if (!el.isConnected || !isFocusableCandidate(el, false)) {
            recoverNow();
          } else {
            const active = getDeepActiveElement();
            if (!active || !composedContains(el, active)) {
              holdingFocus = false;
            }
          }
        });
      }
    },
    { capture: true, signal },
  );

  const stop = () => {
    if (disposed) return;
    disposed = true;
    holdingFocus = false;
    recoveryQueued = false;
    listeners.abort();
    for (const obs of observers.values()) obs.disconnect();
    observers.clear();
  };

  return {
    stop,
    checkDisconnect: () => {
      if (holdingFocus && (!el.isConnected || !isFocusableCandidate(el, false))) {
        scheduleRecovery();
      }
    },
  };
}

/**
 * Tracks `target` and recovers focus on a microtask if it disconnects or loses focusability while holding focus.
 * Returns an idempotent cleanup callback.
 */
export function trackFocusRecovery(target: HTMLElement, options: FocusRecoveryTargetOptions = {}): () => void {
  return createTracker(target, options).stop;
}

/**
 * Lit reactive controller that tracks focus on bound elements, dynamic `items()`, or `target()` / `host`,
 * restoring focus to a configured fallback or nearest surviving focusable sibling on removal.
 */
export class FocusRecoveryController implements ReactiveController {
  private readonly host: ReactiveControllerHost & HTMLElement;
  private readonly options: FocusRecoveryOptions;
  private readonly autoTracked = new Map<HTMLElement, TrackedHandle>();
  private readonly manualTracked = new Map<HTMLElement, TrackedHandle>();
  private hostTracked?: TrackedHandle;

  constructor(host: ReactiveControllerHost & HTMLElement, options: FocusRecoveryOptions = {}) {
    this.host = host;
    this.options = options;
    host.addController(this);
  }

  /** Binds an element for focus recovery; returns an idempotent unbind callback. */
  bind(el: HTMLElement | null, overrides?: FocusRecoveryTargetOptions): () => void {
    if (!el) return () => {};
    if (this.hostTracked && el !== this.host) {
      this.hostTracked.stop();
      this.hostTracked = undefined;
    }
    const existing = this.manualTracked.get(el);
    if (existing) {
      existing.stop();
      this.manualTracked.delete(el);
    }
    const merged: FocusRecoveryTargetOptions = {
      fallback: overrides?.fallback ?? this.options.fallback,
      enabled: overrides?.enabled ?? this.options.enabled,
      onRecover: overrides?.onRecover ?? this.options.onRecover,
    };
    const handle = createTracker(el, merged);
    this.manualTracked.set(el, handle);
    return () => {
      const current = this.manualTracked.get(el);
      if (current === handle) {
        current.stop();
        this.manualTracked.delete(el);
      }
    };
  }

  hostConnected() {
    this.sync();
  }

  hostUpdated() {
    this.sync();
  }

  hostDisconnected() {
    // Allow any element that held focus during host disconnection to schedule recovery before tearing down.
    this.hostTracked?.checkDisconnect();
    for (const handle of this.autoTracked.values()) handle.checkDisconnect();
    for (const handle of this.manualTracked.values()) handle.checkDisconnect();

    queueMicrotask(() => {
      if (this.host.isConnected) return;
      this.clearAll();
    });
  }

  private clearAll() {
    this.hostTracked?.stop();
    this.hostTracked = undefined;
    for (const handle of this.autoTracked.values()) handle.stop();
    this.autoTracked.clear();
    for (const handle of this.manualTracked.values()) handle.stop();
    this.manualTracked.clear();
  }

  private sync() {
    if (!this.host.isConnected) return;

    const desired = new Set<HTMLElement>();
    const explicit = this.options.target?.();
    if (explicit) desired.add(explicit);
    for (const item of this.options.items?.() ?? []) {
      if (item) desired.add(item);
    }

    for (const [el, handle] of this.autoTracked) {
      if (!desired.has(el)) {
        handle.checkDisconnect();
        this.autoTracked.delete(el);
        queueMicrotask(() => handle.stop());
      }
    }

    for (const el of desired) {
      if (!this.autoTracked.has(el)) {
        this.autoTracked.set(el, createTracker(el, this.options));
      }
    }

    const usesAutoOrManual = Boolean(this.options.target || this.options.items || this.manualTracked.size > 0);
    if (usesAutoOrManual) {
      this.hostTracked?.stop();
      this.hostTracked = undefined;
    } else if (!this.hostTracked) {
      this.hostTracked = createTracker(this.host, this.options);
    }
  }
}
