import { lazy, type ComponentType } from "react";

const RELOADED = "qrp.screen-reloaded";

/**
 * A screen loaded when it is first opened (App.tsx). A tab opened before the Service was updated asks for the files of the build it
 * came with, which the new build does not have: the load fails, and the page is loaded again once (the new build's files). A second
 * failure within the same tab is shown as an error (the Service is down, or the file is really missing), not reloaded in a loop.
 */
// `any` as React.lazy: each screen has its own props.
export function lazyScreen<T extends ComponentType<any>>(load: () => Promise<{ default: T }>) {
  const screen = lazy(() => load().then(module => {
    try { sessionStorage.removeItem(RELOADED); } catch { /* storage blocked: nothing to forget */ }
    return module;
  }, (error: unknown) => {
    let first = true;
    try { first = sessionStorage.getItem(RELOADED) === null; sessionStorage.setItem(RELOADED, "1"); } catch { first = false; }
    if (first) {
      location.reload();
      return new Promise<never>(() => {});
    }
    throw error;
  }));
  /** Starts fetching the screen's file now (the same file as the first draw: an import is fetched once). */
  return Object.assign(screen, { preload: () => { load().catch(() => {}); } });
}
