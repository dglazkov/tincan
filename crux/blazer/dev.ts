// Development-only accessibility diagnostics and safe custom-element registration (crux#286).
// Production builds define `__BLAZER_DEV__` as `false` so esbuild dead-code-eliminates every `if (DEV)` branch.

declare const __BLAZER_DEV__: boolean | undefined;

export const DEV = typeof __BLAZER_DEV__ !== "undefined" && __BLAZER_DEV__;

function getWarned(): Set<string> {
  const key = Symbol.for("blazer.warned");
  const g = globalThis as { [key: symbol]: Set<string> | undefined };
  return (g[key] ??= new Set());
}

/** Logs a dev warning once per key, or throws when `globalThis.__BLAZER_STRICT__` is true. */
export function warn(message: string, key: string = message): void {
  if (!DEV) return;
  if ((globalThis as { __BLAZER_STRICT__?: boolean }).__BLAZER_STRICT__) {
    throw new Error(message);
  }
  const warned = getWarned();
  if (warned.has(key)) return;
  warned.add(key);
  console.warn(message);
}

/** Schedules a dev check on a microtask after first update for a missing accessible name. */
export function checkName(host: HTMLElement, what: string, hasName: () => boolean): void {
  if (!DEV) return;
  queueMicrotask(() => {
    if (!host.isConnected) return;
    if (host.hidden || host.getAttribute("aria-hidden") === "true" || host.closest('[aria-hidden="true"], [hidden]')) return;
    if (hasName()) return;
    const tag = host.localName;
    warn(`blazer: <${tag}> has no accessible name; ${what}`, `name:${tag}`);
  });
}

/** Schedules a dev check on a microtask and warns once per key if `problem()` returns a message. */
export function check(host: HTMLElement, key: string, problem: () => string | null): void {
  if (!DEV) return;
  queueMicrotask(() => {
    if (!host.isConnected) return;
    const message = problem();
    if (message) warn(message, key);
  });
}

/** Registers `tag` safely, skipping duplicate definitions (and warning in dev mode) instead of throwing. */
export function defineElement(tag: string, ctor: CustomElementConstructor): void {
  if (customElements.get(tag)) {
    if (DEV) warn(`blazer: <${tag}> is already defined`, `define:${tag}`);
    return;
  }
  customElements.define(tag, ctor);
}
