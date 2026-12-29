/**
 * What the menu showed the last time on this device: real data or not (はじめに first or 設定 last), the 要確認 mark.
 * The menu is drawn with these before the Service answers, so it does not change its links (and its lines) under the reader when
 * the answers arrive (the menu went from one line to two, and the whole page moved down, CLS 0.1〜0.4).
 * Kept on this device only; a first visit, or a Service that answers otherwise, still redraws the menu once.
 */
import { ALL_OPEN, type DataKinds } from "./unlocks";

/** `kinds`: the screens opened by the data they work on (unlocks.ts); a memory from before them shows them all. */
export type MenuMemory = { real: boolean; attention: boolean; kinds: DataKinds };
const MENU_KEY = "qrp.menu";

export function rememberedMenu(): MenuMemory | undefined {
  try {
    const v = JSON.parse(localStorage.getItem(MENU_KEY) ?? "null") as Partial<MenuMemory> | null;
    if (v && typeof v.real === "boolean") return { real: v.real, attention: v.attention === true, kinds: { ...ALL_OPEN, ...(v.kinds ?? {}) } };
  } catch { /* nothing kept */ }
  return undefined;
}

export function rememberMenu(m: MenuMemory) {
  try { localStorage.setItem(MENU_KEY, JSON.stringify(m)); } catch { /* this page only */ }
}
