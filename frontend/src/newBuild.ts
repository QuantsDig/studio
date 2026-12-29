import { useSyncExternalStore } from "react";

/**
 * Whether the Service now serves a newer screen than the one this tab runs (2026-12-20: a tab left open across an update kept the old
 * screen, the menu's /ai among it, after the screen's AI was taken out). The page the Service serves names its script by the hash of
 * its content (`/assets/index-….js`), so a page whose script differs from the one this tab loaded is another build of the screen.
 * Looked at when the tab comes back into view, every few minutes while it is in view, and at a move to another screen (at most once in
 * MOVE_LOOK_MS). Once a newer one is known, the next move to another screen loads the page anew (the new screen, at that address),
 * and the screen says so with a button to load it now. Nothing is read from the Service but its page; a failed look changes nothing.
 */
export const LOOK_EVERY_MS = 5 * 60_000;
export const MOVE_LOOK_MS = 30_000;

/** The script the page names (the built page's module, `/assets/…`); null for a page without one (the development server's). */
export function scriptOf(html: string): string | null {
  const tag = /<script\b[^>]*\btype="module"[^>]*>/i.exec(html)?.[0];
  const src = tag && /\bsrc="([^"]+)"/i.exec(tag)?.[1];
  return src && src.startsWith("/assets/") ? src : null;
}

/** The script this tab was loaded with (null under the development server: nothing to compare). */
function ownScript(): string | null {
  const src = document.querySelector('script[type="module"][src]')?.getAttribute("src") ?? null;
  return src && src.startsWith("/assets/") ? src : null;
}

let newer = false;
let lastLook = 0;
let looking: Promise<void> | undefined;
const listeners = new Set<() => void>();
const tell = () => listeners.forEach(l => l());

/** Asks the Service for its page and compares its script with this tab's. */
export function lookForNewBuild(now = Date.now()): Promise<void> {
  const own = ownScript();
  if (newer || own === null) return Promise.resolve();
  if (looking) return looking;
  lastLook = now;
  looking = fetch("/", { cache: "no-store", headers: { accept: "text/html" } })
    .then(r => r.ok ? r.text() : "")
    .then(html => {
      const served = scriptOf(html);
      if (served !== null && served !== own) { newer = true; tell(); }
    }, () => {})
    .finally(() => { looking = undefined; });
  return looking;
}

/** At a move to another screen: whether to load the page anew instead (a newer screen is known), after looking again when it is time. */
export function reloadAtMove(now = Date.now()): boolean {
  if (!newer && now - lastLook >= MOVE_LOOK_MS) void lookForNewBuild(now);
  return newer;
}

export function useNewBuild(): boolean {
  return useSyncExternalStore(l => { listeners.add(l); return () => { listeners.delete(l); }; }, () => newer);
}

/** Starts the looks (main.tsx): every few minutes while in view, and when the tab comes back into view. */
export function watchForNewBuild(): () => void {
  const timer = setInterval(() => { if (document.visibilityState === "visible") void lookForNewBuild(); }, LOOK_EVERY_MS);
  const back = () => { if (document.visibilityState === "visible") void lookForNewBuild(); };
  document.addEventListener("visibilitychange", back);
  return () => { clearInterval(timer); document.removeEventListener("visibilitychange", back); };
}

/** For the tests: forget what was known. */
export function resetNewBuild() { newer = false; lastLook = 0; looking = undefined; tell(); }
