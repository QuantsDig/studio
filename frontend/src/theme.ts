/**
 * The theme of the screen (docs/spec/ui-design.md §2a): light, dark, or the system's, chosen in the header and kept on this device.
 * The choice is put on <html data-theme> (nothing for the system's), so the colour tokens of styles.css follow it; index.html sets
 * it before the first paint so the page never flashes the other one. Charts drawn on a canvas read their colours through `tone`.
 */
import { useSyncExternalStore } from "react";

export type ThemeChoice = "system" | "light" | "dark";
export const THEME_KEY = "qrp.theme";

const read = (): ThemeChoice => {
  try { const v = localStorage.getItem(THEME_KEY); return v === "light" || v === "dark" ? v : "system"; } catch { return "system"; }
};
const media = () => typeof window !== "undefined" && typeof window.matchMedia === "function" ? window.matchMedia("(prefers-color-scheme: dark)") : undefined;

let choice: ThemeChoice = read();
const seen = new Set<() => void>();
const tell = () => seen.forEach(f => f());

/** Puts the choice on the page (the attribute the tokens follow). */
export function applyTheme(c: ThemeChoice) {
  const root = document.documentElement;
  if (c === "system") delete root.dataset.theme; else root.dataset.theme = c;
}

export function setTheme(c: ThemeChoice) {
  choice = c;
  try { if (c === "system") localStorage.removeItem(THEME_KEY); else localStorage.setItem(THEME_KEY, c); } catch { /* this page only */ }
  applyTheme(c);
  tell();
}

// The system's dark or light, read once and then kept by its change event: `tone` asks for it for every colour of every chart
// drawn, and a matchMedia each time was the most costly call of a pan (2026-11-29, スクロールでガクガク).
let systemDark: boolean | undefined;
const systemIsDark = () => {
  if (systemDark === undefined) {
    const m = media();
    systemDark = !!m?.matches;
    m?.addEventListener?.("change", e => { systemDark = e.matches; });
  }
  return systemDark;
};
/** Whether the screen is dark now: the choice, or the system's when that is chosen. */
export const isDark = () => choice === "dark" || (choice === "system" && systemIsDark());

const subscribe = (f: () => void) => {
  seen.add(f);
  systemIsDark(); // its change listener first, so `f` reads the new value
  const m = media();
  m?.addEventListener?.("change", f);
  return () => { seen.delete(f); m?.removeEventListener?.("change", f); };
};
export const useThemeChoice = () => useSyncExternalStore(subscribe, () => choice);
/** "dark" or "light" as the screen is now; a canvas draws again when it changes. */
export const useResolvedTheme = () => useSyncExternalStore(subscribe, () => isDark() ? "dark" : "light");

// --- Colours on a dark page -------------------------------------------------------------------------------------------------------------

const DARK_SURFACE = "#161d29";
const DARK_TEXT = "#e8ecf2";

const hex = (h: string) => {
  const s = h.replace("#", "");
  const full = s.length === 3 ? [...s].map(c => c + c).join("") : s.slice(0, 6);
  return [0, 2, 4].map(i => parseInt(full.slice(i, i + 2), 16));
};
const toHex = (rgb: number[]) => "#" + rgb.map(v => Math.round(Math.min(255, Math.max(0, v))).toString(16).padStart(2, "0")).join("");

function hsl([r, g, b]: number[]) {
  const [R, G, B] = [r / 255, g / 255, b / 255];
  const max = Math.max(R, G, B), min = Math.min(R, G, B), l = (max + min) / 2;
  if (max === min) return [0, 0, l];
  const d = max - min, s = l > .5 ? d / (2 - max - min) : d / (max + min);
  const h = max === R ? (G - B) / d + (G < B ? 6 : 0) : max === G ? (B - R) / d + 2 : (R - G) / d + 4;
  return [h / 6, s, l];
}
function rgb([h, s, l]: number[]) {
  if (s === 0) return [l * 255, l * 255, l * 255];
  const q = l < .5 ? l * (1 + s) : l + s - l * s, p = 2 * l - q;
  const f = (t: number) => { t = (t + 1) % 1; return t < 1 / 6 ? p + (q - p) * 6 * t : t < .5 ? q : t < 2 / 3 ? p + (q - p) * (2 / 3 - t) * 6 : p; };
  return [f(h + 1 / 3) * 255, f(h) * 255, f(h - 1 / 3) * 255];
}

/**
 * A data or line colour as it is drawn on the dark page: the same hue, lifted to a lightness that reads on the dark surface
 * (at least .6, and the darker it was the more it is lifted); a pale one becomes a dark one of its hue. White becomes the surface and
 * near-black the text, as the tokens do.
 * The dark tokens of the series colours in styles.css are this function's values (theme.test.ts keeps them the same).
 */
export function darkTone(colour: string): string {
  const [h, s, l] = hsl(hex(colour));
  if (l >= .94) return DARK_SURFACE;
  if (l <= .2 && s < .5) return DARK_TEXT;
  // A pale colour (a grid, a fill behind text) turns into a dark one of the same hue; a strong one is lifted to read on the surface.
  if (l >= .8) return toHex(rgb([h, Math.min(s, .4), 1.08 - l]));
  const lifted = l < .6 ? .6 + (.6 - l) * .15 : l;
  return toHex(rgb([h, Math.min(s, .6), Math.min(lifted, .76)]));
}

/** A colour for a canvas: as it is on the light page, or its dark tone. `#rrggbb`, `#rgb` and `rgba(r,g,b,a)` are read. */
export function tone(colour: string): string {
  if (!isDark()) return colour;
  const m = /^rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*(?:,\s*([\d.]+))?\s*\)$/.exec(colour);
  if (m) {
    const [r, g, b] = hex(darkTone(toHex([+m[1], +m[2], +m[3]])));
    return m[4] === undefined ? `rgb(${r},${g},${b})` : `rgba(${r},${g},${b},${m[4]})`;
  }
  return colour.startsWith("#") ? darkTone(colour) : colour;
}
