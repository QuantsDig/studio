import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { withoutComments } from "./scriptText";
import { keyOf, plural, t, t as say, useLang } from "./i18n";
import { useSynthetic } from "./showcase";
import { tn } from "./i18n/nodes";
import { usePublicDemo } from "./publicDemo";
import { dateTime, localeOf, num } from "./i18n/fmt";
import { ApiError, strategyApi, type ChartDrawn, type ChartStatement, type InstrumentCase, type InstrumentCharts, type InstrumentMatch, type InstrumentOverview, type InstrumentTrace as Trace, type Parameter, type ParamValue, type PreviewContext, type StrategyDefinition } from "./api";
import { monthsBefore, RANGES, useChartWindow } from "./chartWindow";
import type { MenuSection } from "./ChartMenu";
import { SNIPPETS, type SnippetId } from "./scriptSnippets";
import { conditionBands, conditionLane, conditionMarks, conditionStates, drawsBand, isCondition } from "./chartConditions";
import { TimeChart, type ChartLane, type ChartMark, type LaneCell, type TradeBand } from "./StrategyChart";
import { ESides } from "./ESides";
import { GradePanel } from "./GradePanel";
import { instrumentCode, number, qualificationLabel } from "./strategyLabels";
import type { Period, PeriodControl } from "./period";

/** The bars on each side of a swing high or low that the 表示 menu offers. */
const SWING_CHOICES = [3, 5, 10, 20] as const;

const SEARCH_MS = 200;
/**
 * The waits before the 確認 asks, after the pause of the analysis (a script edit is asked for its analysis after 250ms of quiet, and every
 * request below waits for that answer, so they need none of their own for an edit; a newer edit aborts them, and an answer of an aborted
 * request is dropped). They were 400 (earliest), 400 (trace), 200 (charts) and 400 (overview), one after the other, and the charts after the
 * trace's answer: 1.5s from the Tab of a completion to the chart.
 */
const OVERVIEW_MS = 150;
const SLIPPAGE_BPS = 10;
/** The heights (px) of the charts under the price chart: low by default (user 2026-11-09: volume, signal and MACD can be narrower; wider if it can be widened), tall when the reader widens one. A `chart(…, pane=1)` of the script is a lower chart too (`chart0`, `chart1`, …, by its place among the script's statements). */
const LOW_HEIGHTS = { volume: 72, signal: 96, chart: 104 } as const;
const TALL_HEIGHTS = { volume: 150, signal: 160, chart: 190 } as const;
type LowerChart = "volume" | "signal" | `chart${number}`;
const heightClass = (chart: LowerChart) => chart.startsWith("chart") ? "chart" : chart as "volume" | "signal";

/** Runs of consecutive days (by index) where `on` is true, as `{from, to}` day pairs. */
export function spans(days: string[], on: (i: number) => boolean): { from: string; to: string; label: string }[] {
  const out: { from: string; to: string; label: string }[] = [];
  let start = -1;
  for (let i = 0; i <= days.length; i++) {
    const hit = i < days.length && on(i);
    if (hit && start < 0) start = i;
    if (!hit && start >= 0) { out.push({ from: days[start], to: days[i - 1], label: t("trace.cond.true", { from: days[start], to: days[i - 1] }) }); start = -1; }
  }
  return out;
}

/** The days a trade holds the instrument: from its buy to the sale of the rest, or to the last day. */
export function holding(trade: Trace["trades"][number], lastDay: string): { from: string; to: string } {
  const last = trade.sells.at(-1);
  return { from: trade.buy_date, to: last?.all ? last.date : lastDay };
}

/** Where a trade's result changes shade: the move from the buy price to the sale price, 5%, 10% and 20% (仮の区切り). */
export const SHADE_STEPS = [0.05, 0.1, 0.2] as const;

/** A move as the screen writes it (to 0.1%), so the shade agrees with the figure beside the band. */
const rounded = (change: number) => Math.round(change * 1000) / 1000;

/** The class of a band's shade: win or loss by the sign, darker (1 to 4) for a bigger move; an even trade is grey. */
export function shadeClass(change: number): string {
  const move = rounded(change);
  if (move === 0) return "strategy-trade-even";
  const level = SHADE_STEPS.filter(step => Math.abs(move) >= step).length + 1;
  return `${move > 0 ? "strategy-trade-win" : "strategy-trade-loss"}-${level}`;
}

const signedPercent = (change: number) => { const move = rounded(change); return `${move > 0 ? "+" : ""}${(move * 100).toFixed(1)}%`; };

/**
 * Each trade as bands for the price chart: one per sale (a half sale and the rest are two bands on the
 * same buy price), and one while the trade is still held: it runs to the last day of the period and is valued at the last close known. The prices are on the
 * adjusted axis (the day's adjusted close over its close, so a split between the buy and the sale does not
 * show as a move); a price that cannot be put on the axis leaves its band out, and nothing stands in for it.
 * Slippage is in the prices; fees and tax are not.
 */
export function tradeBands(trace: Trace): TradeBand[] {
  const { date, close, adj_close: adjClose } = trace.days;
  const at = new Map(date.map((day, i) => [day, i]));
  const adjusted = (day: string, price: number | null): number | null => {
    const i = at.get(day);
    if (i === undefined || price === null) return null;
    const [c, a] = [close[i], adjClose[i]];
    return c && a ? (price * a) / c : null;
  };
  const days = (from: string, to: string) => {
    const [a, b] = [at.get(from), at.get(to)];
    return a === undefined || b === undefined ? "" : say("trace.band.days", { n: b - a });
  };
  let lastKnown = adjClose.length - 1;
  while (lastKnown >= 0 && adjClose[lastKnown] === null) lastKnown--;
  return trace.trades.flatMap((t, trade): TradeBand[] => {
    const buy = adjusted(t.buy_date, t.buy_price);
    if (buy === null) return [];
    const bands: TradeBand[] = [];
    const add = (to: string, sell: number | null, text: string, label: string, open: boolean, valuedOn = to) => {
      if (sell === null) return;
      const change = sell / buy - 1;
      bands.push({
        trade, from: t.buy_date, to, buy, sell, className: shadeClass(change), open: open || undefined, row: bands.length,
        text: `${text}${signedPercent(change)}${open ? "" : ` ${days(t.buy_date, to)}`}`.trim(),
        label: say("trace.band.label", { label, from: t.buy_date, to, buy: number(buy), word: open ? (valuedOn === to ? say("trace.band.lastClose") : say("trace.band.dayClose", { day: valuedOn })) : say("det.band.sellPrice"), sell: number(sell), change: signedPercent(change) }),
      });
    };
    for (const s of t.sells) add(s.date, adjusted(s.date, s.price), s.all ? "" : say("det.band.partialPrefix"), s.all ? say("det.band.sell") : say("det.band.partialSell"), false);
    if (!t.sells.some(s => s.all) && lastKnown >= 0) add(trace.period.to, adjClose[lastKnown], say("det.band.openPrefix"), say("det.band.open"), true, date[lastKnown]);
    return bands;
  });
}

/** The candidate's line: the current name, with the older ones after it. */
export function candidateLabel(m: InstrumentMatch): string {
  const former = m.former_names.length ? t("trace.former", { names: m.former_names.join(t("trace.nameSep")) }) : "";
  return `${instrumentCode(m.instrument_id)} ${m.name ?? ""}${former}`.trim();
}

/** A share as a percentage, an E as a multiple. */
const percent = (v: number | null | undefined) => v === null || v === undefined ? "—" : `${(v * 100).toFixed(1)}%`;
const times = (v: number | null | undefined) => v === null || v === undefined ? "—" : v.toFixed(2);
const span = (from: number | null, to: number | null) => from === null ? t("trace.span.under", { n: to! }) : to === null ? t("trace.span.over", { n: from }) : t("trace.span.range", { from, to });
/** A multiple as the change it is, in % (to 1 decimal under 10%, whole above). */
const pct = (v: number) => { const p = (v - 1) * 100, a = Math.abs(p); return `${p > 0 ? "+" : p < 0 ? "−" : "±"}${a < 10 ? a.toFixed(1).replace(/\.0$/, "") : a.toFixed(0)}%`; };
const spanPct = (from: number | null, to: number | null) => from === null ? t("trace.span.under", { n: pct(to!) }) : to === null ? t("trace.span.over", { n: pct(from) }) : t("trace.span.range", { from: pct(from), to: pct(to) });
/**
 * The label under a bar: its lower end in %, on every bar (2026-11-28, the user: 抜けがあると低い側が高いみたいに見える、入れるなら全部),
 * written upright at the bar's left edge so 30 bars fit a phone's width; the ends say what they hold.
 */
const barLabel = (from: number | null, to: number | null) =>
  from === null ? `<${pct(to!)}` : to === null ? `≥${pct(from)}` : pct(from);
/** The tooltip of a bar of the spread. */
/**
 * Which bars' counts are written over them. A count is written whole on one line (a number never breaks into two lines), centred over its bar
 * (`barWidth` px, `gap` px between): the tallest bars first, and one that would reach a count already written is left out (it stays in the
 * bar's title), so no two touch. `digit` is the width of one digit.
 */
export function countsShown(counts: number[], barWidth: number, digit: number, gap = 2): Set<number> {
  const taken: [number, number][] = [];
  const shown = new Set<number>();
  const order = counts.map((count, at) => ({ count, at })).filter(c => c.count > 0).sort((a, b) => b.count - a.count || a.at - b.at);
  for (const { count, at } of order) {
    const middle = at * (barWidth + gap) + barWidth / 2;
    const half = String(count).length * digit / 2;
    const [from, to] = [middle - half, middle + half];
    if (taken.every(([f, t]) => to + 2 <= f || from >= t + 2)) { taken.push([from, to]); shown.add(at); }
  }
  return shown;
}

const binTitle = (b: { from: number | null; to: number | null; count: number }) => {
  const p = { span: span(b.from, b.to), pct: spanPct(b.from, b.to), n: num(b.count) };
  return plural(b.count, { one: t("trace.ov.bin.one", p), other: t("trace.ov.bin.other", p) });
};
/** Where prev, next and random go: the instruments with an Entry in the period, and their share of the population. */
const stepsNote = (n: number, pop: number) => {
  const p = { n: num(n), pop: num(pop), pct: percent(pop ? n / pop : null) };
  return plural(n, { one: t("trace.steps.one", p), other: t("trace.steps.other", p) });
};

function messageOf(error: unknown): string {
  return error instanceof ApiError || error instanceof Error ? error.message : String(error);
}

type OverviewStats = { above_1: number | null; distribution: { median?: number; mean?: number; p05?: number; p95?: number } };
type Gap = [number, number] | null;

/** This value minus each rival's, rounded as shown as the table shows it; null when any is unknown. */
function gap(own: number | null | undefined, rivals: (number | null | undefined)[], digits = 2): Gap {
  if (own === null || own === undefined || !rivals.length) return null;
  const scale = 10 ** digits;
  const gaps: number[] = [];
  for (const rival of rivals) {
    if (rival === null || rival === undefined) return null;
    gaps.push(Math.round((own - rival) * scale) / scale);
  }
  return [Math.min(...gaps), Math.max(...gaps)];
}

function gapText(value: Gap, digits = 2, unit = ""): string {
  if (!value) return "—";
  const signed = (v: number) => `${v > 0 ? "+" : ""}${(v === 0 ? 0 : v).toFixed(digits)}${unit}`;
  return value[0] === value[1] ? signed(value[0]) : `${signed(value[0])}〜${signed(value[1])}`;
}

/** A row of what this expression gains over the rivals, under the columns of the comparison table. */
function GapRow({ label, own, rivals }: { label: string; own: OverviewStats; rivals: OverviewStats[] }) {
  const of = (key: "median" | "mean" | "p05" | "p95") => gapText(gap(own.distribution[key], rivals.map(r => r.distribution[key])));
  const share = (v: number | null) => v === null ? null : v * 100;
  return <tr className="strategy-overview-gap">
    <th scope="row">{label}</th>
    <td>{gapText(gap(share(own.above_1), rivals.map(r => share(r.above_1)), 1), 1, "pt")}</td>
    <td>{of("median")}</td><td>{of("mean")}</td><td>{of("p05")}</td><td>{of("p95")}</td>
  </tr>;
}

/** The instruments at both ends of the multiplier, to choose one from (opened beside the instrument box). */
function Picks({ overview, nameOf, onPick }: { overview: InstrumentOverview; nameOf: (id: string) => string; onPick: (id: string) => void }) {
  const list = (title: string, cases: InstrumentCase[]) => <div>
    <h4>{title}</h4>
    <ol className="strategy-overview-list" aria-label={title}>
      {cases.map(c => <li key={c.instrument_id}><button type="button" className="link" onClick={() => onPick(c.instrument_id)}>{nameOf(c.instrument_id)}</button> <span className="muted">{t("trace.pick.line", { e: times(c.e), trades: plural(c.trades, { one: t("trace.trades.one", { n: num(c.trades) }), other: t("trace.trades.other", { n: num(c.trades) }) }) })}</span></li>)}
    </ol>
  </div>;
  return <div className="strategy-overview-cases">{list(t("trace.pick.low"), overview.worst)}{list(t("trace.pick.high"), overview.best)}</div>;
}

/**
 * Every instrument followed alone: how E spreads, and the instruments at both ends, which
 * open below when chosen. The spans up to 1 lose money: drawn in the orange of a lost trade (the
 * blue of a won one above), as the trade bands are, and told by the axis, not by colour alone.
 */
/** Drawn again only when what it shows changes: the table stays on the screen as the previous result while the script is checked, and each answer in between draws the screen again. */
const Overview = memo(function Overview({ overview, nameOf, onPick, gradeWanted, gradeLoading, onGrade }: {
  overview: InstrumentOverview; nameOf: (id: string) => string; onPick: (id: string) => void;
  gradeWanted: boolean; gradeLoading: boolean; onGrade: () => void;
}) {
  useLang();
  // The bars are not a picture (no mark of the data's watermark lies on them), so the word is written beside them.
  const synthetic = useSynthetic();
  const bins = overview.e.histogram;
  const most = Math.max(1, ...bins.map(b => b.count));
  const compare = overview.compare;
  // The counts over the bars, thinned where they would touch (the bars are as wide as the column, and 4,000 instruments make 3 and 4 digits).
  const barsBox = useRef<HTMLOListElement>(null);
  const [room, setRoom] = useState<{ bar: number; digit: number }>();
  const counts = bins.map(b => b.count);
  useLayoutEffect(() => {
    const box = barsBox.current;
    if (!box) return;
    const measure = () => {
      const probe = box.querySelector<HTMLElement>(".strategy-overview-count");
      const size = probe ? parseFloat(getComputedStyle(probe).fontSize) || 11.2 : 11.2;
      // Tabular digits are about 0.62em wide.
      setRoom({ bar: (box.clientWidth - 2 * (bins.length - 1)) / bins.length, digit: size * 0.62 });
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const watch = new ResizeObserver(measure);
    watch.observe(box);
    return () => watch.disconnect();
  }, [bins.length]);
  const written = useMemo(() => room && room.bar > 0 ? countsShown(counts, room.bar, room.digit) : undefined, [counts.join(","), room?.bar, room?.digit]);
  return <div className="strategy-overview">
    <p className="strategy-overview-stats">
      <span>{t("trace.ov.above")} <strong>{percent(overview.e.above_1)}</strong></span>
      <span>{t("trace.ov.median")} <strong>{times(overview.e.distribution.median)}</strong></span>
      <span>{t("trace.ov.mean")} <strong>{times(overview.e.distribution.mean)}</strong></span>
      <span>{t("trace.ov.p05")} <strong>{times(overview.e.distribution.p05)}</strong></span>
      <span>{t("trace.ov.p95")} <strong>{times(overview.e.distribution.p95)}</strong></span>
      <span>{tn("trace.ov.traded", { n: <strong>{overview.instruments.traded}</strong>, never: overview.instruments.never_entered })}</span>
      <span>{tn("trace.ov.trades", { n: <strong>{overview.trades.total}</strong> })}</span>
    </p>
    {compare && <><p className="strategy-scroll-hint muted">{t("trace.ov.scrollHint")}</p>
    <div className="strategy-overview-compare asset-scroll">
      <table className="strategy-table">
        <caption className="muted">{t("trace.ov.compare")}</caption>
        <thead><tr><th>{t("trace.ov.against")}</th><th>{t("trace.ov.above")}</th><th>{t("trace.ov.colMedian")}</th><th>{t("trace.ov.mean")}</th><th>{t("trace.ov.p05")}</th><th>{t("trace.ov.p95")}</th></tr></thead>
        <tbody>
          <tr><th scope="row">{t("trace.ov.rowOwn")}</th><td>{percent(overview.e.above_1)}</td><td>{times(overview.e.distribution.median)}</td><td>{times(overview.e.distribution.mean)}</td><td>{times(overview.e.distribution.p05)}</td><td>{times(overview.e.distribution.p95)}</td></tr>
          <tr><th scope="row">{t("trace.ov.rowHold")}</th><td>{percent(compare.hold.above_1)}</td><td>{times(compare.hold.distribution.median)}</td><td>{times(compare.hold.distribution.mean)}</td><td>{times(compare.hold.distribution.p05)}</td><td>{times(compare.hold.distribution.p95)}</td></tr>
          <GapRow label={t("trace.ov.gapHold")} own={overview.e} rivals={[compare.hold]} />
        </tbody>
      </table>
    </div></>}
    {overview.grade
      ? <GradePanel grade={overview.grade} nameOf={nameOf} onPick={onPick} />
      : <p><button type="button" className="secondary" disabled={gradeWanted || gradeLoading} onClick={onGrade}>{gradeWanted || gradeLoading ? t("trace.ov.gradeBusy") : t("trace.ov.gradeGo")}</button></p>}
    <p className="muted strategy-overview-axis">{synthetic && <span className="synthetic-tag">{t("setup.demo.label")}</span>}{t("trace.ov.axis")}</p>
    <ol ref={barsBox} className="strategy-overview-bars" aria-label={t("trace.ov.barsAria")} style={{ gridTemplateColumns: `repeat(${bins.length}, minmax(0, 1fr))` }}>
      {bins.map((b, i) => <li key={`${b.from}-${b.to}`} className={b.to !== null && b.to <= 1 ? "strategy-overview-lose" : undefined} title={binTitle(b)}>
        <span className="strategy-overview-count">{b.count > 0 && (!written || written.has(i)) ? b.count : ""}</span>
        <i style={{ height: `calc(${b.count / most} * var(--overview-bar))` }} />
        <span className="strategy-overview-label">{barLabel(b.from, b.to)}</span>
      </li>)}
    </ol>
    {overview.e.gains && <ESides sides={overview.e} />}
  </div>;
});

const PART_STATE = { t: keyOf("det.cond.met"), f: keyOf("det.cond.notMet"), u: keyOf("trace.state.unknown") } as const;

/** The terms of the Condition (`condition`) and of the Exit (`exit`) that said `state` on the day at `at` (empty without `parts`). */
export function termsWhere(trace: Trace, role: "condition" | "exit", at: number, state: "t" | "f" | "u", comments?: Comments): string[] {
  return (trace.parts?.[role] ?? []).filter(p => p.days[at] === state).map(p => {
    const note = p.name ? comments?.get(p.name) : undefined;
    // The comment first (the name is the key behind it), in one line.
    return note ? `${shortened(note, 30)}（${p.name}）` : p.name ?? p.text;
  });
}

/** The `@comment` of each variable by its name (the screen tells the terms of a condition by these names). */
export type Comments = ReadonlyMap<string, string>;
/** The variables that have a `@comment`, by name. */
export const commentsOf = (variables: { name: string; comment?: string | null }[] | undefined): Comments =>
  new Map((variables ?? []).flatMap(v => v.comment ? [[v.name, v.comment] as [string, string]] : []));

/** A term's text for a label: the whole expression, cut when it is long (the full text stays in the cell's tooltip). */
const shortened = (text: string, max = 40) => text.length > max ? `${text.slice(0, max - 1)}…` : text;

/**
 * The lanes of the terms of the Condition and the Exit, along the days: a cell per run of days with one answer. The
 * Condition's terms show when there are two or more (one term is the Condition, already a band under the price); the
 * Exit's show when the Exit has terms to tell apart.
 */
export function partLanes(trace: Trace, comments?: Comments): ChartLane[] {
  const parts = trace.parts;
  if (!parts) return [];
  const { date } = trace.days;
  // A lane of the days' letters (`t`, `f`, `u`; anything else is no cell, a day not decided).
  const cellsOf = (text: string, letters: string): LaneCell[] => {
    const cells: LaneCell[] = [];
    for (let i = 0; i < date.length; i++) {
      const state = letters[i];
      if (state !== "t" && state !== "f" && state !== "u") continue;
      let end = i;
      while (end + 1 < date.length && letters[end + 1] === state) end++;
      const span = end === i ? date[i] : t("trace.span.range", { from: date[i], to: date[end] });
      cells.push({ from: date[i], to: date[end], state, label: t("trace.cell", { text, state: t(PART_STATE[state]), span }) });
      i = end;
    }
    return cells;
  };
  // 買い成立: every condition true and the Signal at or over the threshold, on the days in the universe
  // (the Entry that buys at the next open). A known false decides it; otherwise an unknown part leaves it unknown.
  const buy = trace.threshold === null ? undefined : date.map((_, i) => {
    if (!trace.days.qualified[i]) return "-";
    const signal = trace.days.signal[i];
    const known = [trace.days.condition[i], signal === null ? null : signal >= trace.threshold!];
    return known.includes(false) ? "f" : known.includes(null) ? "u" : "t";
  }).join("");
  // 売り成立: any term of the Exit true (the Exit holds), on the days it was decided.
  const sell = parts.exit.length ? date.map((_, i) => {
    const said = parts.exit.map(p => p.days[i]).filter(s => s !== "-");
    return !said.length ? "-" : said.includes("t") ? "t" : said.includes("u") ? "u" : "f";
  }).join("") : undefined;
  const lane = (role: "condition" | "exit", p: { text: string; days: string; name?: string | null }): ChartLane => {
    const note = p.name ? comments?.get(p.name) : undefined;
    // One line, the comment first when the variable has one (its name goes to the tooltip), else the name, else the expression cut.
    return { label: `${t(role === "condition" ? keyOf("trace.part.cond") : keyOf("trace.part.exit"))} ${note ? shortened(note, 30) : p.name ?? shortened(p.text, 36)}`, kind: role, cells: cellsOf(p.text, p.days), ...(note ? { note: `${p.name}: ${note}` } : {}) };
  };
  return [
    ...(parts.condition.length > 1 ? parts.condition.map(p => lane("condition", p)) : []),
    ...(buy && parts.condition.length > 1 ? [{ label: t("trace.lane.buy"), kind: "buy" as const, cells: cellsOf(t("trace.lane.buyName"), buy) }] : []),
    ...parts.exit.map(p => lane("exit", p)),
    ...(sell && parts.exit.length > 1 ? [{ label: t("trace.lane.sell"), kind: "sell" as const, cells: cellsOf(t("trace.lane.sellName"), sell) }] : []),
  ];
}

/** What each term said on a day, in one line (the chart of lanes' readout): `条件 … ○ / … ×` and `売り … ○`. */
export function partsReadout(trace: Trace, day: string, comments?: Comments): string {
  const at = trace.days.date.indexOf(day);
  const parts = trace.parts;
  if (!parts || at < 0) return "";
  const mark = (s: string) => s === "t" ? "○" : s === "f" ? "×" : s === "u" ? "？" : "";
  const line = (prefix: string, terms: { text: string; days: string; name?: string | null }[]) => terms
    .map(p => ({ text: (p.name ? comments?.get(p.name) : undefined) ?? p.name ?? p.text, mark: mark(p.days[at]) })).filter(p => p.mark)
    .map(p => `${prefix} ${shortened(p.text, 28)} ${p.mark}`).join(" / ");
  return [line(t("trace.part.cond"), parts.condition.length > 1 ? parts.condition : []), line(t("trace.part.exit"), parts.exit)].filter(Boolean).join(" ｜ ");
}

/**
 * The days the Signal reached the threshold and were not bought: a buy already has its own mark, and a day
 * inside a holding has none (the trade band already shows the position). Told by the mark's shape: the
 * Condition did not hold (cross), or neither (filled square: the Exit held that day, or the next open is not there).
 */
export function signalMarks(trace: Trace, hasSignal: boolean, comments?: Comments): ChartMark[] {
  const { date, signal, condition, qualified } = trace.days;
  if (trace.threshold === null) return [];
  const bought = new Set(trace.trades.map(t => date[date.indexOf(t.buy_date) - 1]));
  const lastDay = date.at(-1) ?? trace.period.to;
  const spansHeld = trace.trades.map(t => {
    const last = t.sells.find(s => s.all)?.date;
    return { from: t.buy_date, before: last ?? `${lastDay}~` };
  });
  return date.flatMap((day, i): ChartMark[] => {
    const value = signal[i];
    if (value === null || value < trace.threshold! || !qualified[i] || bought.has(day)) return [];
    const text = say("trace.mark.score", { score: number(value), day });
    if (spansHeld.some(h => day >= h.from && day < h.before)) return [];
    if (condition[i] !== true) {
      // With the terms of the Condition: which ones did not hold (or were unknown).
      const failed = termsWhere(trace, "condition", i, "f", comments);
      const unknown = termsWhere(trace, "condition", i, "u", comments);
      const why = [...failed.map(term => say("trace.mark.failed", { term })), ...unknown.map(term => say("trace.mark.unknown", { term }))].join(say("trace.listSep"));
      return hasSignal ? [{ day, label: why ? say("trace.mark.filteredWhy", { text, why }) : say("trace.mark.filtered", { text }), kind: "signal-filtered" }] : [];
    }
    return [{ day, label: say("trace.mark.skipped", { text }), kind: "signal-skipped" }];
  });
}

/**
 * The mark of the day a trade filled on `fill` was decided: the session before it (the decision reads that day's
 * close; the fill is the next open). A sale whose next open was missing is carried to a later open, and then the day
 * it was decided is not the session before the fill: such a sale is marked only when `opens` (the opens by day) has
 * the session before it (it would have filled there otherwise, so the decision was that day). A buy is never carried
 * (no open the next day: not bought), so it passes no `opens`. Nothing when the fill is the trace's first day.
 */
export function judgedDays(date: string[], fill: string, kind: "entry" | "exit", text: string, onSelect: () => void, opens?: (number | null)[]): ChartMark[] {
  const at = date.indexOf(fill);
  if (at <= 0 || (opens && opens[at - 1] === null)) return [];
  return [{ day: date[at - 1], label: t("trace.mark.judged", { text, day: date[at - 1], fill }), kind, onSelect }];
}

/** A band's lines look alike; the other lines come in four kinds, told by the dashes as well as the colour. */
const levelClass = (band: Trace["levels"][number]["band"], k: number) => band === "middle" ? "strategy-line-band-middle" : band ? "strategy-line-band" : `strategy-line-level-${k % 4}`;

/**
 * The Entry and Exit of the definition run on one instrument alone: its price with the buys
 * and sells (a mark shows its position up close), the days the Condition holds and the days
 * held as bands, its volume, and the Signal against the threshold.
 * The instrument is picked by code or name, or stepped through the list.
 */
export type TraceShape = { condition: boolean; signal: boolean; exitSignal: boolean; selection: boolean };

/** The volume's moving averages drawn under the bars (days; the legend names them). */
const VOLUME_AVERAGES = [
  { days: 5, label: keyOf("trace.vol.ma5"), className: "strategy-line-volume-ma-short" },
  { days: 25, label: keyOf("trace.vol.ma25"), className: "strategy-line-volume-ma-long" },
] as const;

/**
 * The mean of each day and the `length - 1` before it. A day is unknown while the window has an unknown value or fewer than
 * `length` days (the line starts after them), and a mean of 0 is unknown too (the volume axis is logarithmic): nothing is made up.
 */
export function movingAverage(days: string[], values: (number | null)[], length: number): { day: string; value: number | null }[] {
  return days.map((day, i) => {
    if (i < length - 1) return { day, value: null };
    let sum = 0;
    for (let k = i - length + 1; k <= i; k++) {
      const v = values[k];
      if (v === null || v === undefined) return { day, value: null };
      sum += v;
    }
    return { day, value: sum > 0 ? sum / length : null };
  });
}

/**
 * Says why an instrument was in the population on no day. When every day had the same reason
 * the note says it ("ずっと"): an instrument the Strategy does not select (`universe(code_in(…))`,
 * the market segment, the sector or the size class) is out for that, and not for the kind of
 * instrument it is. When the reason changed from day to day, the note lists the reasons with
 * their days. Without the counts (an older answer) the note is the general one.
 */
export function outsideNote(counts: Record<string, number> | undefined): string {
  const general = t("trace.outside.general");
  const reasons = Object.entries(counts ?? {}).sort((x, y) => y[1] - x[1]);
  if (reasons.length === 0) return general;
  if (reasons.length > 1) {
    const list = reasons.map(([code, days]) => t("trace.outside.reasonDays", { reason: qualificationLabel(code), days: num(days) })).join(t("trace.outside.sep"));
    return t("trace.outside.mixed", { list });
  }
  switch (reasons[0][0]) {
    case "MARKET_NOT_SELECTED":
      return t("trace.outside.notSelected");
    case "PRICE_OUTSIDE_BAND":
      return t("trace.outside.band");
    default:
      return general;
  }
}

/** When each answer arrived and what it was asked for, so a result kept on the screen can say it is not the latest. */
const stamps = new WeakMap<object, { at: number; asked: string }>();
const stamp = (result: object, asked: string) => { stamps.set(result, { at: Date.now(), asked }); };
const stampTexts = new WeakMap<object, { lang: string; text: string }>();
const stampTime = (result: object) => {
  const at = stamps.get(result)?.at;
  if (at === undefined) return "";
  // Written once for each language: the screen draws again at each answer, and the time of an answer does not change.
  const lang = localeOf(), kept = stampTexts.get(result);
  if (kept?.lang === lang) return kept.text;
  const text = dateTime(at, { hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23", timeZoneName: "short" });
  stampTexts.set(result, { lang, text });
  return text;
};

function InstrumentTraceBody({ definition, shape, charts, chartStatements, parameters, runValues, blocked, asking, context, onSummary, comments, onSnippet, snippetNote, period: { period, setPeriod }, other, onEffective }: {
  definition: StrategyDefinition;
  /** Which parts the script has (the analysis tells): a Condition, a buy score, an exit signal, a selection. */
  shape: TraceShape;
  /** How many `chart(…)` statements the script has (the analysis tells): none asks for nothing. */
  charts?: number;
  /** The `chart(…)` statements as the analysis reads them: which lines are hindsight functions (read the days after each day; drawn apart and named so). */
  chartStatements?: ChartStatement[];
  /** Writes a snippet of chart lines into the script (the edit screen only; without it no snippet is offered). */
  onSnippet?: (id: SnippetId) => void;
  /** What the last snippet did, in words (renamed variables). */
  snippetNote?: string;
  parameters: Parameter[];
  /**
   * The parameter values of the 試算's conditions (the screen keeps them): the instruments are evaluated with the same values the 試算 uses.
   * `undefined`: no conditions beside this (the declared values); `null`: the conditions hold a value that cannot be read (the last readable values stay).
   */
  runValues?: Record<string, ParamValue> | null;
  /** Why the definition cannot run now (in Japanese), if it cannot. */
  blocked?: string;
  /** `blocked` is only that the analysis of the script is awaited: the steps' note stays (the "when the script is settled" line is not shown). */
  asking?: boolean;
  /** Told one line about the evaluation of every instrument when it changes (shown beside the section's title when it is folded). */
  onSummary?: (summary: string | undefined) => void;
  context: PreviewContext | undefined;
  /** The 確認's own period, held by the screen (empty: from the first day the definition can start, to the last day with bars). */
  period: PeriodControl;
  /** The 試算's period, when it is set: told when it differs, with a button to take it. */
  other?: Period;
  /** Told the period the instruments are evaluated for (so the 試算 can tell when it differs). */
  onEffective?: (period: Period) => void;
  /** The `@comment` of the script's variables by name: shown beside the terms that are told by a variable's name. */
  comments?: Comments;
}) {
  const all = useMemo(() => [...(context?.instruments ?? [])].sort((a, b) => (a.code ?? a.instrument_id).localeCompare(b.code ?? b.instrument_id)), [context]);
  // The instrument shown first: an ordinary stock still listed (an ETF or a REIT is never in the universe, so
  // it would show no Signal and no trade). 前・次・ランダム step through the instruments with a buy instead
  // (below); search still finds any instrument.
  const list = useMemo(() => all.filter(i => i.stock !== false && i.listed_at_last !== false), [all]);
  const [picked, setPicked] = useState<string>();
  const [picksOpen, setPicksOpen] = useState(false);
  const instrumentId = picked ?? context?.default_instrument ?? list[0]?.instrument_id;
  const [text, setText] = useState("");
  const [candidates, setCandidates] = useState<InstrumentMatch[]>([]);
  const [latestTrace, setTrace] = useState<Trace>();
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(false);
  const cache = useRef(new Map<string, Trace>());

  const lang = useLang();
  const to = period.to || context?.last || undefined;
  const declared = useMemo(() => Object.fromEntries(parameters.map(p => [p.name, p.default as ParamValue])), [parameters]);
  // While the 試算's field holds a value that cannot be read (being retyped), the last readable values stay in use: the chart is not cleared and nothing is asked again.
  const lastValues = useRef<Record<string, ParamValue>>(undefined);
  if (runValues) lastValues.current = runValues;
  const values = runValues ?? (runValues === null ? lastValues.current ?? declared : declared);
  // The period starts where the expressions have the history they read (a rolling_max over 250
  // days cannot start on the first stored day), or later when the user picks a day.
  // The comments of the script are not part of what is evaluated: editing one does not ask again.
  const meaning = JSON.stringify({ ...definition, script: withoutComments(definition.script) });
  const definitionKey = JSON.stringify([meaning, values]);
  const [earliest, setEarliest] = useState<{ key: string; from: string | null }>();
  const chosenFrom = period.from;
  const setChosenFrom = (day: string) => setPeriod(p => ({ from: day, to: p.to }));
  useEffect(() => {
    if (blocked) return;
    const controller = new AbortController();
    const timer = setTimeout(() => {
      strategyApi.earliest({ definition, parameters: values }, controller.signal)
        .then(r => { if (!controller.signal.aborted) setEarliest({ key: definitionKey, from: r.from }); })
        .catch(() => { if (!controller.signal.aborted) setEarliest({ key: definitionKey, from: context?.first ?? null }); });
    // No wait of its own: `blocked` holds until the answer of the analysis, which was itself asked after a pause in the typing, and a newer edit aborts this one.
    }, 0);
    return () => { clearTimeout(timer); controller.abort(); };
  }, [definitionKey, blocked]);
  const earliestDay = earliest?.key === definitionKey ? earliest.from ?? undefined : undefined;
  const from = earliestDay && (!chosenFrom || chosenFrom < earliestDay) ? earliestDay : chosenFrom || earliestDay;
  // The same definition, parameters and period give the same days, so a revisited instrument is not asked again.
  // The script's `chart(…)` statements are asked for apart from the trace (below).
  const scope = JSON.stringify([meaning, values, from, to]);
  // The 確認 and the 試算 each have their own period: say so when they differ, so one is not read as the other.
  // The start shown stays as it was while the earliest day of a changed definition is asked: the day vanished from the box and the note under it for the moment of every run.
  const lastFrom = useRef<string | undefined>(undefined);
  if (from) lastFrom.current = from;
  const shownFrom = from ?? lastFrom.current;
  // The day in the box is the previous one while the earliest day of the changed definition is asked (nothing is asked, drawn or shared with it: only `from` is used): say so.
  const askingFrom = !from && Boolean(shownFrom);
  const differs = Boolean(other?.from && other.to && shownFrom && to && (other.from !== shownFrom || other.to !== to));
  useEffect(() => { if (from && to) onEffective?.({ from, to }); }, [from, to]);

  useEffect(() => { cache.current.clear(); }, [scope]);

  useEffect(() => {
    // While the script cannot be checked (being typed, or with a mistake) the result shown stays, marked as the previous one: the page does not shrink.
    if (blocked) { setLoading(false); return; }
    if (!instrumentId || !to) { setTrace(undefined); setLoading(false); return; }
    if (!from) { setLoading(true); return; }
    const key = `${scope}|${instrumentId}`;
    const hit = cache.current.get(key);
    if (hit) { setTrace(hit); setError(""); setLoading(false); return; }
    const controller = new AbortController();
    setLoading(true);
    setError("");
    // No wait: an edit of the script is asked after the pause of its analysis (`blocked` holds until then), and an edit of the
    // period or a number is aborted by the next one, whose answer is the only one kept.
    const timer = setTimeout(() => {
      strategyApi.trace({ definition, parameters: values, from, to, instrument_id: instrumentId, slippage_bps: SLIPPAGE_BPS, parts: true }, controller.signal)
        .then(result => { cache.current.set(key, result); stamp(result, key); if (controller.signal.aborted) return; setTrace(result); setLoading(false); })
        .catch(e => { if (controller.signal.aborted) return; setError(messageOf(e)); setLoading(false); });
    }, 0);
    return () => { clearTimeout(timer); controller.abort(); };
  }, [scope, instrumentId, blocked]);

  // The `chart(…)` statements of the script are drawn from the instrument's own prices, so they are
  // asked for beside the trace instead of evaluating the Strategy again; a script, period and
  // instrument seen before are not asked again. A script without a statement asks for nothing.
  const [latestDrawn, setDrawn] = useState<InstrumentCharts>();
  const [chartsLoading, setChartsLoading] = useState(false);
  const [chartsError, setChartsError] = useState("");
  const chartsCache = useRef(new Map<string, InstrumentCharts>());
  // Asked beside the trace (the period and the instrument are known before its answer), not after it: it was one more round after the trace.
  const chartsAsk = charts && instrumentId && from && to && !blocked ? { instrument_id: instrumentId, from, to } : undefined;
  // The same string as the trace's (`scope|instrument`): the two answers are of one input when their keys are equal.
  const chartsKey = chartsAsk && `${scope}|${chartsAsk.instrument_id}`;
  useEffect(() => {
    if (!chartsAsk || !chartsKey) { if (!blocked) setDrawn(undefined); setChartsLoading(false); setChartsError(""); return; }
    const hit = chartsCache.current.get(chartsKey);
    if (hit) { setDrawn(hit); setChartsError(""); setChartsLoading(false); return; }
    const controller = new AbortController();
    setChartsLoading(true);
    setChartsError("");
    // No wait: the trace it follows was asked after the pause, and a newer edit aborts this one.
    const timer = setTimeout(() => {
      strategyApi.charts({ definition, parameters: values, ...chartsAsk }, controller.signal)
        .then(result => { chartsCache.current.set(chartsKey, result); stamp(result, chartsKey); if (controller.signal.aborted) return; setDrawn(result); setChartsLoading(false); })
        .catch(e => { if (controller.signal.aborted) return; setDrawn(undefined); setChartsError(messageOf(e)); setChartsLoading(false); });
    }, 0);
    return () => { clearTimeout(timer); controller.abort(); };
  }, [chartsKey, blocked]);

  // What is on the screen is a pair of answers to one input: the trace (days, trades) and the chart lines. The two are asked at once and answer
  // in either order, so a new answer waits for the other of its input before it replaces the pair shown (never a new trade mark over an old line).
  const [pair, setPair] = useState<{ trace?: Trace; drawn?: InstrumentCharts }>({});
  const traceFor = latestTrace && stamps.get(latestTrace)?.asked;
  const drawnFor = latestDrawn && stamps.get(latestDrawn)?.asked;
  // Lines are wanted when the script has chart statements; they are settled when they answer the trace's input, failed, or are not wanted.
  const chartsWanted = Boolean(charts);
  const drawnSettled = !chartsWanted || drawnFor === traceFor || (chartsError !== "" && !chartsLoading);
  useEffect(() => {
    // While the script cannot be checked nothing is asked, and the pair shown stays.
    if (blocked) return;
    if (!latestTrace) { setPair(p => p.trace || p.drawn ? {} : p); return; }
    // The first chart is not held back by the lines still being computed; a later one waits for them.
    if (!drawnSettled && pair.trace) return;
    const drawnNow = chartsWanted && drawnFor === traceFor ? latestDrawn : undefined;
    setPair(p => p.trace === latestTrace && p.drawn === drawnNow ? p : { trace: latestTrace, drawn: drawnNow });
  }, [latestTrace, latestDrawn, drawnSettled, chartsWanted, blocked]);
  const trace = pair.trace;
  const drawn = pair.drawn;

  useEffect(() => {
    const query = text.trim();
    if (!query) { setCandidates([]); return; }
    const controller = new AbortController();
    const timer = setTimeout(() => {
      strategyApi.searchInstruments(query, controller.signal).then(r => setCandidates(r.instruments)).catch(() => { /* candidates are a convenience */ });
    }, SEARCH_MS);
    return () => { clearTimeout(timer); controller.abort(); };
  }, [text]);

  // The overview does not draw the script's charts: they do not evaluate every instrument again.
  const overviewScope = JSON.stringify([meaning, values, from, to]);
  const [overview, setOverview] = useState<InstrumentOverview>();
  // The instruments with a buy, for the period they were asked for: 前・次・ランダム step through them, so they wait for the answer of the definition on the screen.
  const [entered, setEntered] = useState<{ scope: string; ids: string[] }>();
  // The scope (definition, period) the kept overview answers: after a failed re-run the old numbers are no longer the answer for the screen.
  const [overviewFor, setOverviewFor] = useState<string>();
  const keepOverview = (scope: string, result: InstrumentOverview) => { setOverview(result); setOverviewFor(scope); setEntered({ scope, ids: result.entered }); };
  const [overviewLoading, setOverviewLoading] = useState(false);
  const overviewTyped = useRef<string>(undefined);
  const [overviewError, setOverviewError] = useState("");
  // The grade of the Entry and the Exit costs a good part of the run again: asked for with the button, then kept for the definitions that follow.
  const [gradeWanted, setGradeWanted] = useState(false);
  // Each press of the button asks again: after a failed answer the wish is already set, so it alone would not run the overview again.
  const [gradeAsks, setGradeAsks] = useState(0);
  useEffect(() => {
    if (blocked) { setOverviewLoading(false); return; }
    if (!to) { setOverview(undefined); setOverviewLoading(false); return; }
    // The first day is not known for a moment after an edit (the earliest day is asked again): the result shown stays, marked as the previous one.
    if (!from) { setOverviewLoading(Boolean(overview)); return; }
    const controller = new AbortController();
    setOverviewLoading(true);
    setOverviewError("");
    // The pause is for what is typed at the rate of keys (a number, a date): the script's own edit already waited in its analysis (`blocked` held until
    // its answer), and a completion, a box ticked or a button pressed is settled by itself. So only a change of the numbers or the period waits.
    const typed = JSON.stringify([values, period.from, period.to, gradeWanted, gradeAsks]);
    const wait = overviewTyped.current === undefined || overviewTyped.current === typed ? 0 : OVERVIEW_MS;
    overviewTyped.current = typed;
    const timer = setTimeout(() => {
      strategyApi.overview({ definition, parameters: values, from, to, slippage_bps: SLIPPAGE_BPS, grade: gradeWanted || undefined }, controller.signal)
        .then(result => { if (controller.signal.aborted) return; stamp(result, overviewScope); keepOverview(overviewScope, result); setOverviewLoading(false); })
        .catch(e => { if (controller.signal.aborted) return; setOverviewError(messageOf(e)); setOverviewLoading(false); });
    }, wait);
    return () => { clearTimeout(timer); controller.abort(); };
  }, [overviewScope, blocked, gradeWanted, gradeAsks]);

  useEffect(() => {
    if (!onSummary) return;
    // The period comes first: the 確認 and the 試算 each have their own, and a folded section says which one it is of.
    const during = from && to ? t("trace.sum.during", { from, to }) : "";
    if (blocked) onSummary(undefined);
    else if (overviewLoading) onSummary(`${during}${t("trace.loadingAll")}`);
    else if (overviewError) onSummary(`${during}${t("trace.loadFailed")}`);
    else if (overview && overviewFor === overviewScope) {
      const p = { n: num(overview.instruments.traded), median: times(overview.e.distribution.median) };
      onSummary(`${during}${plural(overview.instruments.traded, { one: t("trace.sum.done.one", p), other: t("trace.sum.done.other", p) })}`);
    } else onSummary(undefined);
  }, [overview, overviewFor, overviewScope, overviewLoading, overviewError, blocked, lang]);

  const byCode = (i: { code: string | null; instrument_id: string }) => i.code ?? i.instrument_id;
  const stepList = useMemo(() => {
    if (entered?.scope !== overviewScope) return undefined;
    const known = new Map(all.map(i => [i.instrument_id, i]));
    return entered.ids.map(id => known.get(id) ?? { instrument_id: id, code: null, name: null })
      .sort((a, b) => byCode(a).localeCompare(byCode(b)));
  }, [entered, overviewScope, all]);
  // The instrument first shown may have no Entry in the period (it comes before the evaluation of all of them is known): once, when the
  // list of the instruments with an Entry arrives and nothing was picked yet, the first of them is shown instead, so that what is
  // seen first is a trade (a first-time user sees "no Entry" otherwise). Not again: an edit of the script does not move the screen.
  const firstShown = useRef(false);
  useEffect(() => {
    if (firstShown.current || !stepList?.length) return;
    firstShown.current = true;
    if (picked === undefined && !stepList.some(i => i.instrument_id === instrumentId)) setPicked(stepList[0].instrument_id);
  }, [stepList]);
  // From an instrument outside the list (searched for, or without a buy), 次 is the next code after it and 前 the one before.
  const step = (by: number) => {
    if (!stepList?.length) return;
    const at = stepList.findIndex(i => i.instrument_id === instrumentId);
    if (at >= 0) { setPicked(stepList[(at + by + stepList.length) % stepList.length].instrument_id); return; }
    const here = all.find(i => i.instrument_id === instrumentId);
    const key = here ? byCode(here) : instrumentId ?? "";
    const target = by > 0 ? stepList.find(i => byCode(i).localeCompare(key) > 0) ?? stepList[0]
      : [...stepList].reverse().find(i => byCode(i).localeCompare(key) < 0) ?? stepList[stepList.length - 1];
    setPicked(target.instrument_id);
  };
  const random = () => {
    if (!stepList?.length) return;
    const others = stepList.filter(i => i.instrument_id !== instrumentId);
    const pool = others.length ? others : stepList;
    setPicked(pool[Math.floor(Math.random() * pool.length)].instrument_id);
  };
  const choose = (id: string) => { setPicked(id); setText(""); setCandidates([]); };

  // One window for all the charts, so their days stay aligned when any is zoomed.
  // Another instrument starts on all its days, though its days are the same as the last one's (the zoom of the one before hid the trade just picked).
  const window = useChartWindow(trace?.days.date ?? [], trace?.instrument_id);
  const showRef = useRef(window.show);
  showRef.current = window.show;

  // The lines switched away from how they start, by expression (the same line stays switched from one instrument to the next).
  const [switchedLevels, setSwitchedLevels] = useState<ReadonlySet<string>>(new Set());
  const [showSignals, setShowSignals] = useState(true);
  // Swing highs and lows of this many bars on each side of the price chart's bars (0: not shown).
  const [swingN, setSwingN] = useState(0);
  // The volume's moving averages by length, on (default) or off.
  const [volumeAverages, setVolumeAverages] = useState<ReadonlySet<number>>(new Set(VOLUME_AVERAGES.map(a => a.days)));
  const toggleAverage = (days: number) => setVolumeAverages(on => { const next = new Set(on); if (next.has(days)) next.delete(days); else next.add(days); return next; });
  // The lower charts the reader has widened.
  const [tall, setTall] = useState<ReadonlySet<LowerChart>>(new Set());
  const heightOf = (chart: LowerChart) => tall.has(chart) ? TALL_HEIGHTS[heightClass(chart)] : LOW_HEIGHTS[heightClass(chart)];
  const heightMenu = (chart: LowerChart): MenuSection => ({ heading: t("trace.height"), items: [
    { label: t("trace.height.low"), checked: !tall.has(chart), kind: "radio", onSelect: () => setTall(t => { const next = new Set(t); next.delete(chart); return next; }) },
    { label: t("trace.height.tall"), checked: tall.has(chart), kind: "radio", onSelect: () => setTall(t => new Set(t).add(chart)) },
  ] });
  const toggleLevel = (source: string) => setSwitchedLevels(switched => {
    const next = new Set(switched);
    if (next.has(source)) next.delete(source); else next.add(source);
    return next;
  });
  const [hoverDay, setHoverDay] = useState<string>();
  const sharedHover = useMemo(() => ({ day: hoverDay, set: setHoverDay }), [hoverDay]);

  const chart = useMemo(() => {
    if (!trace) return undefined;
    const { date, adj_open: open, adj_high: high, adj_low: low, adj_close: close, adj_volume: adjVolume, signal, exit_signal: exitSignal, condition } = trace.days;
    const price = date.map((day, i) => ({ day, value: close[i] }));
    // A day without all four prices has no candle: it stays empty, nothing is filled in.
    const candles = date.flatMap((day, i) => {
      const [o, h, l, c] = [open[i], high[i], low[i], close[i]];
      return o === null || h === null || l === null || c === null ? [] : [{ day, open: o, high: h, low: l, close: c }];
    });
    const volume = date.map((day, i) => ({ day, value: adjVolume[i] }));
    const volumeLines = VOLUME_AVERAGES.map(a => ({ ...a, label: t(a.label), points: movingAverage(date, adjVolume, a.days) }));
    const lastDay = date.at(-1) ?? trace.period.to;
    const marks: ChartMark[] = trace.trades.flatMap(t => {
      const held = holding(t, lastDay);
      const onSelect = () => showRef.current(held.from, held.to);
      return [
        { day: t.buy_date, label: say(t.buy_price === null ? keyOf("trace.mark.fill") : keyOf("trace.mark.fillPrice"), { kind: say("det.buy"), day: t.buy_date, price: t.buy_price ?? "" }), kind: "buy" as const, onSelect },
        ...t.sells.map(s => ({ day: s.date, label: say(s.price === null ? keyOf("trace.mark.fill") : keyOf("trace.mark.fillPrice"), { kind: s.all ? say("det.band.sell") : say("det.band.partialSell"), day: s.date, price: s.price ?? "" }), kind: "sell" as const, onSelect })),
        // A buy or a sell is the open after the day it was decided on that day's close: the day is marked too, so the day the Entry or the Exit held is told from the day it traded.
        ...judgedDays(date, t.buy_date, "entry", say("trace.mark.entryJudged"), onSelect),
        ...t.sells.flatMap(s => {
          // The Exit's terms that held that day: why it sold (the whole Exit is true where one of them is).
          const held = termsWhere(trace, "exit", date.indexOf(s.date) - 1, "t", comments);
          const head = say(s.all ? keyOf("trace.mark.exitJudged") : keyOf("trace.mark.exitJudgedPart"));
          return judgedDays(date, s.date, "exit", held.length ? say("trace.mark.exitWhy", { head, terms: held.join(say("trace.listSep")) }) : head, onSelect, open);
        }),
      ];
    });
    const bands = shape.condition ? spans(date, i => condition[i] === true).map(b => ({ ...b, strip: true })) : [];
    const hasEntrySignal = shape.signal;
    const exitLevel = trace.exit_threshold ?? null;
    const signals = [
      ...(hasEntrySignal ? [
        { label: t("trace.series.buyScore"), className: "strategy-line-equity", points: date.map((day, i) => ({ day, value: signal[i] })) },
        ...(trace.threshold === null ? [] : [{ label: t("trace.series.buyThreshold"), className: "strategy-line-threshold", points: date.map(day => ({ day, value: trace.threshold })) }]),
      ] : []),
      ...(exitLevel === null || !exitSignal ? [] : [
        { label: t("trace.series.sellScore"), className: "strategy-line-exit-signal", points: date.map((day, i) => ({ day, value: exitSignal[i] })) },
        { label: t("trace.series.sellThreshold"), className: "strategy-line-exit-threshold", points: date.map(day => ({ day, value: exitLevel })) },
      ]),
    ];
    // The Strategy's own lines start hidden (the reader switches them on in the 表示 menu or the legend), so the chart opens on the prices.
    const levels = trace.levels.map((level, k) => ({
      // A legend tells its lines by the label, so a name two lines share gets their numbers.
      label: trace.levels.filter(l => l.name === level.name).length > 1 ? `${level.name} ${k + 1}` : level.name,
      source: level.label, startsShown: false, className: levelClass(level.band, k),
      points: date.map((day, i) => ({ day, value: level.values[i] })),
    }));
    return { price, candles, volume, volumeLines, marks, bands, trades: tradeBands(trace), signals, levels, signalled: signalMarks(trace, shape.signal, comments), lanes: partLanes(trace, comments), laneDays: date.map(day => ({ day, value: null })) };
  }, [trace, shape.condition, shape.signal, comments, lang]);
  // The script's charts on the trace's days (by date: a day the answer does not have is unknown). A line
  // not in a pane shares the price axis; each pane is a chart of its own.
  const scriptCharts = useMemo(() => {
    if (!trace || !drawn || drawn.instrument_id !== trace.instrument_id) return undefined;
    const at = new Map(drawn.days.map((day, i) => [day.slice(0, 10), i]));
    const line = (values: (number | null)[]) => trace.days.date.map(day => {
      const i = at.get(day.slice(0, 10));
      return { day, value: i === undefined ? null : values[i] };
    });
    const numbers = (values: (number | boolean | null)[]) => line(values as (number | null)[]);
    // A line the analysis reads as a hindsight function is told so in its name (the legend, the tooltips): it reads the days after each day.
    const hindsightOf = (k: number, n: number) => {
      const said = chartStatements?.[k]?.lines[n];
      return said?.hindsight && said.name === drawn.charts[k]?.lines[n]?.name ? said.hindsight : undefined;
    };
    const labelOf = (l: { label: string | null; name: string }, k = -1, n = -1) => `${l.label ?? l.name}${hindsightOf(k, n) ? t("trace.hindsight") : ""}`;
    // A line of conditions has no price to be on: its legend entry is a line with no points, and the band or the marks are drawn from `conditions`.
    const overlays = drawn.charts.flatMap((c, k) => c.pane ? [] : c.lines.map((l, n) => ({
      label: trace.levels.some(v => v.name === labelOf(l, k, n)) ? `${labelOf(l, k, n)}${t("trace.chartSuffix")}` : labelOf(l, k, n), color: chartColor(l.color), source: `chart:${k}:${n}`, startsShown: true, hindsight: Boolean(hindsightOf(k, n)),
      className: `strategy-line-chart-over-${(overlayIndex(drawn.charts, k) + n) % 6}${hindsightOf(k, n) ? " strategy-line-hindsight" : ""}`,
      points: isCondition(l) ? trace.days.date.map(day => ({ day, value: null })) : numbers(l.values),
    })));
    const conditions = drawn.charts.flatMap((c, k) => c.pane ? [] : c.lines.flatMap((l, n) => !isCondition(l) ? [] : [{
      source: `chart:${k}:${n}`, label: labelOf(l, k, n), days: trace.days.date, states: conditionStates(l, drawn.days, trace.days.date),
      color: chartColor(l.color) ?? OVERLAY_TONES[(overlayIndex(drawn.charts, k) + n) % OVERLAY_TONES.length], band: drawsBand(l), mark: l.mark ?? null,
    }]));
    const panes = drawn.charts.flatMap((c, k) => !c.pane ? [] : [{
      key: `chart${k}` as LowerChart,
      title: [...c.lines.map((l, n) => labelOf(l, k, n)), ...(c.bars ? [c.bars.label ?? c.bars.name] : [])].join(t("trace.nameSep")),
      chart: c,
      // Conditions in a pane are rows of three states (true, false, unknown); numbers are lines and bars.
      lanes: c.lines.flatMap((l, n) => !isCondition(l) ? [] : [conditionLane(trace.days.date, conditionStates(l, drawn.days, trace.days.date), labelOf(l, k, n), chartColor(l.color))]),
      series: [
        ...(c.bars ? [{ label: c.bars.label ?? c.bars.name, color: chartColor(c.bars.color), className: "strategy-line-chart-bars", points: numbers(c.bars.values), bars: true }] : []),
        ...c.lines.flatMap((l, n) => isCondition(l) ? [] : [{ label: labelOf(l, k, n), color: chartColor(l.color), className: `strategy-line-chart-pane-${n % 6}${hindsightOf(k, n) ? " strategy-line-hindsight" : ""}`, points: numbers(l.values) }]),
      ],
    }]);
    return { overlays, panes, conditions };
  }, [trace, drawn, lang]);
  const panes = scriptCharts?.panes ?? [];
  // The bands and marks of the script's conditions that are switched on (the legend and the 表示 menu switch them like a line).
  const scriptConditions = useMemo(() => {
    const on = (scriptCharts?.conditions ?? []).filter(c => !switchedLevels.has(c.source));
    return {
      bands: on.filter(c => c.band).flatMap(c => conditionBands(c.days, c.states, c.label, c.color)),
      marks: conditionMarks(on.flatMap(c => c.mark ? [{ days: c.days, states: c.states, label: c.label, color: c.color, mark: c.mark }] : [])),
    };
  }, [scriptCharts, switchedLevels]);
  const showsSignals = shape.signal || shape.exitSignal;

  // The result shown is the previous one when the script cannot be checked now, when it was made for another script, period or instrument, or when the new one failed.
  const traceIsPrevious = Boolean(trace) && (Boolean(blocked) || Boolean(error) || stamps.get(trace!)?.asked !== `${scope}|${instrumentId}`);
  const overviewIsPrevious = Boolean(overview) && (Boolean(blocked) || Boolean(overviewError) || overviewFor !== overviewScope);
  const shownName = trace?.instrument_id === instrumentId ? trace : undefined;
  const fallback = all.find(i => i.instrument_id === instrumentId);
  const code = shownName?.code ?? fallback?.code ?? instrumentId;
  const name = shownName?.name ?? fallback?.name;

  const nameOf = useCallback((id: string) => { const i = all.find(x => x.instrument_id === id); return i ? `${instrumentCode(id)} ${i.name ?? ""}`.trim() : instrumentCode(id); }, [all]);
  const askGrade = useCallback(() => { setGradeWanted(true); setGradeAsks(n => n + 1); }, []);

  const stepTitle = stepList ? t("trace.step.title") : t("trace.step.wait");

  // The mark "前の結果です" stays on the screen under the bar of the instrument picker, which stays at the top of the pane however far the pane is scrolled:
  // the bar's height is read (it is one row or two), and the mark sticks below it (strategies.css).
  const root = useRef<HTMLElement>(null);
  const bar = useRef<HTMLDivElement>(null);
  // The lists that pick an instrument (上位・下位 in the bar, the grades under the chart) can be used far from its chart: the bar sticks at the top of the pane
  // however far it is scrolled, and the grades are below the chart. So a pick brings the instrument's name and its chart under the bar (`scroll-margin-top`, strategies.css).
  const nameLine = useRef<HTMLParagraphElement>(null);
  const pick = useCallback((id: string) => {
    setPicked(id);
    requestAnimationFrame(() => nameLine.current?.scrollIntoView?.({ block: "start" }));
  }, []);
  useEffect(() => {
    const section = root.current, element = bar.current;
    if (!section || !element) return;
    const read = () => section.style.setProperty("--trace-bar-h", `${element.offsetHeight}px`);
    read();
    if (typeof ResizeObserver === "undefined") return;
    const watch = new ResizeObserver(read);
    watch.observe(element);
    return () => watch.disconnect();
  }, []);

  return <>
    <section className="strategy-trace" ref={root} aria-label={t("trace.aria.section")}>
    <div className="strategy-trace-pick strategy-trace-period">
      <strong>{t("trace.period.title")}</strong>
      <div className="strategy-trace-start" role="group" aria-label={t("trace.period.shortcuts")}>
        <span>{t("det.filter.from")}</span>
        {to && RANGES.map(r => {
          const start = r.months === null ? "" : monthsBefore(to, r.months);
          const active = r.months === null ? from === earliestDay : from === (earliestDay && start < earliestDay ? earliestDay : start);
          return <button key={r.label} type="button" className={`secondary${active ? " active" : ""}`} aria-pressed={active}
            onClick={() => setChosenFrom(start)}>{say(r.label)}</button>;
        })}
        <input type="date" aria-label={t("trace.period.fromAria")} value={shownFrom ?? ""} min={earliestDay} max={to}
          aria-busy={askingFrom || undefined} className={askingFrom ? "strategy-trace-asking" : undefined}
          title={askingFrom ? t("trace.period.asking") : earliestDay && earliestDay !== context?.first ? t("trace.period.earliest", { day: earliestDay }) : undefined}
          onChange={e => setChosenFrom(e.target.value)} />
      </div>
      {to && <span className="muted">{t("trace.period.until", { day: to })}</span>}
      {differs && other && <span className="strategy-period-other muted" role="note">{t("trace.period.other", { from: other.from, to: other.to })}
        <button type="button" className="link" onClick={() => setPeriod({ from: other.from, to: other.to })}>{t("trace.period.align")}</button></span>}
    </div>
    <h3>{t("trace.check.title")}</h3>
    <div className="strategy-trace-bar" ref={bar}>
    <div className="strategy-trace-pick">
      <label>{t("trace.pick.label")}<input className="strategy-trace-code" aria-label={t("trace.pick.aria")} value={text} placeholder={code ?? t("trace.pick.placeholder")}
        autoComplete="off" onChange={e => setText(e.target.value)} /></label>
      <button type="button" className="secondary" onClick={() => step(-1)} disabled={!stepList?.length} title={stepTitle}>{t("trace.step.prev")}</button>
      <button type="button" className="secondary" onClick={() => step(1)} disabled={!stepList?.length} title={stepTitle}>{t("trace.step.next")}</button>
      <button type="button" className="secondary" disabled={!stepList?.length} title={stepTitle} onClick={random}>{t("trace.step.random")}</button>
      <button type="button" className="secondary" aria-expanded={picksOpen} disabled={!overview} onClick={() => setPicksOpen(o => !o)}
        title={overview ? t("trace.picks.title") : t("trace.picks.wait")}>{t("trace.picks.button")}</button>
    </div>
    {picksOpen && overview && <div className="strategy-trace-picks" role="group" aria-label={t("trace.picks.aria")}>
      <Picks overview={overview} nameOf={nameOf} onPick={id => { pick(id); setPicksOpen(false); }} />
      <button type="button" className="secondary" onClick={() => setPicksOpen(false)}>{t("modal.close")}</button>
    </div>}
    </div>
    {/* While the next answer is awaited the list of the instruments with a buy is not the screen's (前・次 wait for it), but its count is kept, dimmed, so that the note does not leave and come back (it moved what is under it by its height). */}
    {(!blocked || asking) && overview && (stepList || entered) && <p className={stepList && !asking ? "muted strategy-trace-steps" : "muted strategy-trace-steps strategy-trace-asking"} role="note" aria-busy={stepList && !asking ? undefined : true}>{stepsNote((stepList ?? entered!.ids).length, overview.instruments.qualified_at_peak)}</p>}
    {candidates.length > 0 && text.trim() && <ul className="strategy-trace-candidates" aria-label={t("trace.candidates")}>
      {candidates.map(c => <li key={c.instrument_id}><button type="button" className="link" onClick={() => choose(c.instrument_id)}>{candidateLabel(c)}</button></li>)}
    </ul>}
    {instrumentId && <p className="strategy-trace-name" ref={nameLine}><strong>{name ?? t("trace.noName")}</strong> <span className="muted">{code}</span></p>}
    {blocked && !asking && <p className="muted">{t("trace.blocked")}</p>}
    {!blocked && runValues === null && <p className="muted" role="status">{t("trace.staleValues")}</p>}
    {instrumentId && <p role={!blocked && loading ? "status" : undefined} className="strategy-trace-loading strategy-trace-room">{!blocked && loading ? t("trace.loading") : ""}</p>}
    {!blocked && error && <p role="alert">{error}</p>}
    {!blocked && trace && !loading && !trace.days.qualified.some(Boolean) && <p className="muted" role="note">{outsideNote(trace.days.not_qualified)}</p>}
    {!blocked && trace && !loading && trace.days.qualified.some(Boolean) && !trace.trades.length && <p className="muted" role="note">{t("trace.noEntry")}</p>}
    {chart && trace && <div aria-busy={loading} className={loading || traceIsPrevious ? "strategy-trace-stale" : undefined}>
      {traceIsPrevious
        ? <p className="muted strategy-trace-previous strategy-trace-room" role="status">{trace.instrument_id !== instrumentId
          ? t("trace.previousOther", { name: `${trace.code ?? ""} ${trace.name ?? ""}`.trim(), time: stampTime(trace) })
          : t("trace.previous", { time: stampTime(trace) })}</p>
        : <p className="strategy-trace-previous strategy-trace-room" aria-hidden="true" data-room={t("trace.previous", { time: stampTime(trace) })} />}
      <div className="strategy-chart-stack">
      <TimeChart title={t("trace.chart.price", { name: trace.name ?? trace.code ?? "" })} from={trace.period.from} to={trace.period.to}
        series={[{ label: t("det.chart.close"), className: "strategy-line-price", points: chart.price, candles: chart.candles, bridge: true },
          ...chart.levels.map(l => ({ ...l, hidden: l.startsShown === switchedLevels.has(l.source), onToggle: () => toggleLevel(l.source) })),
          ...(scriptCharts?.overlays ?? []).map(l => ({ ...l, hidden: l.startsShown === switchedLevels.has(l.source), onToggle: () => toggleLevel(l.source) }))]}
        swing={swingN || undefined}
        menu={[{ heading: t("trace.swing.heading"), items: [
          { label: t("trace.swing.off"), checked: swingN === 0, kind: "radio", onSelect: () => setSwingN(0) },
          ...SWING_CHOICES.map(n => ({ label: t("trace.swing.n", { n }), note: t("trace.swing.note", { n, twice: 2 * n }), checked: swingN === n, kind: "radio" as const, onSelect: () => setSwingN(n) })),
        ] }, { heading: t("trace.overlays"), items: [
          { label: plural(chart.signalled.length, { one: t("trace.signalMarks.one", { n: chart.signalled.length }), other: t("trace.signalMarks.other", { n: chart.signalled.length }) }), note: t("trace.signalMarks.note"), checked: showSignals, onSelect: () => setShowSignals(on => !on) },
        ] }, ...(onSnippet ? [{ heading: t("trace.snippet.heading"), items: SNIPPETS.map(s => ({ label: t("trace.snippet.insert", { label: s.label }), note: s.detail, checked: false, kind: "action" as const, onSelect: () => onSnippet(s.id) })) }] : []), ...(chart.levels.length ? [{ heading: t("trace.levels"), items: chart.levels.map(l => ({ label: l.label, checked: l.startsShown !== switchedLevels.has(l.source), onSelect: () => toggleLevel(l.source) })) }] : []),
          ...(scriptCharts?.overlays.some(l => !l.hindsight) ? [{ heading: chartsLoading ? t("trace.menu.scriptCalc") : t("trace.menu.script"), items: scriptCharts.overlays.filter(l => !l.hindsight).map(l => ({ label: l.label, checked: l.startsShown !== switchedLevels.has(l.source), onSelect: () => toggleLevel(l.source) })) }] : []),
          ...(scriptCharts?.overlays.some(l => l.hindsight) ? [{ heading: t("trace.menu.scriptHindsight"), items: scriptCharts.overlays.filter(l => l.hindsight).map(l => ({ label: l.label, note: t("trace.menu.hindsightNote"), checked: l.startsShown !== switchedLevels.has(l.source), onSelect: () => toggleLevel(l.source) })) }] : [])]}
        marks={[...(showSignals ? [...chart.marks, ...chart.signalled] : chart.marks), ...scriptConditions.marks]} bands={[...chart.bands, ...scriptConditions.bands]} trades={chart.trades} linked={window} ranges attach="first" sharedHover={sharedHover} />
      {/* The charts the script draws come right under the price, before the volume and the lanes: what is being written shows beside it without a scroll (in the pane at the side, or in the strip). */}
      {panes.map(p => p.lanes.length > 0 ? <TimeChart key={p.key} title={p.title} from={trace.period.from} to={trace.period.to} series={[{ label: "", className: "", points: chart.laneDays }]} lanes={p.lanes}
        linked={window} attach="middle" sharedHover={sharedHover} /> : <TimeChart key={p.key} title={p.title} from={trace.period.from} to={trace.period.to} series={p.series} height={heightOf(p.key)}
        logScale={p.chart.log} yMin={p.chart.ymin ?? undefined} yMax={p.chart.ymax ?? undefined} hlines={p.chart.hline === null ? [] : [p.chart.hline]}
        linked={window} attach="middle" menu={[heightMenu(p.key)]} sharedHover={sharedHover} />)}
      <TimeChart title={t("trace.chart.volume")} logScale from={trace.period.from} to={trace.period.to} height={heightOf("volume")}
        series={[{ label: t("det.col.volume"), className: "strategy-line-volume", points: chart.volume, bars: true, showValue: true },
          ...chart.volumeLines.map(a => ({ label: a.label, className: a.className, points: a.points, hidden: !volumeAverages.has(a.days), onToggle: () => toggleAverage(a.days) }))]}
        menu={[{ heading: t("trace.vol.heading"), items: chart.volumeLines.map(a => ({ label: a.label, note: t("trace.vol.note", { n: a.days - 1 }), checked: volumeAverages.has(a.days), onSelect: () => toggleAverage(a.days) })) }, heightMenu("volume")]} linked={window} attach={showsSignals || chart.lanes.length > 0 ? "middle" : "last"} sharedHover={sharedHover} />
      {chart.lanes.length > 0 && <>
        <div className="strategy-chart-readout strategy-lanes-readout" aria-live="polite">{(hoverDay && partsReadout(trace, hoverDay, comments)) || t("trace.lane.readout")}</div>
        <TimeChart title={t("trace.lane.title")} from={trace.period.from} to={trace.period.to} series={[{ label: "", className: "", points: chart.laneDays }]} lanes={chart.lanes} linked={window} attach={showsSignals ? "middle" : "last"} sharedHover={sharedHover} />
      </>}
      {showsSignals && <TimeChart title={t("trace.chart.signal")} from={trace.period.from} to={trace.period.to} series={chart.signals} yRange={[0, 1]} height={heightOf("signal")} menu={[heightMenu("signal")]} linked={window} attach="last" sharedHover={sharedHover} />}
      </div>
      {trace.parts?.exit_unavailable && <p className="muted" role="note">{t("trace.exitUnavailable", { reason: trace.parts.exit_unavailable })}</p>}
      {onSnippet && <p className="muted strategy-chart-snippets" role="group" aria-label={t("trace.snippet.aria")}>
        <span>{charts ? t("trace.snippet.add") : t("trace.snippet.hint")}:</span>
        {SNIPPETS.map(s => <button key={s.id} type="button" className="link" title={s.detail} onClick={() => onSnippet(s.id)}>{t("trace.snippet.insert", { label: s.label })}</button>)}
        {snippetNote && <small>{snippetNote}</small>}
      </p>}
      {chartsError && <p role="alert">{t("trace.chartsError", { error: chartsError })}</p>}
      {drawn && chartsAsk && drawn.evaluated_from.slice(0, 10) > chartsAsk.from && <p className="muted">{t("trace.chartsFrom", { day: drawn.evaluated_from.slice(0, 10) })}</p>}
      {trace.levels_omitted > 0 && <small className="muted" role="note">{t("trace.levelsOmitted", { omitted: trace.levels_omitted, n: trace.levels.length })}</small>}
      <details className="strategy-field-note"><summary>{t("trace.help.chartsTitle")}</summary><p className="muted strategy-chart-hint" role="note">{t("trace.help.charts", { button: t("chart.menu.button") })}</p></details>
      {shape.selection && <details className="strategy-field-note"><summary>{t("trace.help.selectionTitle")}</summary><p className="muted" role="note">{t("trace.help.selection", { all: t("trace.all.title") })}</p></details>}
      <details className="strategy-chart-note"><summary>{t("trace.read.title")}</summary><p className="muted">{t("trace.read.a", { steps: SHADE_STEPS.map(s => `${s * 100}%`).join(t("trace.nameSep")) })}<span className="strategy-trade-swatches">{[["win", t("chart.win.word")], ["loss", t("chart.loss.word")]].flatMap(([k, name]) => [1, 2, 3, 4].map(n => <i key={`${k}${n}`} className={`strategy-trade-${k}-${n}`} title={`${name} ${n === 1 ? t("trace.span.under", { n: `${SHADE_STEPS[0] * 100}%` }) : n === 4 ? t("trace.span.over", { n: `${SHADE_STEPS[2] * 100}%` }) : t("trace.span.range", { from: SHADE_STEPS[n - 2] * 100, to: `${SHADE_STEPS[n - 1] * 100}%` })}`} />))}</span>{shape.condition ? tn("trace.read.cond", { strip: <span className="strategy-band-swatch-strip" /> }) : ""}{t("trace.read.c", { menu: t("chart.menu.button"), bars: t("chart.bar.heading"), n: trace.trades.length })}</p></details>
    </div>}
    <h3>{t("trace.all.title")}</h3>
    <details className="strategy-field-note"><summary>{t("trace.all.premiseTitle")}</summary><p className="muted">{t("trace.all.premise")}</p></details>
    {/* The line's room is kept while nothing is loading: the line coming in and going out moved the result under it down and up at every press (2026-12-28). */}
    <p role={!blocked && overviewLoading ? "status" : undefined} className="strategy-trace-loading strategy-trace-room">{!blocked && overviewLoading ? t("trace.loadingAll") : ""}</p>
    {!blocked && overviewError && <p role="alert">{overviewError}</p>}
    {overview && <div aria-busy={overviewLoading} className={overviewLoading || overviewIsPrevious ? "strategy-trace-stale" : undefined}>
      {overviewIsPrevious
        ? <p className="muted strategy-trace-previous strategy-trace-room" role="status">{t("trace.previous", { time: stampTime(overview) })}</p>
        : <p className="strategy-trace-previous strategy-trace-room" aria-hidden="true" data-room={t("trace.previous", { time: stampTime(overview) })} />}
      <Overview overview={overview} nameOf={nameOf} onPick={pick} gradeWanted={gradeWanted && overviewLoading} gradeLoading={overviewLoading} onGrade={askGrade} />
    </div>}
    </section>
  </>;
}

/** How many lines the overlay charts before the `k`-th statement have drawn on the price: the next one takes the next colour. */
/** The tones of the script's lines on the price chart, in the order the lines are written (the same as `strategy-line-chart-over-N`). */
const OVERLAY_TONES = ["var(--c-6b4c9a)", "var(--c-15803d)", "var(--c-be185d)", "var(--c-0f766e)", "var(--c-3b4453)", "var(--c-6b7a1a)"];

function overlayIndex(charts: ChartDrawn[], k: number): number {
  return charts.slice(0, k).reduce((sum, c) => sum + (c.pane ? 0 : c.lines.length), 0);
}

/** The tones of the colour names a script's `@color` takes, as the colour tokens of styles.css so they follow the theme (the automatic colours leave out blue and orange, which mean a won and a lost trade; a colour written by hand is drawn as asked). */
const CHART_COLORS: Record<string, string> = {
  purple: "var(--c-6b4c9a)", green: "var(--c-15803d)", magenta: "var(--c-be185d)", teal: "var(--c-0f766e)", slate: "var(--c-3b4453)", olive: "var(--c-6b7a1a)",
  gray: "var(--c-6b7280)", red: "var(--c-b91c1c)", gold: "var(--c-a16207)", blue: "var(--c-1f6fb5)", orange: "var(--c-d9731a)", black: "var(--c-111827)",
};

/** A `@color` as a CSS colour: a name through the table, `#rrggbb` as it is, nothing for none. */
export function chartColor(color: string | null | undefined): string | undefined {
  if (!color) return undefined;
  return CHART_COLORS[color] ?? (/^#[0-9a-f]{6}$/.test(color) ? color : undefined);
}

/**
 * The public demo runs only the made-up currency trials: every call of the confirm column on a Japanese stock script (the first day,
 * the trace, the charts, the overview) would be refused (403). So it asks nothing there and says why in one line, where the column would be.
 */
export function InstrumentTrace(props: Parameters<typeof InstrumentTraceBody>[0]) {
  const publicDemo = usePublicDemo();
  useLang();
  return publicDemo
    ? <section className="strategy-trace" aria-label={t("trace.aria.section")}><p role="note" className="muted demo-notice">{t("trace.publicDemo")}</p></section>
    : <InstrumentTraceBody {...props} />;
}
