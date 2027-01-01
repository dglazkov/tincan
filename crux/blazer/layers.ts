// Page-wide overlay layer stack and persistent-layer registry (crux#279): routes Escape, outside pointerdown, touch
// clicks, and focus-out across shadow roots via `composedPath()` to the topmost active layer while keeping persistent
// overlays such as `blazer-snackbar` interactive.

export type LayerDismissReason = "escape" | "outside" | "focus";

export interface LayerEntry {
  /** Primary overlay element (e.g. a top-layer `[popover]` surface). */
  element: () => HTMLElement | null;
  /** Optional trigger element excluded from outside-click and focus-out dismissal. */
  trigger?: () => HTMLElement | null;
  /** Optional explicit parent layer element when not inferable from composed DOM ancestry. */
  parent?: () => HTMLElement | null;
  /** Extra containment check for elements belonging to this layer. */
  contains?: (target: EventTarget, path: EventTarget[]) => boolean;
  /** Whether Escape dismisses this layer when topmost. Default `true`. */
  closeOnEscape?: boolean;
  /** Whether clicking/tapping outside dismisses this layer when topmost. Default `true`. */
  closeOnOutsideClick?: boolean;
  /** Whether moving focus outside this layer dismisses it when topmost. Default `false`. */
  closeOnFocusOut?: boolean;
  /** Whether this layer acts as a modal surface. Default `false`. */
  modal?: boolean;
  /** Called when this layer should dismiss. */
  onDismiss: (reason: LayerDismissReason, event: Event) => void;
}

export interface PersistentLayerOptions {
  /** Optional hook to re-elevate a top-layer persistent overlay above newly opened overlays. */
  elevate?: () => void;
}

interface PersistentEntry {
  element: HTMLElement;
  elevate?: () => void;
}

interface LayersState {
  stack: LayerEntry[];
  persistent: Map<HTMLElement, PersistentEntry>;
  persistentListeners: Set<() => void>;
  listening: boolean;
  pointerDownInside: boolean;
  pendingTouchOutside: LayerEntry | null;
  swallowNextClick: boolean;
  listeners?: AbortController;
}

const STATE_KEY = Symbol.for("blazer.layers");

function getState(): LayersState {
  const g = globalThis as Record<symbol, LayersState | undefined>;
  return (g[STATE_KEY] ??= {
    stack: [],
    persistent: new Map(),
    persistentListeners: new Set(),
    listening: false,
    pointerDownInside: false,
    pendingTouchOutside: null,
    swallowNextClick: false,
  });
}

/** Returns the deepest focused `HTMLElement` across open shadow roots. */
export function getDeepActiveElement(root: Document | ShadowRoot = document): HTMLElement | null {
  let active = root.activeElement;
  while (active instanceof HTMLElement && active.shadowRoot?.activeElement) {
    active = active.shadowRoot.activeElement;
  }
  return active instanceof HTMLElement ? active : null;
}

/** Whether `target` is `container` or inside it across shadow boundaries and `<slot>` assignments. */
export function composedContains(container: Node, target: Node | null): boolean {
  let cur: Node | null = target;
  while (cur) {
    if (cur === container) return true;
    if (cur instanceof Element && cur.assignedSlot) {
      cur = cur.assignedSlot;
    } else if (cur instanceof ShadowRoot) {
      cur = cur.host;
    } else {
      cur = cur.parentNode;
    }
  }
  return false;
}

function isInPersistent(path: EventTarget[], node: Node | null, state: LayersState): boolean {
  for (const el of state.persistent.keys()) {
    if (path.includes(el) || (node && composedContains(el, node))) return true;
  }
  return false;
}

function isBackdropEvent(entry: LayerEntry, el: HTMLElement, event: Event, path: EventTarget[]): boolean {
  if (!entry.modal || !el.hasAttribute("popover")) return false;
  if (!(event instanceof MouseEvent)) return false;
  const rawTarget = path[0] ?? event.target;
  if (rawTarget !== el) return false;
  const rect = el.getBoundingClientRect();
  return (
    event.clientX < rect.left ||
    event.clientX > rect.right ||
    event.clientY < rect.top ||
    event.clientY > rect.bottom
  );
}

function isInsideEntry(entry: LayerEntry, event: Event, path: EventTarget[], state: LayersState): boolean {
  const el = entry.element();
  const target = (path[0] ?? event.target) as Node | null;
  if (el && !isBackdropEvent(entry, el, event, path) && (path.includes(el) || (target && composedContains(el, target)))) {
    return true;
  }
  const trigger = entry.trigger?.();
  if (trigger && (path.includes(trigger) || (target && composedContains(trigger, target)))) return true;
  if (entry.contains && target && entry.contains(target, path)) return true;
  if (isInPersistent(path, target, state)) return true;
  return false;
}

function isNodeInEntry(entry: LayerEntry, node: Node | null, state: LayersState): boolean {
  if (!node) return false;
  const el = entry.element();
  if (el && composedContains(el, node)) return true;
  const trigger = entry.trigger?.();
  if (trigger && composedContains(trigger, node)) return true;
  if (entry.contains && entry.contains(node, [])) return true;
  if (isInPersistent([], node, state)) return true;
  return false;
}

function elevatePersistentLayers(state: LayersState) {
  for (const { element, elevate } of state.persistent.values()) {
    if (elevate) {
      elevate();
    } else if (element.isConnected && element.hasAttribute("popover") && element.matches(":popover-open")) {
      try {
        element.hidePopover();
        element.showPopover();
      } catch {
        // Ignore if element cannot be re-promoted mid-transition.
      }
    }
  }
}

function attachGlobalListeners(state: LayersState) {
  if (state.listening) return;
  state.listening = true;
  state.listeners = new AbortController();
  const { signal } = state.listeners;

  document.addEventListener(
    "keydown",
    (event) => {
      if (event.key !== "Escape" || event.defaultPrevented || event.isComposing) return;
      const top = state.stack[state.stack.length - 1];
      if (!top || top.closeOnEscape === false) return;
      event.preventDefault();
      event.stopPropagation();
      top.onDismiss("escape", event);
    },
    { signal },
  );

  document.addEventListener(
    "pointerdown",
    (event) => {
      state.swallowNextClick = false;
      const top = state.stack[state.stack.length - 1];
      if (!top) {
        detachGlobalListeners(state);
        return;
      }
      const path = event.composedPath();
      const inside = isInsideEntry(top, event, path, state);
      state.pointerDownInside = inside;
      if (inside || top.closeOnOutsideClick === false) {
        state.pendingTouchOutside = null;
        return;
      }
      if (event.pointerType === "touch") {
        state.pendingTouchOutside = top;
        return;
      }
      if (event.button !== 0) return;
      state.pendingTouchOutside = null;
      if (top.modal) {
        state.swallowNextClick = true;
        // Prevent browser focus clearing to `<body>` during the compatibility `mousedown` before `returnFocus` settles.
        event.preventDefault();
      }
      top.onDismiss("outside", event);
    },
    { capture: true, signal },
  );

  document.addEventListener(
    "mousedown",
    (event) => {
      if (state.swallowNextClick) event.preventDefault();
    },
    { capture: true, signal },
  );

  document.addEventListener(
    "pointercancel",
    () => {
      state.pointerDownInside = false;
      state.pendingTouchOutside = null;
      state.swallowNextClick = false;
      detachGlobalListeners(state);
    },
    { capture: true, signal },
  );

  document.addEventListener(
    "pointerup",
    () => {
      state.pointerDownInside = false;
    },
    { capture: true, signal },
  );

  document.addEventListener(
    "click",
    (event) => {
      state.pointerDownInside = false;
      if (state.swallowNextClick) {
        state.swallowNextClick = false;
        state.pendingTouchOutside = null;
        event.preventDefault();
        event.stopImmediatePropagation();
        detachGlobalListeners(state);
        return;
      }
      const pending = state.pendingTouchOutside;
      if (!pending) return;
      state.pendingTouchOutside = null;
      const top = state.stack[state.stack.length - 1];
      if (top !== pending || top.closeOnOutsideClick === false) return;
      const path = event.composedPath();
      if (!isInsideEntry(top, event, path, state)) {
        if (top.modal) {
          event.preventDefault();
          event.stopImmediatePropagation();
        }
        top.onDismiss("outside", event);
      }
    },
    { capture: true, signal },
  );

  document.addEventListener(
    "focusin",
    (event) => {
      const top = state.stack[state.stack.length - 1];
      if (!top || !top.closeOnFocusOut) return;
      const path = event.composedPath();
      if (!isInsideEntry(top, event, path, state)) {
        top.onDismiss("focus", event);
      }
    },
    { capture: true, signal },
  );

  document.addEventListener(
    "focusout",
    (event) => {
      const top = state.stack[state.stack.length - 1];
      if (!top || !top.closeOnFocusOut || state.pointerDownInside) return;
      const path = event.composedPath();
      // Only handle focus leaving the topmost layer itself (not a blur on an unrelated/persistent element).
      if (!isInsideEntry(top, event, path, state)) return;
      if (isInPersistent(path, null, state)) return;
      const next = (event as FocusEvent).relatedTarget as Node | null;
      if (next) {
        if (!isNodeInEntry(top, next, state)) {
          top.onDismiss("focus", event);
        }
        return;
      }
      queueMicrotask(() => {
        if (state.stack[state.stack.length - 1] !== top || state.pointerDownInside) return;
        const active = getDeepActiveElement();
        if (!active || active === document.body || !isNodeInEntry(top, active, state)) {
          top.onDismiss("focus", event);
        }
      });
    },
    { capture: true, signal },
  );
}

function detachGlobalListeners(state: LayersState) {
  if (!state.listening || state.stack.length > 0 || state.swallowNextClick) return;
  state.listening = false;
  state.pointerDownInside = false;
  state.pendingTouchOutside = null;
  state.swallowNextClick = false;
  state.listeners?.abort();
  state.listeners = undefined;
}

/** Registers an active overlay on the page-wide layer stack and returns an idempotent unregister callback. */
export function registerLayer(entry: LayerEntry): () => void {
  const state = getState();
  const existing = state.stack.indexOf(entry);
  if (existing >= 0) state.stack.splice(existing, 1);
  state.stack.push(entry);
  attachGlobalListeners(state);
  elevatePersistentLayers(state);

  let removed = false;
  return () => {
    if (removed) return;
    removed = true;
    const index = state.stack.indexOf(entry);
    if (index >= 0) state.stack.splice(index, 1);
    if (state.pendingTouchOutside === entry) state.pendingTouchOutside = null;
    detachGlobalListeners(state);
  };
}

/** Registers a persistent overlay (e.g. `blazer-snackbar`) so it stays interactive above active layers without dismissing them. */
export function registerPersistentLayer(element: HTMLElement, options: PersistentLayerOptions = {}): () => void {
  const state = getState();
  state.persistent.set(element, { element, elevate: options.elevate });
  for (const listener of state.persistentListeners) listener();

  let removed = false;
  return () => {
    if (removed) return;
    removed = true;
    const current = state.persistent.get(element);
    if (current?.element === element) {
      state.persistent.delete(element);
      for (const listener of state.persistentListeners) listener();
    }
  };
}

/** Returns all currently registered persistent layer elements. */
export function getPersistentElements(): HTMLElement[] {
  return [...getState().persistent.keys()];
}

/** Subscribes to persistent-layer additions and removals; returns an unsubscribe callback. */
export function onPersistentLayersChange(listener: () => void): () => void {
  const state = getState();
  state.persistentListeners.add(listener);
  return () => {
    state.persistentListeners.delete(listener);
  };
}

/** Whether `target` (or its `composedPath`) is inside any currently registered persistent layer. */
export function isInsidePersistentLayer(targetOrPath: Node | EventTarget[] | null): boolean {
  const state = getState();
  if (Array.isArray(targetOrPath)) return isInPersistent(targetOrPath, null, state);
  return isInPersistent([], targetOrPath, state);
}

/** Whether `target` is inside any active overlay layer currently on the stack (optionally excluding `exclude`). */
export function isInActiveOverlay(target: HTMLElement | null, exclude?: LayerEntry): boolean {
  if (!target) return false;
  const state = getState();
  for (const entry of state.stack) {
    if (entry === exclude) continue;
    const el = entry.element();
    if (el && composedContains(el, target)) return true;
  }
  return false;
}

/** Whether `el` is the topmost active overlay layer on the stack. */
export function isTopLayer(el: HTMLElement | null): boolean {
  if (!el) return false;
  const state = getState();
  const top = state.stack[state.stack.length - 1];
  return top?.element() === el;
}

/** Returns the parent layer element for `entry`, either explicit or inferred from composed DOM ancestry. */
export function getParentLayerElement(entry: LayerEntry): HTMLElement | null {
  const explicit = entry.parent?.();
  if (explicit) return explicit;
  const state = getState();
  const selfEl = entry.element();
  const triggerEl = entry.trigger?.();
  const index = state.stack.indexOf(entry);
  const limit = index >= 0 ? index : state.stack.length;
  for (let i = limit - 1; i >= 0; i--) {
    const candidate = state.stack[i]!.element();
    if (!candidate || candidate === selfEl) continue;
    if ((selfEl && composedContains(candidate, selfEl)) || (triggerEl && composedContains(candidate, triggerEl))) {
      return candidate;
    }
  }
  return null;
}
