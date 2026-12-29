import { useEffect, useMemo, useRef, useState } from "react";
import { ApiError, qqlApi, type FxDay, type FxDayLine, type FxDayTrade } from "./api";
import { useMeasuredWidth } from "./StrategyChart";
import { ChartBox } from "./ChartBox";

/** A trading day of a trial: what closed on it (fx_trial `trade_days`). */
export type TradeDay = { day: string; trades: number; pips: number | null; ret: number | null; stop: number; take: number; exit: number; maxBars: number };

/** The rows of fx_trial's `trade_days`, by the names of its columns. */
export function tradeDays(table: { columns: string[]; rows: unknown[][] } | undefined): TradeDay[] {
  if (!table) return [];
  const at = (name: string) => table.columns.indexOf(name);
  const num = (r: unknown[], name: string) => { const v = r[at(name)]; return typeof v === "number" ? v : null; };
  return table.rows.map(r => ({
    day: String(r[at("day")]), trades: num(r, "trades") ?? 0, pips: num(r, "sum_pips"), ret: num(r, "sum_return"),
    stop: num(r, "stop") ?? 0, take: num(r, "take") ?? 0, exit: num(r, "exit") ?? 0, maxBars: num(r, "max_bars") ?? 0,
  }));
}

const FRAMES: [string, string][] = [["m1", "1分足"], ["m5", "5分足"], ["m15", "15分足"], ["h1", "1時間足"]];
const REASONS: Record<string, string> = { STOP: "損切り", TAKE: "利確", EXIT: "条件", MAX_BARS: "足数の上限", TIME: "手じまいの時刻" };
const SIDES: Record<string, string> = { long: "買い", short: "売り" };
const pipsText = (v: number | null) => v === null ? "—" : `${v > 0 ? "+" : ""}${v.toFixed(1)} pips`;
/** A day in the picker: the facts of what closed on it (no judgment). */
export const dayText = (d: TradeDay) => `${d.day}（${d.trades}回、${pipsText(d.pips)}${d.stop > 0 ? `、損切り${d.stop}` : ""}）`;
const hhmm = (t: string) => t.slice(11, 16);
const time = (t: string) => Date.parse(t);

type Bar = { t: number; open: number; high: number; low: number; close: number };
/** The BID candles of the day's rows (an FX screen shows the BID); a row without its four prices is left out. */
export function bidBars(day: FxDay): Bar[] {
  const c = day.bars.columns, at = (n: string) => c.indexOf(n);
  const [t, o, h, l, cl] = ["t", "bid_open", "bid_high", "bid_low", "bid_close"].map(at);
  return day.bars.rows.flatMap(r => [r[o], r[h], r[l], r[cl]].every(v => typeof v === "number")
    ? [{ t: time(String(r[t])), open: r[o] as number, high: r[h] as number, low: r[l] as number, close: r[cl] as number }] : []);
}

/** A line of the trial's `let` on the day, placed where its value is known (the close of its bar); where it is drawn: over the prices, in a pane of its own scale, or as a lane of a condition. */
export type DayLine = { name: string; text: string; place: "price" | "pane" | "condition"; points: { t: number; v: number | null }[] };

/**
 * The day's `let` lines: a condition goes to a lane of its own (its 1 and 0 are not prices); a number whose middle value lies within
 * the bars' range widened by that range on each side goes over the prices (a moving average), any other in the pane under them (an RSI).
 */
export function dayLines(lines: FxDayLine[] | undefined, bars: { high: number; low: number }[], step: number): DayLine[] {
  const hi = Math.max(...bars.map(b => b.high)), lo = Math.min(...bars.map(b => b.low)), span = hi - lo;
  return (lines ?? []).map(l => {
    const at = l.columns.indexOf("t"), value = l.columns.indexOf("value");
    const points = l.rows.map(r => ({ t: Date.parse(String(r[at])) + step, v: typeof r[value] === "number" ? r[value] as number : null }));
    const known = points.flatMap(p => p.v === null ? [] : [p.v]).sort((a, b) => a - b);
    const middle = known[Math.floor(known.length / 2)];
    const place = l.condition ? "condition" : middle !== undefined && bars.length > 0 && middle >= lo - span && middle <= hi + span ? "price" : "pane";
    return { name: l.name, text: l.text, place, points };
  });
}

const FRAME_MINUTES: Record<string, number> = { m1: 1, m5: 5, m15: 15, h1: 60, h4: 240, d1: 1440 };
const HEIGHT = 280, TOP = 12, BOTTOM = 24, LEFT = 8, RIGHT = 64, PANE = 84, LANE = 16;

/**
 * The bars of one trading day with the trial's trades on them (user 2026-11-24: 1分足に売りと決済の印、日を選べる、損切りの日の一覧から開く):
 * the entry a triangle (up for a buy, down for a sale), the exit a circle, the line between them blue for a won trade and orange for a lost one,
 * the stop and the take dashed over the time the trade was held. A trade in the table zooms the chart onto it.
 */
export function FxDayView({ runId, days, trialFrame, pair }: { runId: string; days: TradeDay[]; trialFrame: string; pair: string }) {
  const [day, setDay] = useState(days.at(-1)?.day ?? "");
  const [frame, setFrame] = useState("m1");
  const [data, setData] = useState<FxDay>();
  const [error, setError] = useState<string>();
  const [zoom, setZoom] = useState<[number, number]>();
  const chartRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!day) return;
    let live = true;
    setError(undefined);
    setZoom(undefined);
    qqlApi.fxDay(runId, day, frame).then(v => { if (live) setData(v); },
      e => { if (live) { setData(undefined); setError(e instanceof ApiError ? e.message : "読めませんでした"); } });
    return () => { live = false; };
  }, [runId, day, frame]);
  const stops = days.filter(d => d.stop > 0);
  const index = days.findIndex(d => d.day === day);
  const open = (d: string) => { setDay(d); chartRef.current?.scrollIntoView?.({ block: "nearest" }); };
  if (days.length === 0) return null;
  return <section className="fx-day" aria-label="日ごとの足と売買">
    <h2>日ごとの足と売買</h2>
    <div className="fx-day-controls">
      <button type="button" className="secondary" disabled={index <= 0} onClick={() => setDay(days[index - 1].day)}>前の日</button>
      <select aria-label="日" value={day} onChange={e => setDay(e.target.value)}>
        {days.map(d => <option key={d.day} value={d.day}>{dayText(d)}</option>)}
      </select>
      <button type="button" className="secondary" disabled={index < 0 || index >= days.length - 1} onClick={() => setDay(days[index + 1].day)}>次の日</button>
      <select aria-label="足" value={frame} onChange={e => setFrame(e.target.value)}>
        {FRAMES.map(([k, v]) => <option key={k} value={k}>{v}</option>)}
      </select>
    </div>
    {stops.length > 0 && <details className="fx-day-stops"><summary>損切りのあった日（{stops.length}日）</summary>
      <ul>{stops.map(d => <li key={d.day}><button type="button" className="link-button" aria-current={d.day === day ? "true" : undefined} onClick={() => open(d.day)}>{dayText(d)}</button></li>)}</ul>
    </details>}
    <div ref={chartRef}>
      {error ? <p role="alert">{error}</p> : !data || data.day !== day ? <p className="muted">読み込み中…</p>
        : <DayChart data={data} zoom={zoom} trialFrame={trialFrame} pair={pair} onZoom={setZoom} />}
    </div>
  </section>;
}

function DayChart({ data, zoom, trialFrame, pair, onZoom }: { data: FxDay; zoom?: [number, number]; trialFrame: string; pair: string; onZoom: (z?: [number, number]) => void }) {
  const [ref, measured] = useMeasuredWidth();
  const width = Math.max(300, measured ?? 720);
  const bars = useMemo(() => bidBars(data), [data]);
  const step = (FRAME_MINUTES[data.frame] ?? 1) * 60_000;
  const trialStep = (FRAME_MINUTES[trialFrame] ?? 1) * 60_000;
  const [t0, t1] = zoom ?? [time(data.from), time(data.to)];
  const shown = bars.filter(b => b.t + step > t0 && b.t < t1);
  const trades = data.trades.filter(t => time(t.exit_time) + trialStep > t0 && time(t.entry_time) < t1);
  const [hidden, setHidden] = useState<Set<string>>(new Set());
  const lines = useMemo(() => dayLines(data.lines, bars, trialStep), [data, bars, trialStep]);
  const visible = (l: DayLine) => !hidden.has(l.name);
  const inWindow = (p: { t: number }) => p.t >= t0 && p.t <= t1 + trialStep;
  const overlays = lines.filter(l => l.place === "price" && visible(l));
  const panes = lines.filter(l => l.place === "pane" && visible(l));
  const lanes = lines.filter(l => l.place === "condition" && visible(l));
  const prices = [...overlays.flatMap(l => l.points.filter(inWindow).flatMap(p => p.v === null ? [] : [p.v])), ...shown.flatMap(b => [b.high, b.low]), ...trades.flatMap(t => [t.entry_price, t.exit_price, t.stop_price, t.take_price].filter((v): v is number => v !== null))];
  if (data.open_position) prices.push(data.open_position.entry_price);
  const empty = prices.length === 0;
  const lo0 = Math.min(...prices), hi0 = Math.max(...prices), pad = (hi0 - lo0) * 0.05 || Math.abs(hi0) * 0.0005 || 1;
  const lo = lo0 - pad, hi = hi0 + pad;
  const x = (t: number) => LEFT + ((Math.min(Math.max(t, t0), t1) - t0) / (t1 - t0)) * (width - LEFT - RIGHT);
  const y = (v: number) => TOP + ((hi - v) / (hi - lo)) * (HEIGHT - TOP - BOTTOM);
  const barWidth = Math.max(1, ((width - LEFT - RIGHT) * step) / (t1 - t0) * 0.7);
  // Time ticks: about six over the window, on whole steps of minutes.
  const most = Math.max(2, Math.min(8, Math.floor((width - LEFT - RIGHT) / 56)));
  const tickStep = [5, 15, 30, 60, 120, 180, 360].map(m => m * 60_000).find(s => (t1 - t0) / s <= most) ?? 360 * 60_000;
  const ticks: number[] = [];
  for (let t = Math.ceil(t0 / tickStep) * tickStep; t < t1; t += tickStep) if (x(t) >= LEFT + 16) ticks.push(t);
  const clock = (t: number) => new Date(t + 9 * 3_600_000).toISOString().slice(11, 16);
  const yTicks = empty ? [] : [hi0, (hi0 + lo0) / 2, lo0];
  // Under the prices: one pane for the lines of their own scale, then a lane for each condition, then the times.
  const priceBottom = HEIGHT - BOTTOM;
  const paneTop = priceBottom + 8, paneBottom = paneTop + (panes.length ? PANE : 0);
  const laneTop = paneBottom + (lanes.length ? 6 : 0);
  const height = laneTop + lanes.length * LANE + BOTTOM;
  const paneValues = panes.flatMap(l => l.points.filter(inWindow).flatMap(p => p.v === null ? [] : [p.v]));
  const pLo = Math.min(...paneValues), pHi = Math.max(...paneValues);
  const py = (v: number) => paneTop + 4 + ((pHi - v) / (pHi - pLo || 1)) * (PANE - 8);
  const colour = (l: DayLine) => `fx-day-line-${lines.indexOf(l) % 6}`;
  const path = (l: DayLine, yOf: (v: number) => number) => {
    let d = "", pen = false;
    for (const p of l.points) {
      if (p.v === null || !inWindow(p)) { pen = false; continue; }
      d += `${pen ? "L" : "M"}${x(p.t).toFixed(1)},${yOf(p.v).toFixed(1)}`;
      pen = true;
    }
    return d;
  };
  const digits = data.pip_size < 0.01 ? 5 : 3;
  const won = (t: FxDayTrade) => t.pips > 0 ? "fx-day-win" : t.pips < 0 ? "fx-day-loss" : "fx-day-flat";
  const mark = (t: FxDayTrade) => `${SIDES[t.side]} ${hhmm(t.entry_time)} ${t.entry_price.toFixed(digits)} → ${REASONS[t.reason] ?? t.reason} ${hhmm(t.exit_time)} ${t.exit_price.toFixed(digits)}（${pipsText(t.pips)}）`;
  const tri = (cx: number, cy: number, up: boolean) => up ? `${cx},${cy} ${cx - 5},${cy + 8} ${cx + 5},${cy + 8}` : `${cx},${cy} ${cx - 5},${cy - 8} ${cx + 5},${cy - 8}`;
  return <div ref={ref as React.RefObject<HTMLDivElement>} className="fx-day-chart">
    <p className="muted">{pair.replace("_", "/")} のBID、{hhmm(data.from)}から。印は試算の{FRAMES.find(f => f[0] === trialFrame)?.[1] ?? trialFrame}の始まり（損切り・利確はその足の中で約定）。</p>
    {zoom && <button type="button" className="secondary" onClick={() => onZoom(undefined)}>1日全体に戻す</button>}
    {lines.length > 0 && <div className="fx-day-legend" role="group" aria-label="式の線">{lines.map(l =>
      <button key={l.name} type="button" className={`link-button ${colour(l)}`} aria-pressed={!hidden.has(l.name)} title={`${l.name} = ${l.text}`}
        onClick={() => setHidden(h => { const n = new Set(h); if (n.has(l.name)) n.delete(l.name); else n.add(l.name); return n; })}>
        <span className="fx-day-swatch" aria-hidden="true" /><span>{l.name}</span></button>)}</div>}
    {empty ? <p>この日の足はありません。</p> :
    <ChartBox>
    <svg width={width} height={height} role="img" aria-label={`${data.day} の足と売買（取引${data.trades.length}回）`}>
      {yTicks.map(v => <g key={v}><line className="fx-day-grid" x1={LEFT} x2={width - RIGHT} y1={y(v)} y2={y(v)} />
        <text className="fx-day-tick" x={width - RIGHT + 4} y={y(v) + 4}>{v.toFixed(digits)}</text></g>)}
      {ticks.map(t => <text key={t} className="fx-day-tick" x={x(t)} y={height - 6} textAnchor="middle">{clock(t)}</text>)}
      <g className="fx-day-candles">{shown.map(b => {
        const cx = x(b.t + step / 2);
        return <g key={b.t} className={b.close >= b.open ? "fx-day-up" : "fx-day-down"}>
          <line x1={cx} x2={cx} y1={y(b.high)} y2={y(b.low)} />
          {barWidth >= 3 && <rect x={cx - barWidth / 2} width={barWidth} y={y(Math.max(b.open, b.close))} height={Math.max(1, Math.abs(y(b.open) - y(b.close)))} />}
        </g>;
      })}</g>
      {overlays.map(l => <path key={l.name} className={`fx-day-line ${colour(l)}`} d={path(l, y)}><title>{`${l.name} = ${l.text}`}</title></path>)}
      {panes.length > 0 && <g className="fx-day-pane">
        <line className="fx-day-grid" x1={LEFT} x2={width - RIGHT} y1={paneTop} y2={paneTop} />
        {paneValues.length > 0 && [pHi, pLo].map(v => <text key={v} className="fx-day-tick" x={width - RIGHT + 4} y={py(v) + 4}>{Number(v.toPrecision(4))}</text>)}
        {panes.map(l => <path key={l.name} className={`fx-day-line ${colour(l)}`} d={path(l, py)}><title>{`${l.name} = ${l.text}`}</title></path>)}
      </g>}
      {lanes.map((l, k) => {
        const top = laneTop + k * LANE;
        return <g key={l.name} className={`fx-day-lane ${colour(l)}`}>
          <title>{`${l.name} = ${l.text}（成り立った足を塗る）`}</title>
          {l.points.filter(p => p.v === 1 && inWindow(p)).map(p => <rect key={p.t} x={x(p.t - trialStep)} width={Math.max(1, x(p.t) - x(p.t - trialStep))} y={top + 3} height={LANE - 6} />)}
          <text className="fx-day-tick" x={width - RIGHT + 4} y={top + LANE - 4}>{l.name}</text>
        </g>;
      })}
      {trades.map((t, i) => {
        const ex = x(time(t.entry_time)), xx = x(time(t.exit_time) + trialStep / 2);
        return <g key={i} className={`fx-day-trade ${won(t)}`}>
          {([["stop", "損切り", t.stop_price], ["take", "利確", t.take_price]] as const).map(([k, name, v]) => v !== null && <g key={k} className={`fx-day-${k}`}>
            <line x1={ex} x2={xx} y1={y(v)} y2={y(v)}><title>{`${name} ${v.toFixed(digits)}`}</title></line>
            {xx - ex >= 40 && <text x={xx - 2} y={y(v) - 3} textAnchor="end">{name}</text>}
          </g>)}
          <line className="fx-day-path" x1={ex} x2={xx} y1={y(t.entry_price)} y2={y(t.exit_price)} />
          <polygon className={`fx-day-entry fx-day-${t.side}`} points={tri(ex, y(t.entry_price) + (t.side === "long" ? 2 : -2), t.side === "long")}><title>{mark(t)}</title></polygon>
          <circle className="fx-day-exit" cx={xx} cy={y(t.exit_price)} r={4}><title>{mark(t)}</title></circle>
        </g>;
      })}
      {data.open_position && <polygon className={`fx-day-entry fx-day-${data.open_position.side}`}
        points={tri(x(time(data.open_position.entry_time)), y(data.open_position.entry_price), data.open_position.side === "long")}>
        <title>{`${SIDES[data.open_position.side]} ${hhmm(data.open_position.entry_time)} ${data.open_position.entry_price.toFixed(digits)}（データの最後でまだ持っている）`}</title></polygon>}
    </svg></ChartBox>}
    {data.trades.length > 0 && <div className="table-scroll"><table className="qql-table" aria-label="この日の取引">
      <thead><tr><th>建てた足</th><th>向き</th><th>建値</th><th>決済の足</th><th>決済値</th><th>決済</th><th>損益</th><th>損切り</th><th>利確</th><th></th></tr></thead>
      <tbody>{data.trades.map((t, i) => <tr key={i}>
        <td>{t.entry_time.slice(0, 16).replace("T", " ")}</td><td>{SIDES[t.side]}</td><td>{t.entry_price.toFixed(digits)}</td>
        <td>{t.exit_time.slice(0, 16).replace("T", " ")}</td><td>{t.exit_price.toFixed(digits)}</td><td>{REASONS[t.reason] ?? t.reason}</td>
        <td>{pipsText(t.pips)}（{(t.return * 100).toFixed(3)}%）</td><td>{t.stop_price?.toFixed(digits) ?? "—"}</td><td>{t.take_price?.toFixed(digits) ?? "—"}</td>
        <td><button type="button" className="link-button" onClick={() => {
          const a = time(t.entry_time), b = time(t.exit_time) + trialStep, margin = Math.max(30 * 60_000, (b - a) * 0.5);
          onZoom([a - margin, b + margin]);
        }}>この取引に寄る</button></td>
      </tr>)}</tbody>
    </table></div>}
  </div>;
}
