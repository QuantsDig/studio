import { FxVaryFindings, valueText, type NameInfo } from "./FxVaryFindings";
import { netPercent, sidePercent } from "./ESides";
import type { VaryRun } from "./fxVaryLogic";
import { metricName, numberText } from "./FxVaryTerrain";
import { useEffect, useRef, useState } from "react";
import { strategyApi, type Parameter, type StrategyDefinition } from "./api";
import { InstrumentsHold } from "./InstrumentsHold";
import { plural, t, useLang } from "./i18n";
import { num } from "./i18n/fmt";
import { tn } from "./i18n/nodes";
import { Term, TERM } from "./Term";
import { HOLD_FIGURES, SPREAD_COLUMNS, STOCK_FIGURES, instrumentsSearch, type InstrumentsSearchAnswer } from "./instrumentsSearchLogic";

/** A point's figure beside its trades (`side` "hold_" for the months held). */
const figureCell = (numbers: Record<string, number | null> | undefined, by: string, side: string) => {
  const v = numbers?.[`${side}${by}`] ?? null;
  return <><span className={sign(v)}>{numberText(by, v)}</span><small>{t("isearch.trades", { n: numbers?.[`${side}trades`] ?? "—" })}</small></>;
};
const sign = (v: number | null | undefined) => v === null || v === undefined ? "" : v > 0 ? "win" : v < 0 ? "loss" : "";

/**
 * 日本株の最適化の結果: the points of an `instruments` `sample` (with `auto`・`effects`・
 * `narrow`), read as the FX search is (FxVaryFindings: the places first, then which numbers move it), then every point as a row.
 * Each point's figures are beside the expectation of buying at random on the days it bought; numbers only, no place called good.
 */
export function InstrumentsSearch({ result, query, parameters, onApply }: {
  result: InstrumentsSearchAnswer; query?: unknown;
  /** 規則に戻す: a place's values by name (given where there is a script to write them into). */
  onApply?: (values: Record<string, number>) => void;
  /** The Strategy's numbers, for their `@comment` (read from the query's definition when not given). */
  parameters?: Parameter[];
}) {
  useLang();
  const { answer, data, names: bare } = instrumentsSearch(result);
  // Each number by its meaning (its @comment), as the Strategy's page shows it, with `$name` small.
  const comments = useComments(parameters ? undefined : query, parameters);
  const names = Object.fromEntries(Object.entries(bare).map(([n, info]) => [n, comments[n] ? { ...info, label: comments[n] } : info]));
  const label = (n: string) => names[n]?.label ?? n;
  const saved = useSavedDay(result.hold ? query : undefined);
  const held = Boolean(result.hold);
  const by = result.narrow?.by ?? result.effects?.by ?? STOCK_FIGURES[0];
  const at = (run: number) => data.runs[run];
  const stages = result.narrow?.done?.length ?? 0;
  const auto = Boolean(result.auto?.names);
  return <section className="instruments-search" aria-label={t("isearch.aria")}>
    <p>{tn("isearch.lead", {
      names: data.names.map(label).join(t("isearch.listSep")), auto: auto ? t("isearch.auto") : "",
      count: <b>{plural(data.runs.length, { one: t("isearch.count.one", { n: data.runs.length }), other: t("isearch.count.other", { n: data.runs.length }) })}</b>,
      stages: stages > 0 ? t("isearch.stages", { n: stages }) : "", term: <Term name={TERM.difference} />,
    })}</p>
    {(answer.effects || answer.narrow) && <FxVaryFindings answer={answer} data={data} names={names} onApply={onApply}
      searched={{ head: held ? t("isearch.months.search", { name: metricName(by) }) : metricName(by), cell: run => figureCell(at(run)?.numbers, by, ""),
        ...(result.hold ? { held: { head: t("isearch.months.hold", { name: metricName(by) }), cell: (run: number) => figureCell(at(run)?.numbers, by, "hold_"),
          all: heldAll(result, by),
          note: t("isearch.holdNote", { from: result.hold.from }) } } : {}) }} />}
    {result.hold && <InstrumentsHold result={result} hold={result.hold} by={by} saved={saved} />}
    <details className="instruments-search-points" open={!answer.narrow}>
      <summary>{t("isearch.tried", { n: data.runs.length })}</summary>
      <PointsTable result={result} names={names} />
    </details>
  </section>;
}

/** A point's values and figures as a cell's text: the trades as counts, the spread's columns in their own units. */
function cellText(key: string, v: number | null | undefined): string {
  if (v === null || v === undefined) return "—";
  if (key.endsWith("trades") || key === "i_traded" || key === "i_far_gains" || key === "i_far_losses") return num(v);
  if (key === "i_above_1") return `${(v * 100).toFixed(1)}%`;
  if (key === "i_gains_sum") return sidePercent(v, "+");
  if (key === "i_losses_sum") return sidePercent(v, "−");
  if (key === "i_net") return netPercent(v);
  if (key === "i_gain_to_loss") return t("isearch.ratio", { n: v.toFixed(2) });
  return numberText(key.replace(/^hold_/, ""), v);
}
/** A figure with no trade to read it from (a side of `hold` where the point bought nothing): said so, not a bare "—". */
const noTrades = (key: string, r: VaryRun) => {
  if (key.endsWith("trades") || key.startsWith("i_") || r.numbers[key] !== null && r.numbers[key] !== undefined) return false;
  return r.numbers[key.startsWith("hold_") ? "hold_trades" : "trades"] === 0;
};
const cellSign = (key: string, v: number | null | undefined) =>
  key.endsWith("trades") || key === "i_traded" || key === "i_above_1" || key === "i_gain_to_loss" || key.startsWith("i_far") ? ""
  : key === "i_gains_sum" ? (v ? "win" : "") : key === "i_losses_sum" ? (v ? "loss" : "") : sign(v);

/**
 * Every point as a row: its values, its figures (beside the expectation; with `hold`, the months searched and the months held)
 * and, when the answer has them, how its trades spread over the instruments (勝ち側・負け側). A head sorts the rows by it
 * (again: the other way; a third time: back to the points' order). Used on the answer and while the points come in.
 */
export function PointsTable({ result, names, parameters }: {
  result: InstrumentsSearchAnswer; names?: Record<string, NameInfo>;
  /** The Strategy's numbers, for their `@comment` (when `names` is not given). */
  parameters?: Parameter[];
}) {
  useLang();
  const { data, names: bare } = instrumentsSearch(result);
  const comments = commentsOf(parameters);
  const info = names ?? Object.fromEntries(data.names.map(n => [n, comments[n] ? { ...bare[n], label: comments[n] } : bare[n]]));
  const label = (n: string) => info[n]?.label ?? n;
  const held = Boolean(result.hold);
  const spread = (result.sample?.points ?? []).some(p => p.instruments?.gains);
  const [spreadOn, setSpreadOn] = useState(true);
  const [sort, setSort] = useState<{ key: string; down: boolean }>();
  const columns: { key: string; head: string }[] = [
    ...(held
      ? [{ key: "trades", head: t("isearch.col.tradesSearch") }, ...HOLD_FIGURES.map(f => ({ key: f, head: t("isearch.months.search", { name: metricName(f) }) })),
        { key: "hold_trades", head: t("isearch.col.tradesHold") }, ...HOLD_FIGURES.map(f => ({ key: `hold_${f}`, head: t("isearch.months.hold", { name: metricName(f) }) }))]
      : [{ key: "trades", head: t("isearch.col.trades") }, ...STOCK_FIGURES.map(f => ({ key: f, head: metricName(f) }))]),
    ...(spread && spreadOn ? SPREAD_COLUMNS.map(c => ({ key: c.key, head: t(c.head) })) : []),
  ];
  // Whether the table runs past its box: said above it (a picture of the page shows no scroll bar) and shaded at the right edge until the end is reached.
  const box = useRef<HTMLDivElement>(null);
  const [wide, setWide] = useState(false);
  const [ended, setEnded] = useState(false);
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const measure = () => setWide(el.scrollWidth > el.clientWidth + 2);
    measure();
    const watch = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(measure);
    watch?.observe(el);
    return () => watch?.disconnect();
  }, [columns.length, data.names.length]);
  const valueAt = (r: VaryRun, key: string): number | null => {
    const k = data.names.indexOf(key);
    if (k >= 0) return Number.isFinite(r.values[k]) ? r.values[k] : null;
    return r.numbers[key] ?? null;
  };
  const rows = sort ? [...data.runs].sort((a, b) => {
    const x = valueAt(a, sort.key), y = valueAt(b, sort.key);
    // Points without the figure last, either way.
    if (x === null || y === null) return x === null ? (y === null ? a.seq - b.seq : 1) : -1;
    return sort.down ? y - x : x - y;
  }) : data.runs;
  const head = (key: string, text: React.ReactNode) => {
    const on = sort?.key === key;
    return <th key={key} className="instruments-points-sorted" aria-sort={on ? (sort.down ? "descending" : "ascending") : undefined}>
      <button type="button" className="link instruments-search-sort" onClick={() => setSort(on ? (sort.down ? { key, down: false } : undefined) : { key, down: true })}>
        {text}{on ? (sort.down ? " ▼" : " ▲") : ""}</button></th>;
  };
  return <>
    {spread && <p className="instruments-search-spread"><label><input type="checkbox" checked={spreadOn} onChange={e => setSpreadOn(e.target.checked)} /> {t("isearch.spread.show")}<Term name={TERM.sides} /></label>
      {spreadOn && <small className="muted">{t("isearch.spread.note", { held: held ? t("isearch.spread.noHold") : "" })}</small>}</p>}
    <p className="muted instruments-search-sort-note">{t("isearch.sortNote")}</p>
    {wide && <p className="muted instruments-points-wide">{t("isearch.wide", { n: 1 + (data.staged ? 1 : 0) + data.names.length + columns.length })}</p>}
    <div className={`table-scroll instruments-points${wide && !ended ? " instruments-points-cut" : ""}`} ref={box} onScroll={e => setEnded(e.currentTarget.scrollLeft + e.currentTarget.clientWidth >= e.currentTarget.scrollWidth - 2)}><table>
      <thead><tr><th className="instruments-points-name">{t("isearch.col.point")}</th>{data.staged && <th>{t("isearch.col.stage")}</th>}{data.names.map(n => head(n, <>{label(n)}{info[n]?.label && <small className="muted"> {n}</small>}</>))}{columns.map(c => head(c.key, c.head))}</tr></thead>
      <tbody>{rows.map(r => <tr key={r.seq}><th scope="row" className="instruments-points-name">{result.sample?.points?.[r.seq]?.name ?? r.seq + 1}</th>{data.staged && <td>{r.stage ?? 0}</td>}
        {r.values.map((v, k) => <td key={k}>{Number.isFinite(v) ? valueText(info[data.names[k]], v) : "—"}</td>)}
        {columns.map(c => <td key={c.key} className={cellSign(c.key, r.numbers[c.key]) || undefined}>{noTrades(c.key, r) ? <span className="muted">{t("isearch.noTrades")}</span> : cellText(c.key, r.numbers[c.key])}</td>)}</tr>)}</tbody>
    </table></div>
  </>;
}

/** The `@comment` of each number: of the parameters given, else of the definition the query ran (analysed once). */
function useComments(query: unknown, parameters: Parameter[] | undefined): Record<string, string> {
  const definition = (query as { strategy?: { definition?: StrategyDefinition } } | undefined)?.strategy?.definition;
  const key = definition ? JSON.stringify(definition) : "";
  const [read, setRead] = useState<Record<string, string>>({});
  useEffect(() => {
    if (!definition) { setRead({}); return; }
    const stop = new AbortController();
    strategyApi.analyze(definition, stop.signal).then(a => setRead(commentsOf(a.parameters))).catch(() => undefined);
    return () => stop.abort();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);
  return parameters ? commentsOf(parameters) : read;
}
const commentsOf = (ps: Parameter[] | undefined) => Object.fromEntries((ps ?? []).filter(p => p.comment).map(p => [p.name, p.comment!]));

/** When the query's saved Strategy version was saved (a definition written into the query, from no version, has no such day). */
function useSavedDay(query: unknown): { day: string; label: string } | null {
  // The form saved writes the definition into `strategy` and the version it came from into `source`.
  const q = query as { source?: { id?: unknown; version?: unknown }; strategy?: { id?: unknown; version?: unknown } } | undefined;
  const ref = typeof q?.source?.id === "string" ? q.source : q?.strategy;
  const id = typeof ref?.id === "string" ? ref.id : null;
  const version = typeof ref?.version === "number" ? ref.version : null;
  const [saved, setSaved] = useState<{ day: string; label: string } | null>(null);
  useEffect(() => {
    if (!id || version === null) { setSaved(null); return; }
    let live = true;
    strategyApi.list().then(({ strategies }) => {
      const at = strategies.find(s => s.strategy_id === id)?.versions.find(v => v.version === version)?.saved_at;
      if (!live || !at) return;
      // The day in JST, as the months of the data are.
      const day = new Date(at).toLocaleDateString("sv-SE", { timeZone: "Asia/Tokyo" });
      setSaved({ day, label: t("isearch.savedLabel", { id, version, day }) });
    }).catch(() => undefined);
    return () => { live = false; };
  }, [id, version]);
  return saved;
}

/** The sample's own points in the months held, as まず読む's last row reads them: how many came out above 0. */
function heldAll(result: InstrumentsSearchAnswer, by: string): string | undefined {
  const tally = result.hold?.sample?.[by.startsWith("return_per_day") ? "return_per_day_difference" : "mean_return_difference"];
  return tally?.with_both ? t("isearch.heldAll", { positive: tally.positive_hold ?? "—", both: tally.with_both }) : undefined;
}
