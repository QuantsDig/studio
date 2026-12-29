/**
 * Each screen's way to its part of the handbook: a small link above the page, opened in another tab
 * as the menu's 「取説」 is. The chapters and headings are the handbook's own (ScreenHelp.test.tsx checks that each one is there).
 */
import { useEffect, useSyncExternalStore } from "react";
import { docsHref, docsTitle } from "./handbookWeb";
import { t, useLang } from "./i18n";
import { usePublicDemo } from "./publicDemo";

type Help = { chapter: string; heading?: string; title: string };

/**
 * Whether the screen shown is an FX Strategy's (its 「試算」「値を振る」 led to the stock chapter 06). The path does not
 * say it, so the Strategy's screen tells it with `useFxHelp`, and the links switch to `fxMore` while that screen is up.
 */
let fxShown = false;
const listeners = new Set<() => void>();
const setFxShown = (on: boolean) => { if (fxShown !== on) { fxShown = on; listeners.forEach(l => l()); } };
export function useFxHelp(on: boolean) {
  useEffect(() => { setFxShown(on); return () => setFxShown(false); }, [on]);
}
const FX_TRIAL: Help = { chapter: "03-strategy", heading: "FXのStrategy", title: "FXの試算と値を振る" };

/** A saved Strategy's own screen (`/strategies/{id}` or `/strategies/{id}/{version}`), where it is tried and its numbers are varied. */
const strategyDetail = (p: string) => {
  const parts = p.split("/").filter(Boolean);
  return parts[0] === "strategies" && ((parts.length === 2 && parts[1] !== "new") || (parts.length === 3 && /^\d+$/.test(parts[2])));
};

/**
 * Each screen's part of the handbook, and the other parts a reader of that screen goes to next (`more`, a
 * Strategy's screen is where it is tried and varied, the FX screen where a Strategy is tied to a pair). The first match wins.
 */
export const SCREEN_HELP: ({ match: (path: string) => boolean; more?: Help[]; fxMore?: Help[] } & Help)[] = [
  { match: p => p === "/", chapter: "00-intro", title: "はじめに" },
  { match: p => p === "/setup", chapter: "02-data", title: "データ" },
  { match: strategyDetail, chapter: "03-strategy", title: "Strategy を作る", more: [
    { chapter: "06-backtest", heading: "口座の試算（バックテスト）", title: "試算" },
    { chapter: "06-backtest", heading: "値を振る（数を動かして良い所を探す）", title: "値を振る" },
  ], fxMore: [FX_TRIAL] },
  { match: p => p === "/strategies" || p.startsWith("/strategies/"), chapter: "03-strategy", title: "Strategy を作る" },
  { match: p => p === "/features" || p.startsWith("/features/"), chapter: "10-feature", title: "分析指標" },
  { match: p => p === "/parts" || p.startsWith("/parts/"), chapter: "10-feature", heading: "部品（スクリプトの断片）", title: "部品" },
  { match: p => p === "/operations" || p.startsWith("/operations/"), chapter: "07-operations", heading: "運用", title: "運用" },
  { match: p => p === "/practices" || p.startsWith("/practices/"), chapter: "07-operations", heading: "練習", title: "練習" },
  { match: p => p === "/report", chapter: "07-operations", heading: "レポート", title: "レポート" },
  { match: p => p === "/compare", chapter: "06-backtest", heading: "試算を比べる", title: "試算を比べる" },
  { match: p => p === "/accounts", chapter: "07-operations", heading: "口座", title: "口座" },
  { match: p => p === "/fx", chapter: "09-chart", heading: "為替の足を見る（為替）", title: "為替の足を見る", more: [
    { chapter: "09-chart", heading: "Strategy を試す・結び付ける・自動で注文する", title: "結び付けと自動売買" },
    FX_TRIAL,
  ] },
  { match: p => p === "/try", chapter: "09-chart", heading: "移動平均を試す（架空のペア）", title: "移動平均を試す" },
  { match: p => p === "/rules", chapter: "11-rules", title: "前提とルール" },
  { match: p => p.startsWith("/qql/"), chapter: "08-qql", title: "QQL で調べる" },
];

/** The handbook's address of a heading: its text with the spaces made "-" (scripts/build-handbook.mjs `slug`). */
export const helpHref = (h: { chapter: string; heading?: string }) =>
  docsHref(h.chapter, h.heading ? h.heading.trim().replace(/[\s　]+/g, "-") : undefined);

export function ScreenHelp({ path }: { path: string }) {
  useLang();
  const fx = useSyncExternalStore(l => { listeners.add(l); return () => { listeners.delete(l); }; }, () => fxShown);
  // The public demo: only the screen's own part. The others lead to what the demo does not have (binding, auto orders, 値を振る:
  // 検証 2026-12-22).
  const publicDemo = usePublicDemo();
  const help = SCREEN_HELP.find(h => h.match(path));
  if (!help) return null;
  const more = publicDemo ? undefined : fx && help.fxMore ? help.fxMore : help.more;
  return <p className="screen-help"><a href={helpHref(help)} target="_blank" rel="noopener" title={docsTitle()}>{t("help.screen", { title: help.title })}</a>
    {more?.map(m => <span key={m.title}>・<a href={helpHref(m)} target="_blank" rel="noopener" title={docsTitle()}>{m.title}</a></span>)}</p>;
}
