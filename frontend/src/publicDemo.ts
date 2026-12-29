import { useSyncExternalStore } from "react";

/**
 * Whether the Service is the public demo (runtime.md 1.6.3, `GET /api/setup` `public_demo`), for the screens other than the menu:
 * the demo answers only the calls of its table, so a screen leaves out what it would be refused (the orders of the currency screen).
 * The page says so itself where the demo's image wrote `<meta name="qrp-public-demo">` into it (deploy/web-demo/build.sh, 旧番号 1583): known
 * before the first call, so the calls the demo refuses are never made (a 403 in the console of every visitor's first page otherwise).
 */
export const PAGE_SAYS_PUBLIC_DEMO = typeof document !== "undefined" && document.querySelector('meta[name="qrp-public-demo"]') !== null;
let current = PAGE_SAYS_PUBLIC_DEMO;
const listeners = new Set<() => void>();
export function setPublicDemo(on: boolean) {
  if (on === current) return;
  current = on;
  listeners.forEach(l => l());
}
/** Now, outside a component (a call the demo refuses is left out). */
export const isPublicDemo = () => current;
export function usePublicDemo(): boolean {
  return useSyncExternalStore(l => { listeners.add(l); return () => { listeners.delete(l); }; }, () => current);
}
