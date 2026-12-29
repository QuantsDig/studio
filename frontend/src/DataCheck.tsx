import { useEffect, useRef, useState } from "react";
import { strategyApi, type DataCheck, type ParamValue, type StrategySource } from "./api";
import { keyOf, plural, t, useLang, type MessageKey } from "./i18n";
import { num } from "./i18n/fmt";
import { usePublicDemo } from "./publicDemo";

/** The source ids of the answer in the words the screens use elsewhere (the id stays beside it). */
const SOURCE_NAMES: Record<string, MessageKey> = {
  "equities/bars/daily": keyOf("dc.src.bars"),
  "equities/master": keyOf("dc.src.master"),
  "equities/valuation": keyOf("dc.src.valuation"),
  "fins/summary": keyOf("dc.src.fins"),
  "fins/earnings-date": keyOf("dc.src.earningsDate"),
  "markets/calendar": keyOf("dc.src.calendar"),
  "indices/bars/daily/topix": keyOf("dc.src.topix"),
  "indices/bars/daily": keyOf("dc.src.indices"),
  "markets/margin-interest": keyOf("dc.src.marginInterest"),
  "markets/margin-alert": keyOf("dc.src.marginAlert"),
  "markets/short-sale-report": keyOf("dc.src.shortReport"),
  "markets/short-ratio": keyOf("dc.src.shortRatio"),
  "boj/FM08/FXERD04": keyOf("dc.src.usdjpy"),
};
export const sourceName = (id: string) => id in SOURCE_NAMES ? t(SOURCE_NAMES[id]) : id;

const GAP_KINDS: Record<DataCheck["needs"][number]["gaps"][number]["kind"], MessageKey> = {
  before_first_row: keyOf("dc.gap.before"),
  after_last_row: keyOf("dc.gap.after"),
  no_rows: keyOf("dc.gap.none"),
};
const range = (from: string, to: string) => (from === to ? from : t("dc.range", { from, to }));

/** What the answer says in one line's worth: the days of the period the Lake lacks, and the plans that reach the whole period. */
export function summarize(check: DataCheck) {
  const gaps = check.needs.flatMap(n => n.gaps.map(g => ({ source: n.source, kind: g.kind, from: g.from, to: g.to })));
  // A plan reaches the period when it provides and reaches it for every source it is the question of (the Bank of Japan's has no plan).
  const planned = check.needs.filter(n => n.plans);
  const names = planned[0]?.plans?.map(p => p.plan) ?? [];
  const covering = check.period ? names.filter(name => planned.every(n => n.plans!.find(p => p.plan === name)?.covers_period === true)) : [];
  return { gaps, covering, planned: planned.length > 0 };
}

/** The last day the system has data for, and its distance from today (the system runs from this day: with the Free plan it is about 12 weeks back). Facts only. */
export function lastDayLine(check: DataCheck): string | undefined {
  if (!check.data_last_day) return undefined;
  const n = check.days_before_today;
  const when = typeof n === "number" ? (n === 0 ? t("dc.today") : n > 0 ? plural(n, { one: t("dc.daysBefore.one", { n }), other: t("dc.daysBefore.other", { n }) }) : "") : "";
  return t("dc.lastDay", { day: check.data_last_day, when });
}

/** The one line (empty when the Lake lacks nothing of the period). */
export function dataCheckLine(check: DataCheck): string | undefined {
  const { gaps, covering, planned } = summarize(check);
  if (gaps.length === 0 || !check.period) return undefined;
  const first = gaps[0];
  const more = gaps.length > 1 ? t("dc.more", { n: gaps.length - 1 }) : "";
  const plans = planned ? t("dc.plans", { list: covering.length ? covering.join(t("dc.listSep")) : t("dc.noPlans") }) : "";
  return t("dc.line", { from: check.period.from, to: check.period.to, source: sourceName(first.source), range: range(first.from, first.to), kind: t(GAP_KINDS[first.kind]), more, plans });
}

const cell = (p: NonNullable<DataCheck["needs"][number]["plans"]>[number]) =>
  !p.provided ? t("dc.cell.none") : p.covers_period === null ? t("dc.cell.reach", { range: range(p.reaches.from, p.reaches.to) }) : p.covers_period ? t("dc.cell.covers") : t("dc.cell.notCovers");

/**
 * What the script reads of the data beside what the Lake holds of it and what the plans reach, for the period on the screen.
 * One line when the Lake lacks days of the period; the sources, the Lake's days and the plans are in a fold. Facts only: it
 * never stops a save or a run, and it says nothing when the answer cannot be had (an older server, a failed request).
 */
export function DataCheckNote({ source, parameters, from, to, hold }: { source: StrategySource | undefined; parameters: Record<string, ParamValue> | undefined; from: string; /** Left out: to the last day of the Lake's daily bars (an operation runs to the latest day). */ to?: string; /** The definition's next answer is awaited: nothing is asked (the source shown is the last one, the parameters may be typed on it), the note shown stays, and one question is asked once the answer is in. */ hold?: boolean }) {
  useLang();
  const [check, setCheck] = useState<DataCheck>();
  // The question whose answer could not be had: nothing is said for it (an older server, a failed request).
  const [failed, setFailed] = useState<string>();
  const cache = useRef(new Map<string, DataCheck>());
  // The public demo answers 403 to this question (it runs no Japanese stock check): it is not asked, and nothing is said.
  const publicDemo = usePublicDemo();
  const key = !publicDemo && source && from && (!to || from <= to) ? JSON.stringify([source, parameters ?? {}, from, to ?? null]) : undefined;
  useEffect(() => {
    if (hold) return;
    if (!key || !source) { setCheck(undefined); return; }
    const hit = cache.current.get(key);
    if (hit) { setCheck(hit); return; }
    const controller = new AbortController();
    // A moment's wait: typing a date or a parameter asks once, not on every key.
    const timer = window.setTimeout(() => {
      strategyApi.dataCheck({ ...source, parameters, from, ...(to ? { to } : {}) }, controller.signal)
        .then(answer => { cache.current.set(key, answer); setCheck(answer); }, () => { setCheck(undefined); setFailed(key); });
    }, 300);
    return () => { window.clearTimeout(timer); controller.abort(); };
  }, [key, hold]);
  // Asked and not answered yet: the place the answer takes, in its own words, so the answer does not push down what is under it
  // (about 0.5 s after the form, the line and the fold came in and moved its buttons about 88px).
  if (!check) return key && failed !== key ? <div className="strategy-data-check" role="status" aria-label={t("dc.aria")}>
    <p className="muted strategy-data-last-day">{t("dc.reading")}</p>
    {/* The same fold as the answer's, so the place is as high (83px while waiting, 67px answered). */}
    <details className="strategy-description-fold" onToggle={e => { e.currentTarget.open = false; }}><summary>{t("dc.fold")}</summary></details>
  </div> : null;
  const line = dataCheckLine(check);
  const lastDay = lastDayLine(check);
  const planNames = check.needs.find(n => n.plans)?.plans?.map(p => p.plan) ?? [];
  return <div className="strategy-data-check" role="group" aria-label={t("dc.aria")}>
    {lastDay && <p className="muted strategy-data-last-day">{lastDay}</p>}
    {line && <p className="muted" role="note">{line}</p>}
    <details className="strategy-description-fold">
      <summary>{t("dc.foldCount", { n: check.needs.length })}</summary>
      <table className="strategy-table">
        <thead><tr><th>{t("dc.col.source")}</th><th>{t("dc.col.reads")}</th><th>{t("dc.col.lake")}</th><th>{t("dc.col.gaps")}</th>{planNames.map(p => <th key={p}>{p}</th>)}</tr></thead>
        <tbody>{check.needs.map(n => <tr key={n.source}>
          <td title={n.source}>{sourceName(n.source)}</td>
          <td>{n.reads.length ? n.reads.join(t("dc.listSep")) : t("dc.perDay")}</td>
          <td>{n.lake.from && n.lake.to ? t("dc.lakeRange", { n: num(n.lake.rows), range: range(n.lake.from, n.lake.to) }) : t("dc.lakeRows", { n: num(n.lake.rows) })}</td>
          <td>{n.gaps.length ? n.gaps.map(g => t("dc.gapItem", { range: range(g.from, g.to), kind: t(GAP_KINDS[g.kind]) })).join(t("dc.gapSep")) : t("dc.none")}</td>
          {planNames.map(name => {
            const p = n.plans?.find(x => x.plan === name);
            return <td key={name} title={p ? t("dc.reaches", { today: check.today, range: range(p.reaches.from, p.reaches.to) }) : undefined}>{p ? cell(p) : "—"}</td>;
          })}
        </tr>)}</tbody>
      </table>
      <p className="muted">{t("dc.note", { date: check.plan_table.checked_on })}{(check.unchecked_roles ?? 0) > 0 && t("dc.unchecked", { n: check.unchecked_roles ?? 0 })}</p>
    </details>
  </div>;
}

/** The days each plan reaches today, with nothing of a Strategy: the daily bars every Strategy reads are the question (the other sources reach the same days). */
const MINIMAL = { script: "import primary jquants.equity.daily as s\nentry(s.close > 0)\nexit(s.close < 0)" };

/** A line for the data settings, by the plan choice: the days each J-Quants plan reaches today, and the days the Lake holds. Silent when the answer cannot be had. */
export function PlanRanges() {
  useLang();
  const [check, setCheck] = useState<DataCheck>();
  useEffect(() => {
    const controller = new AbortController();
    strategyApi.dataCheck({ definition: MINIMAL } as StrategySource, controller.signal).then(setCheck, () => setCheck(undefined));
    return () => controller.abort();
  }, []);
  const bars = check?.needs.find(n => n.source === "equities/bars/daily");
  if (!check || !bars?.plans) return null;
  const lastDay = lastDayLine(check);
  return <p className="muted" role="note">{lastDay && t("dc.sentence", { text: lastDay })}{t("dc.planDays", { today: check.today, list: bars.plans.map(p => t("dc.planItem", { plan: p.plan, range: range(p.reaches.from, p.reaches.to) })).join(t("dc.listSep")) })}
    {bars.lake.from && bars.lake.to ? t("dc.lakeBars", { range: range(bars.lake.from, bars.lake.to) }) : ""}{t("dc.planNote", { date: check.plan_table.checked_on, button: t("acq.jq.check") })}</p>;
}
