import type { ReactNode } from "react";
import { reloadAtMove } from "./newBuild";

/** Asked before the app moves to another screen: false keeps the screen (an edit not saved asks here). */
let guard: ((href: string) => boolean) | null = null;

/** Sets the question asked before leaving this screen, and returns what takes it away. */
export function guardLeaving(ask: (href: string) => boolean): () => void {
  guard = ask;
  return () => { if (guard === ask) guard = null; };
}

/** Moves to another screen of the app without reloading the page. */
export function navigate(href: string) {
  if (guard && !guard(href)) return;
  // A newer screen is served (newBuild.ts): the move loads the page anew, so the new screen opens at that address.
  if (reloadAtMove()) { location.assign(href); return; }
  history.pushState(null, "", href);
  window.dispatchEvent(new PopStateEvent("popstate"));
}

/** `current`: the link of the screen shown now (a menu entry), read out as the current page. */
export function Link({ href, children, className, current }: { href: string; children: ReactNode; className?: string; current?: boolean }) {
  return <a href={href} className={className} aria-current={current ? "page" : undefined} onClick={event => { event.preventDefault(); navigate(href); }}>{children}</a>;
}
