import type { PageApi } from './drawplate';

declare global {
  interface Window {
    Drawplate?: PageApi;
  }
}

/** `satisfies` makes a method that is added to the real one, and not here, a build error. */
const METHODS = {
  verify: 1,
  patch: 1,
  convert: 1,
  sample: 1,
  splitPlates: 1,
  auditRun: 1,
  proofs: 1,
} satisfies Record<keyof PageApi, 1>;

/** The same methods as the real one. The engine code is fetched the first time one is called. */
export function lazyPageApi(load: () => Promise<{ pageApi: PageApi }>): PageApi {
  const later = (name: string) => (...args: unknown[]) => {
    // The real methods copy their input at once. Do the same, so a later change cannot reach the check.
    const sent = structuredClone(args);
    return load().then(({ pageApi }) =>
      (pageApi as unknown as Record<string, (...args: unknown[]) => unknown>)[name](...sent),
    );
  };
  return Object.fromEntries(Object.keys(METHODS).map((name) => [name, later(name)])) as unknown as PageApi;
}

/** Puts `window.Drawplate` on every page. Loading drawplate.ts replaces it with the direct one. */
export function installPageApi() {
  window.Drawplate ??= lazyPageApi(() => import('./drawplate'));
}
