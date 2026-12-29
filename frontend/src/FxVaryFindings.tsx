import { useState, type ReactNode } from "react";
import { metricName, numberText } from "./FxVaryTerrain";
import { Term, TERM } from "./Term";
import { t, plural, useLang } from "./i18n";
import { num } from "./i18n/fmt";
import { tn } from "./i18n/nodes";
import type { VaryRuns } from "./fxVaryLogic";

// What おまかせで探す found (qql.md 2.11c `effects`・`narrow`・`hold`・`tried_before`), in the order a person reads it): the whole rule's spread over the ranges first, then which numbers move it, then the good
// places with the values around them, then what they gave on the period kept back. Numbers only: no place is called the best, and
// the count of runs tried stays beside every largest.

type Table = { columns: string[]; rows: unknown[][] };
export type SearchAnswer = {
  total_runs?: number;
  /** Where the bars held end beside the period's end (a live answer only). */
  fx_data?: import("./fxData").FxData;
  effects?: { by: string; parts?: number; runs: number; left_out: number; min_trades?: number; all: { positive_share: number | null; median: number | null; ranges: Table }; names: Table; bins: Table; pairs: Table };
  narrow?: { by: string; min_trades?: number; done: { stage: number; runs: number; half_width: number }[]; places: Table; edges: Table; alike?: Table;
    /** What the places were chosen from: the runs with enough trades, the most trades, and how many came out above 0. */
    read?: { runs: number; min_trades: number; with_min_trades: number; most_trades: number; counted: number; positive: number; median: number | null; best: number | null } };
  hold?: { from: string; search_to?: string; places: Table; sample?: { by: string; runs: number; left_out: number; columns: string[]; rows: unknown[][]; rank_corr: number | null };
    looks_before?: { searched: number; held: number; trials?: number };
    /** The first day no earlier query of rules of this shape has looked at, and the calendar days from it to the end. */
    unseen?: { from: string; days: number } | null };
  tried_before?: { queries: number; runs: number; added_at_most: number; lines_unreadable: number };
};
/** A name the screen knows more of: its words, whether it is a time (minutes since 00:00), and its range. */
export type NameInfo = { label?: string; time?: boolean; from?: number; to?: number; whole?: boolean; log?: boolean };

const col = (table: Table | undefined, name: string) => table ? table.columns.indexOf(name) : -1;
/** A count of runs (points tried), with its number written as the screen writes numbers. */
const runsText = (n: number) => plural(n, { one: t("varyf.runs.one", { n: num(n) }), other: t("varyf.runs.other", { n: num(n) }) });
const asNum = (v: unknown) => typeof v === "number" && Number.isFinite(v) ? v : null;
const percent = (v: number | null | undefined) => v === null || v === undefined ? "—" : `${(v * 100).toFixed(1)}%`;
const clock = (m: number) => `${Math.floor(m / 60)}:${String(Math.round(m) % 60).padStart(2, "0")}`;
/** A value of a name in words: a time as H:MM, a whole number whole, others to 4 significant digits. */
export function valueText(info: NameInfo | undefined, v: number): string {
  if (info?.time) return clock(v);
  return Number.isInteger(v) ? String(v) : String(Number(v.toPrecision(4)));
}
/** A day of the answer (`2026-08-04` or `2026-08-04T00:00+09:00`) as the language writes it: 2026年8月4日 (ja), 8/4/2026 (en). */
export const dayText = (text: string) => { const m = /^(\d{4})-(\d{2})-(\d{2})/.exec(text); return m ? t("varyf.day", { y: m[1], m: Number(m[2]), d: Number(m[3]) }) : text; };
const returnText = (v: number | null) => v === null ? "—" : `${v > 0 ? "+" : ""}${(v * 100).toFixed(2)}%`;
const sign = (v: number | null) => v === null ? "" : v > 0 ? "win" : v < 0 ? "loss" : "";

/** The values around a place: its value and the box the last stage looked in (a share of the range, cut at its ends). */
export function placeRange(info: NameInfo | undefined, v: number, half: number): [number, number] | undefined {
  if (info?.from === undefined || info.to === undefined || !(half > 0)) return undefined;
  const { from, to } = info;
  let lo: number, hi: number;
  if (info.log && from > 0) { const r = Math.log(to / from) * half; lo = v / Math.exp(r); hi = v * Math.exp(r); }
  else { const r = (to - from) * half; lo = v - r; hi = v + r; }
  lo = Math.max(from, lo); hi = Math.min(to, hi);
  if (info.whole || info.time) { lo = Math.ceil(lo); hi = Math.floor(hi); }
  return [lo, hi];
}

/**
 * Why no place was chosen, in numbers (narrow.read; no verdict): too few trades, or every run counted at 0 or below. Undefined when
 * a place above 0 was chosen, or the answer has no read.
 */
export function noPlaceText(nw: SearchAnswer["narrow"], places: number, anyAbove: boolean): string | undefined {
  const r = nw?.read;
  if (!r || (places > 0 && anyAbove)) return undefined;
  const by = metricName(nw!.by);
  // Places chosen, none above 0: they stay in the table below; this says so of them, with the runs they came from.
  const figures = { by, median: numberText(nw!.by, r.median), best: numberText(nw!.by, r.best) };
  if (places > 0) return t("varyf.none.flat", { ...figures, min: r.min_trades, with: num(r.with_min_trades), positive: num(r.positive), counted: num(r.counted) });
  if (r.with_min_trades === 0) return t("varyf.none.few", { min: r.min_trades, runs: num(r.runs), most: r.most_trades });
  return t("varyf.none.some", { ...figures, min: r.min_trades, runs: num(r.runs), with: num(r.with_min_trades), positive: num(r.positive), counted: num(r.counted) });
}

/** The line under the period kept back: how often the search side has looked at it before, and the first day not yet looked at. */
export function heldLookText(hold: NonNullable<SearchAnswer["hold"]>): string {
  const seen = hold.looks_before?.searched ?? 0, from = dayText(hold.from);
  const looked = seen > 0 ? plural(seen, { one: t("varyf.looked.one", { from }), other: t("varyf.looked.other", { from }) }) : t("varyf.looked.none", { from });
  const unseen = hold.unseen === undefined ? "" : hold.unseen === null ? t("varyf.unseen.none") : t("varyf.unseen", { from: dayText(hold.unseen.from), days: hold.unseen.days });
  return looked + unseen;
}

export function FxVaryFindings({ answer, data, names, onApply, next, searched }: {
  answer: SearchAnswer; data: VaryRuns; names: Record<string, NameInfo>;
  /** 規則に戻す: told a place's values by name (not given on a page with no script to write into). */
  onApply?: (values: Record<string, number>) => void;
  /** What to try next when no place was chosen: the pairs together, a longer period (on the screen that runs it). */
  next?: { pairs?: () => void; longer?: () => void };
  /** A place's column on the period searched, when the runs are not FX trades (a stock search: its figure beside the expectation). */
  searched?: { head: string; cell: (run: number) => ReactNode;
    /** The same place in the months kept back (a stock search's `hold`, which parts one run by month): its words and column. */
    held?: { note: string; head: string; cell: (run: number) => ReactNode; all?: ReactNode } };
}) {
  useLang();
  const [asked, setAsked] = useState<number>();
  const fx = answer.effects, nw = answer.narrow, hold = answer.hold, before = answer.tried_before;
  const by = nw?.by ?? fx?.by ?? "day_ratio";
  const label = (n: string) => names[n]?.label ?? n;
  const total = answer.total_runs ?? data.runs.length;
  const priorRuns = before ? before.runs + before.added_at_most : 0;
  // The places, with each run's values (the rows' first columns after `stage`).
  const places = (nw?.places.rows ?? []).map((row, i) => {
    const run = Number(row[col(nw!.places, "run")]);
    const r = data.runs.find(x => x.seq === run);
    return { i, run, values: r?.values ?? [], own: asNum(row[2]), near: asNum(row[col(nw!.places, "near_median")]), trades: r?.numbers.trades ?? null };
  });
  const half = nw?.done.length ? nw.done[nw.done.length - 1].half_width : 0;
  const edges = (nw?.edges.rows ?? []).map(r => ({ name: String(r[1]), side: String(r[2]) }));
  const edgeNames = [...new Set(edges.map(e => (e.side === "from" ? t("varyf.edge.low", { name: label(e.name) }) : t("varyf.edge.high", { name: label(e.name) }))))];
  // 所ごとの広がり (alike): the runs as good as the place and nearest to it, and each name's values among them.
  const alikeRow = (run: number) => nw?.alike?.rows.find(r => Number(r[0]) === run);
  const alikeRuns = (run: number) => { const r = alikeRow(run); return r ? asNum(r[1]) ?? undefined : undefined; };
  const alikeOf = (run: number, name: string): [number, number] | undefined => {
    const r = alikeRow(run), v = r?.[col(nw!.alike, name)];
    return Array.isArray(v) && Number.isFinite(v[0]) && Number.isFinite(v[1]) ? [Number(v[0]), Number(v[1])] : undefined;
  };
  const valuesOf = (p: typeof places[number]) => Object.fromEntries(data.names.map((n, k) => [n, p.values[k]]));
  // Each place on the period searched and on the period kept back, in plain numbers: the return, wins and losses.
  const outcome = (p: typeof places[number], period: "search" | "hold") => {
    if (hold) {
      const r = hold.places.rows.find(x => Number(x[0]) === p.run && x[1] === period);
      const at = (c: string) => r ? asNum(r[col(hold.places, c)]) : null;
      return r ? { ret: at("sum_return"), wins: at("wins"), losses: at("losses"), trades: at("trades") } : undefined;
    }
    if (period === "hold") return undefined;
    const r = data.runs.find(x => x.seq === p.run);
    return r ? { ret: r.numbers.sum_return ?? null, wins: r.numbers.wins ?? null, losses: r.numbers.losses ?? null, trades: r.numbers.trades ?? null } : undefined;
  };
  const cell = (o: ReturnType<typeof outcome>, period: string) => <td data-label={period}>{o ? <><span className={sign(o.ret)}>{returnText(o.ret)}</span><small>{o.trades === 0 ? t("varyf.noTrades") : t("varyf.record", { wins: o.wins ?? "—", losses: o.losses ?? "—" })}</small></> : "—"}</td>;
  const share = (period: string) => { const r = hold?.sample?.rows.find(x => x[0] === period); return r ? { share: asNum(r[2]), runs: asNum(r[1]) } : undefined; };
  const asking = places.find(p => p.run === asked);
  return <div className="fx-vary-findings">
    {nw && <section className="fx-vary-step" aria-label={t("varyf.first.aria")}>
      <h4><span className="fx-vary-no">4</span>{t("varyf.first.title")}<Term name={TERM.holdPeriod} /></h4>
      <p className="fx-vary-tried">{tn("varyf.tried", { runs: <b>{runsText(total)}</b>, prior: priorRuns > 0 ? t("varyf.prior", { runs: runsText(priorRuns) }) : "" })}
        {searched?.held ? searched.held.note : hold ? t("varyf.heldNote", { from: dayText(hold.from) }) : t("varyf.noHeld")}</p>
      {(() => {
        const why = noPlaceText(nw, places.length, places.some(p => (p.own ?? 0) > 0));
        return why && <div className="fx-vary-none" role="status"><p>{why}</p>
          {next && (next.pairs || next.longer) && <p>{next.pairs && <button type="button" className="secondary" onClick={next.pairs}>{t("varyf.next.pairs")}</button>} {next.longer && <button type="button" className="secondary" onClick={next.longer}>{t("varyf.next.longer")}</button>}</p>}</div>;
      })()}
      {hold && <p className="muted fx-vary-looked">{heldLookText(hold)}</p>}
      {places.length === 0 && !nw.read && <p role="status">{(() => {
        const need = nw.min_trades ?? 1, most = Math.max(0, ...data.runs.map(r => r.numbers.trades ?? 0));
        return most < need ? t("varyf.nopick.few", { need, most }) : t("varyf.nopick.some", { need });
      })()}</p>}
      {places.length > 0 && <table className="fx-vary-hold fx-vary-first">
        <thead><tr><th></th><th>{t("varyf.th.values")}</th><th>{searched?.head ?? t("varyf.th.searchPl")}</th>{searched?.held ? <th>{searched.held.head}</th> : hold && <th>{t("varyf.th.holdPl")}</th>}{onApply && <th></th>}</tr></thead>
        <tbody>{places.map(p => <tr key={p.run}><th scope="row">{t("varyf.place", { n: p.i + 1 })}</th>
          <td>{data.names.map((n, k) => <span key={n} className="fx-vary-val">{label(n)} <b>{p.values[k] === undefined ? "—" : valueText(names[n], p.values[k])}</b></span>)}</td>
          {searched ? <td data-label={searched.head}>{searched.cell(p.run)}</td> : cell(outcome(p, "search"), t("varyf.period.search"))}{searched?.held ? <td data-label={searched.held.head}>{searched.held.cell(p.run)}</td> : hold && cell(outcome(p, "hold"), t("varyf.period.hold"))}
          {onApply && <td><button type="button" className="secondary" onClick={() => setAsked(asked === p.run ? undefined : p.run)}>{t("varyf.apply")}</button></td>}</tr>)}
        {hold?.sample ? <tr><th scope="row">{t("varyf.all")}</th><td className="muted">{t("varyf.all.note")}</td>
          {(["search", "hold"] as const).map(period => { const s = share(period); return <td key={period} data-label={period === "search" ? t("varyf.period.search") : t("varyf.period.hold")}>{s ? t("varyf.aboveZero", { share: percent(s.share), n: s.runs ?? "—" }) : "—"}</td>; })}{onApply && <td></td>}</tr>
          : fx && <tr><th scope="row">{t("varyf.all")}</th><td className="muted">{t("varyf.all.note")}</td><td data-label={t("varyf.period.search")}>{t("varyf.aboveZero", { share: percent(fx.all.positive_share), n: fx.runs })}</td>{searched?.held ? <td data-label={searched.held.head}>{searched.held.all ?? "—"}</td> : hold && <td>—</td>}{onApply && <td></td>}</tr>}</tbody>
      </table>}
      {asking && onApply && <div className="fx-vary-apply" role="group" aria-label={t("varyf.apply.aria", { n: asking.i + 1 })}>
        <p>{data.names.map((n, k) => `${label(n)} → ${valueText(names[n], asking.values[k])}`).join(t("varyf.sep"))}</p>
        <p className="muted">{t("varyf.apply.note")}</p>
        <button type="button" onClick={() => { onApply(valuesOf(asking)); setAsked(undefined); }}>{t("varyf.apply.do")}</button> <button type="button" className="secondary" onClick={() => setAsked(undefined)}>{t("varyf.apply.cancel")}</button>
      </div>}
    </section>}
    <details className="fx-vary-more">
    <summary>{t("varyf.more")}</summary>
    {fx && <section className="fx-vary-step" aria-label={t("varyf.spread.title")}>
      <h4>{t("varyf.spread.h")}</h4>
      <p className="muted">{hold?.search_to ? t("varyf.spread.until", { day: dayText(hold.search_to) }) : ""}{t("varyf.spread.count", { min: fx.min_trades ?? 1, runs: num(fx.runs), extra: fx.left_out ? t("varyf.spread.leftOut", { n: num(fx.left_out) }) : "" })}</p>
      <dl className="fx-vary-spread-tiles">
        <div><dt>{t("varyf.tile.share")}</dt><dd>{percent(fx.all.positive_share)}</dd></div>
        <div><dt>{t("varyf.tile.median")}<Term name={TERM.median} />{t("varyf.tile.by", { by: metricName(fx.by) })}</dt><dd>{numberText(fx.by, fx.all.median)}</dd></div>
        <div><dt>{t("varyf.tile.tried")}</dt><dd>{runsText(total)}</dd></div>
        <div><dt>{t("varyf.tile.before")}</dt><dd>{before ? t("varyf.before", { queries: before.queries, runs: runsText(before.runs), extra: before.added_at_most ? t("varyf.before.extra", { n: num(before.added_at_most) }) : "" }) : "—"}</dd></div>
      </dl>
    </section>}
    {fx && fx.names.rows.length > 0 && <section className="fx-vary-step" aria-label={t("varyf.names.title")}>
      <h4>{t("varyf.names.title")}</h4>
      <p className="muted">{t("varyf.names.note", { parts: fx.parts ?? 4 })}</p>
      <table className="fx-vary-effects-table">
        <thead><tr><th>{t("varyf.names.th.name")}</th><th>{t("varyf.names.th.width")}</th><th aria-hidden="true"></th><th>{t("varyf.names.th.agree")}</th><th>{t("varyf.names.th.best")}</th><th>{t("varyf.names.th.worst")}</th></tr></thead>
        <tbody>{(() => {
          const rows = [...fx.names.rows].sort((a, b) => (asNum(b[1]) ?? 0) - (asNum(a[1]) ?? 0));
          const most = Math.max(...rows.map(r => asNum(r[1]) ?? 0), 0);
          const binText = (name: string, bin: unknown) => {
            const b = fx.bins.rows.find(r => r[0] === name && r[1] === bin);
            return b ? t("varyf.range", { from: valueText(names[name], Number(b[2])), to: valueText(names[name], Number(b[3])) }) : "—";
          };
          return rows.map(r => {
            const name = String(r[0]), w = asNum(r[1]);
            return <tr key={name}><td>{label(name)}{names[name]?.label && <small className="muted"> {name}</small>}</td><td>{numberText(fx.by, w)}</td>
              <td className="fx-vary-bar-cell" aria-hidden="true"><span className="fx-vary-bar"><i style={{ width: `${most > 0 && w !== null ? w / most * 100 : 0}%` }} /></span></td>
              <td>{String(r[col(fx.names, "agree")] ?? "—")} / {String(r[col(fx.names, "parts_read")] ?? "—")}</td>
              <td>{binText(name, r[col(fx.names, "best_bin")])}</td><td>{binText(name, r[col(fx.names, "worst_bin")])}</td></tr>;
          });
        })()}</tbody>
      </table>
      {fx.pairs.rows.length > 0 && <p className="muted">{t("varyf.pairs", { list: [...fx.pairs.rows].sort((a, b) => (asNum(b[3]) ?? 0) - (asNum(a[3]) ?? 0)).slice(0, 3)
        .map(r => t("varyf.pairs.item", { a: label(String(r[0])), b: label(String(r[1])), v: numberText(fx.by, asNum(r[3])) })).join(t("varyf.sep")) })}</p>}
    </section>}
    {nw && <section className="fx-vary-step" aria-label={t("varyf.places.aria")}>
      <h4>{tn("varyf.places.title", { term: <Term name={TERM.goodPlace} />, n: places.length, stages: nw.done.length })}</h4>
      <p className="muted">{t("varyf.places.note", { metric: metricName(by), how: nw.alike ? t("varyf.places.alike") : t("varyf.places.last") })}</p>
      {places.map(p => <div key={p.run} className="fx-vary-place">
        <p>{tn("varyf.placeLine", { place: <b>{t("varyf.place", { n: p.i + 1 })}</b>, values: data.names.map((n, k) => {
          const v = p.values[k], r = alikeOf(p.run, n) ?? (v === undefined ? undefined : placeRange(names[n], v, half));
          return `${label(n)} ${v === undefined ? "—" : valueText(names[n], v)}${r ? t("varyf.rangeNote", { from: valueText(names[n], r[0]), to: valueText(names[n], r[1]) }) : ""}`;
        }).join(t("varyf.sep.dot")) })}</p>
        <p className="muted">{tn("varyf.placeStat", { alike: alikeRuns(p.run) !== undefined ? t("varyf.alikeRuns", { n: alikeRuns(p.run)! }) : "", own: <span className={sign(p.own)}>{numberText(by, p.own)}</span>, near: <span className={sign(p.near)}>{numberText(by, p.near)}</span>, trades: p.trades ?? "—" })}</p>
      </div>)}
      {edgeNames.length > 0 && <p className="muted">{t("varyf.edges", { names: edgeNames.join(t("varyf.sep")) })}</p>}
    </section>}
    {hold && <section className="fx-vary-step" aria-label={t("varyf.result.aria")}>
      <h4>{t("varyf.result.h", { from: dayText(hold.from) })}</h4>
      <p className="muted">{t("varyf.result.note", { looks: hold.looks_before ? t("varyf.result.looks", { searched: hold.looks_before.searched, held: hold.looks_before.held }) : "" })}</p>
      <table className="fx-vary-hold">
        <thead><tr><th></th><th>{t("varyf.period.search")}</th><th>{t("varyf.period.hold")}</th></tr></thead>
        <tbody>{places.map(p => {
          const rows = hold.places.rows.filter(r => Number(r[0]) === p.run);
          const at = col(hold.places, by), tr = col(hold.places, "trades");
          const cell = (period: string) => { const r = rows.find(x => x[1] === period); const v = r ? asNum(r[at]) : null; return <td><span className={sign(v)}>{numberText(by, v)}</span>{t("varyf.tradesAfter", { n: r ? String(r[tr] ?? "—") : "—" })}</td>; };
          return <tr key={p.run}><th scope="row">{t("varyf.place", { n: p.i + 1 })}</th>{cell("search")}{cell("hold")}</tr>;
        })}
        {hold.sample && (() => {
          const row = (period: string) => hold.sample!.rows.find(r => r[0] === period);
          const s = row("search"), h = row("hold");
          return <tr><th scope="row">{t("varyf.allShare")}</th><td>{t("varyf.shareOf", { share: percent(s ? asNum(s[2]) : null), n: s ? String(s[1]) : "—" })}</td><td>{t("varyf.shareOf", { share: percent(h ? asNum(h[2]) : null), n: h ? String(h[1]) : "—" })}</td></tr>;
        })()}</tbody>
      </table>
      {hold.sample && <p className="muted">{tn("varyf.rank", { metric: metricName(hold.sample.by), corr: hold.sample.rank_corr === null ? "—" : `${hold.sample.rank_corr > 0 ? "+" : ""}${hold.sample.rank_corr.toFixed(2)}`, term: <Term name={TERM.rankCorr} /> })}</p>}
    </section>}
    </details>
  </div>;
}
