// Enter/exit animation presence helpers (crux#284): drives `data-starting-style` and `data-ending-style` lifecycles,
// applies `inert` while exiting so pointer presses fall through closing surfaces, waits for CSS transitions/animations
// (including `::backdrop`) with a computed-duration safety timeout, and exits immediately under `prefers-reduced-motion`.

const REDUCED_MOTION = "(prefers-reduced-motion: reduce)";

function isReducedMotion(): boolean {
  return matchMedia(REDUCED_MOTION).matches;
}

function parseCssTimeList(raw: string): number[] {
  return raw.split(",").map((part) => {
    const token = part.trim();
    if (!token) return 0;
    const value = parseFloat(token);
    if (!Number.isFinite(value)) return 0;
    return token.endsWith("ms") ? value : value * 1000;
  });
}

function maxStyleMs(style: CSSStyleDeclaration): number {
  let max = 0;
  for (const [durationsRaw, delaysRaw] of [
    [style.transitionDuration, style.transitionDelay],
    [style.animationDuration, style.animationDelay],
  ]) {
    const durations = parseCssTimeList(durationsRaw);
    const delays = parseCssTimeList(delaysRaw);
    const count = Math.max(durations.length, delays.length);
    for (let i = 0; i < count; i++) {
      const duration = durations[i % durations.length] ?? 0;
      const delay = delays[i % delays.length] ?? 0;
      if (duration > 0) max = Math.max(max, duration + Math.max(0, delay));
    }
  }
  return max;
}

function collectFiniteAnimations(el: HTMLElement): Animation[] {
  const seen = new Set<Animation>();
  for (const anim of el.getAnimations({ subtree: true })) seen.add(anim);
  if (el.shadowRoot) {
    for (const anim of el.shadowRoot.getAnimations()) seen.add(anim);
  }
  // `document.getAnimations()` includes `::backdrop` transitions/animations targeting `el`.
  for (const anim of document.getAnimations()) {
    const target = (anim.effect as KeyframeEffect | null)?.target;
    if (target === el) seen.add(anim);
  }
  return [...seen].filter((anim) => {
    if (anim.playState === "finished" || anim.playState === "idle") return false;
    const timing = anim.effect?.getComputedTiming();
    return timing ? timing.iterations !== Infinity : true;
  });
}

function safetyTimeoutMs(el: HTMLElement, animations: Animation[]): number {
  let max = Math.max(maxStyleMs(getComputedStyle(el)), maxStyleMs(getComputedStyle(el, "::backdrop")));
  for (const anim of animations) {
    const endTime = anim.effect?.getComputedTiming().endTime;
    if (typeof endTime === "number" && Number.isFinite(endTime)) {
      max = Math.max(max, endTime);
    }
  }
  return Math.ceil(max) + 50;
}

function waitForAnimations(
  animations: Animation[],
  el: HTMLElement,
  onDone: () => void,
  onCleanup?: () => void,
): () => void {
  if (!animations.length) {
    onCleanup?.();
    onDone();
    return () => {};
  }

  let settled = false;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const clearTimer = () => {
    if (timer !== undefined) {
      clearTimeout(timer);
      timer = undefined;
    }
  };

  const finish = () => {
    if (settled) return;
    settled = true;
    clearTimer();
    onCleanup?.();
    onDone();
  };

  const cancel = () => {
    if (settled) return;
    settled = true;
    clearTimer();
    onCleanup?.();
  };

  timer = setTimeout(finish, safetyTimeoutMs(el, animations));
  Promise.allSettled(animations.map((anim) => anim.finished)).then(finish);
  return cancel;
}

/**
 * Marks `el` with `data-starting-style` for the opening frame, clears it on the next animation frame,
 * and invokes `done` once any enter transitions/animations settle. Returns an idempotent cancel callback.
 */
export function animateIn(el: HTMLElement, done?: () => void): () => void {
  if (isReducedMotion() || !el.isConnected) {
    el.removeAttribute("data-starting-style");
    done?.();
    return () => {};
  }

  let cancelled = false;
  let rafId = 0;
  let cancelWait: (() => void) | undefined;

  el.setAttribute("data-starting-style", "");
  // Commit the starting-style frame before clearing on the next paint.
  getComputedStyle(el).opacity;

  rafId = requestAnimationFrame(() => {
    rafId = 0;
    if (cancelled) return;
    el.removeAttribute("data-starting-style");
    getComputedStyle(el).opacity;
    if (!done) return;
    cancelWait = waitForAnimations(collectFiniteAnimations(el), el, () => {
      cancelWait = undefined;
      if (!cancelled) done();
    });
  });

  return () => {
    if (cancelled) return;
    cancelled = true;
    if (rafId) {
      cancelAnimationFrame(rafId);
      rafId = 0;
    }
    cancelWait?.();
    cancelWait = undefined;
    el.removeAttribute("data-starting-style");
  };
}

/**
 * Marks `el` with `data-ending-style` and `inert` while exiting, waits for active CSS transitions/animations
 * (including `::backdrop`) with a computed-duration safety timeout, and calls `done` immediately when no
 * animations run or under `prefers-reduced-motion: reduce`. Returns an idempotent cancel callback.
 */
export function animateOut(el: HTMLElement, done: () => void): () => void {
  const hadInert = el.inert;
  const hadStyle = el.hasAttribute("style");
  const prevPointerEvents = el.style.getPropertyValue("pointer-events");
  const prevPointerPriority = el.style.getPropertyPriority("pointer-events");

  const cleanup = () => {
    el.removeAttribute("data-ending-style");
    if (!hadInert) el.inert = false;
    if (prevPointerEvents) {
      el.style.setProperty("pointer-events", prevPointerEvents, prevPointerPriority);
    } else {
      el.style.removeProperty("pointer-events");
      if (!hadStyle && !el.getAttribute("style")) el.removeAttribute("style");
    }
  };

  if (isReducedMotion() || !el.isConnected) {
    cleanup();
    done();
    return () => {};
  }

  const before = new Set(collectFiniteAnimations(el));
  el.setAttribute("data-ending-style", "");
  if (!hadInert) el.inert = true;
  el.style.setProperty("pointer-events", "none");

  // Flush style so only transitions/animations triggered by `[data-ending-style]` register synchronously,
  // ignoring unrelated pre-existing enter transitions or button ripples.
  getComputedStyle(el).opacity;
  getComputedStyle(el, "::backdrop").opacity;

  const exitAnimations = collectFiniteAnimations(el).filter((anim) => !before.has(anim));
  return waitForAnimations(exitAnimations, el, done, cleanup);
}
