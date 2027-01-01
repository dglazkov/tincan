// Modal side effects (crux#279): reference-counted scroll locking with `scrollbar-gutter`, and shadow-root-aware `inert`
// outside the active modal layer that preserves persistent layers and live regions.

import { composedContains, getPersistentElements, onPersistentLayersChange } from "./layers.ts";

interface SavedScrollStyle {
  hadStyle: boolean;
  overflow: string;
  overflowPriority: string;
  gutter: string;
  gutterPriority: string;
}

interface ModalState {
  scrollLocks: number;
  savedScroll: SavedScrollStyle | null;
  modalStack: HTMLElement[];
  inerted: Set<HTMLElement>;
  unsubPersistent?: () => void;
}

const STATE_KEY = Symbol.for("blazer.modal");
const LIVE_SELECTOR = '[aria-live]:not([aria-live="off"]), [role="alert"], [role="status"], [role="log"], [role="marquee"], [role="timer"], output';
const SKIP_TAGS = new Set(["script", "style", "link", "template", "noscript"]);

function getState(): ModalState {
  const g = globalThis as Record<symbol, ModalState | undefined>;
  return (g[STATE_KEY] ??= {
    scrollLocks: 0,
    savedScroll: null,
    modalStack: [],
    inerted: new Set(),
  });
}

function isLiveRegion(el: Element): boolean {
  return el.matches(LIVE_SELECTOR);
}

function containsLiveRegion(node: Element): boolean {
  if (isLiveRegion(node)) return true;
  for (const child of node.children) {
    if (containsLiveRegion(child)) return true;
  }
  if (node.shadowRoot) {
    for (const child of node.shadowRoot.children) {
      if (containsLiveRegion(child)) return true;
    }
  }
  return false;
}

function collectInertTargets(container: Element | ShadowRoot, exemptRoots: HTMLElement[], out: Set<HTMLElement>) {
  for (const child of container.children) {
    if (!(child instanceof HTMLElement) || SKIP_TAGS.has(child.localName)) continue;
    // Never mark a persistent layer, the modal itself, or anything inside them inert.
    if (exemptRoots.some((ex) => child === ex || composedContains(ex, child))) continue;
    // Ancestors containing an exempt element (including across shadow roots or slots) stay active; mark their siblings.
    if (exemptRoots.some((ex) => composedContains(child, ex))) {
      collectInertTargets(child, exemptRoots, out);
      if (child.shadowRoot) collectInertTargets(child.shadowRoot, exemptRoots, out);
      continue;
    }
    // Keep live regions active; recurse if a container holds a live region inside itself or its shadow root.
    if (isLiveRegion(child)) continue;
    if (containsLiveRegion(child)) {
      collectInertTargets(child, exemptRoots, out);
      if (child.shadowRoot) collectInertTargets(child.shadowRoot, exemptRoots, out);
      continue;
    }
    out.add(child);
  }
}

function syncInert(state: ModalState) {
  const topModal = state.modalStack[state.modalStack.length - 1];
  if (!topModal || !document.body) {
    for (const el of state.inerted) el.inert = false;
    state.inerted.clear();
    return;
  }

  const exemptRoots = [topModal, ...getPersistentElements()];
  const next = new Set<HTMLElement>();
  collectInertTargets(document.body, exemptRoots, next);

  for (const el of state.inerted) {
    if (!next.has(el)) {
      el.inert = false;
      state.inerted.delete(el);
    }
  }
  for (const el of next) {
    if (!state.inerted.has(el) && !el.inert && !el.hasAttribute("inert")) {
      el.inert = true;
      state.inerted.add(el);
    }
  }
}

/** Acquires a reference-counted scroll lock on `document.documentElement` with `scrollbar-gutter: stable`. */
export function acquireScrollLock(): () => void {
  const state = getState();
  state.scrollLocks++;
  if (state.scrollLocks === 1) {
    const root = document.documentElement;
    state.savedScroll = {
      hadStyle: root.hasAttribute("style"),
      overflow: root.style.getPropertyValue("overflow"),
      overflowPriority: root.style.getPropertyPriority("overflow"),
      gutter: root.style.getPropertyValue("scrollbar-gutter"),
      gutterPriority: root.style.getPropertyPriority("scrollbar-gutter"),
    };
    if (getComputedStyle(root).scrollbarGutter === "auto" && window.innerWidth - root.clientWidth > 0) {
      root.style.setProperty("scrollbar-gutter", "stable");
    }
    root.style.setProperty("overflow", "hidden");
  }

  let released = false;
  return () => {
    if (released) return;
    released = true;
    state.scrollLocks = Math.max(0, state.scrollLocks - 1);
    if (state.scrollLocks === 0 && state.savedScroll) {
      const root = document.documentElement;
      const saved = state.savedScroll;
      state.savedScroll = null;
      if (saved.overflow) root.style.setProperty("overflow", saved.overflow, saved.overflowPriority);
      else root.style.removeProperty("overflow");
      if (saved.gutter) root.style.setProperty("scrollbar-gutter", saved.gutter, saved.gutterPriority);
      else root.style.removeProperty("scrollbar-gutter");
      if (!saved.hadStyle && !root.getAttribute("style")) root.removeAttribute("style");
    }
  };
}

/** Marks DOM outside `layerElement` `inert` across shadow roots while keeping persistent layers and live regions active. */
export function acquireModalInert(layerElement: HTMLElement): () => void {
  const state = getState();
  const existing = state.modalStack.indexOf(layerElement);
  if (existing >= 0) state.modalStack.splice(existing, 1);
  state.modalStack.push(layerElement);
  state.unsubPersistent ??= onPersistentLayersChange(() => syncInert(state));
  syncInert(state);

  let released = false;
  return () => {
    if (released) return;
    released = true;
    const index = state.modalStack.indexOf(layerElement);
    if (index >= 0) state.modalStack.splice(index, 1);
    syncInert(state);
    if (state.modalStack.length === 0) {
      state.unsubPersistent?.();
      state.unsubPersistent = undefined;
    }
  };
}
