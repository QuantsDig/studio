import { useSyncExternalStore } from "react";
import { en } from "./en";
import { ja } from "./ja";

/** The words of the screen by language (docs/i18n/README.md, 旧番号 1449). Japanese is the source; English is shown where it has the key. */
export type Lang = "ja" | "en";
export type MessageKey = keyof typeof ja;
export type Params = Record<string, string | number>;

export const LANG_KEY = "qrp.lang";
export const LANGS: readonly Lang[] = ["ja", "en"];

const stored = (): Lang => {
  try { return localStorage.getItem(LANG_KEY) === "en" ? "en" : "ja"; } catch { return "ja"; }
};
let current: Lang = stored();
const listeners = new Set<() => void>();
const applyToPage = () => { if (typeof document !== "undefined") document.documentElement.lang = current; };
applyToPage();

export const getLang = (): Lang => current;
/** Changes the language of the screen at once (the screens that read it with `useT` are drawn again) and keeps it on this device. */
export function setLang(lang: Lang): void {
  if (lang === current) return;
  current = lang;
  try { localStorage.setItem(LANG_KEY, lang); } catch { /* not kept: it is the language of this opening only */ }
  applyToPage();
  listeners.forEach(l => l());
}
const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l); }; };

/** Puts `params` in the `{name}` places of a text. A place with no value is left as it is (a missing word shows, not a hole). */
export const fill = (text: string, params?: Params): string =>
  params ? text.replace(/\{(\w+)\}/g, (place, name: string) => name in params ? String(params[name]) : place) : text;

/** The `{name}` places of a text (the check that a translation has the same ones). */
export const placesOf = (text: string): string[] => [...new Set([...text.matchAll(/\{(\w+)\}/g)].map(m => m[1]))].sort();

/**
 * A key written out where a text is not made at once (a table of titles, a state → text map): `keyOf("setup.target.jp")`. The type checks it
 * against `ja.ts`, and i18n.test.ts holds that a key written out anywhere is written so (or as the first argument of `t`), not as a plain
 * string, which a screen would show as it is. A key chosen by a value (a state, a kind) is a `Record<ThatUnion, MessageKey>`, which the
 * compiler holds whole: a state with no key does not compile.
 */
export const keyOf = (key: MessageKey): MessageKey => key;

/** The text of a key in the language of the screen; Japanese where English has no text for it. */
export function t(key: MessageKey, params?: Params): string {
  const text: string = (current === "en" ? en[key] : undefined) ?? ja[key];
  return fill(text, params);
}

/** `t` for a component: it draws again when the language changes. */
export function useT(): typeof t {
  useSyncExternalStore(subscribe, getLang, () => "ja" as Lang);
  return t;
}
export const useLang = (): Lang => useSyncExternalStore(subscribe, getLang, () => "ja" as Lang);

/** Which text a count takes (English: one/other; Japanese has the one form): `plural(n, { one: "1 trade", other: "{n} trades" })`. */
export function plural(n: number, forms: Partial<Record<Intl.LDMLPluralRule, string>> & { other: string }, params?: Params): string {
  const rule = new Intl.PluralRules(current === "en" ? "en-US" : "ja-JP").select(n);
  return fill(forms[rule] ?? forms.other, { n, ...params });
}
