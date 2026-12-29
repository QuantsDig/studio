// The two checks of an fx_trial result the screen counts from its own rows: the period cut in two,
// and the trades by the hour they were entered in, with the spread of the bar they were entered at. No verdict; numbers only.

type Table = { columns: string[]; rows: unknown[][] };

export type HalfRow = { part: "first" | "second"; from: string; to: string; trades: number; wins?: number; sumPips?: number; meanPips?: number | null; profitFactor?: number | null };

const num = (v: unknown) => v === null || v === undefined || v === "" ? NaN : Number(v);

/**
 * The trades of the first and the second half of `from`..`to` (JST dates, `to` not included), by the time each was entered.
 * From the trades' rows when they are all there; otherwise (the table cut at its limit) from the months they closed in, the months
 * before the middle month counted in the first half (trades and pips only), and `byMonth` says so.
 */
export function halves(from: string, to: string, trades: Table & { truncated?: boolean }, monthly: Table): { rows: HalfRow[]; byMonth: boolean } | undefined {
  const a = Date.parse(`${from.slice(0, 10)}T00:00:00+09:00`), b = Date.parse(`${to.slice(0, 10)}T00:00:00+09:00`);
  if (!Number.isFinite(a) || !Number.isFinite(b) || b <= a) return undefined;
  const mid = a + (b - a) / 2;
  const day = (t: number) => new Date(t + 9 * 3_600_000).toISOString().slice(0, 10);
  const spans = [{ part: "first" as const, lo: a, hi: mid }, { part: "second" as const, lo: mid, hi: b }];
  if (!trades.truncated) {
    const e = trades.columns.indexOf("entry_time"), p = trades.columns.indexOf("pips");
    if (e < 0 || p < 0) return undefined;
    return { byMonth: false, rows: spans.map(s => {
      const pips = trades.rows.filter(r => { const t = Date.parse(String(r[e])); return t >= s.lo && t < s.hi; }).map(r => num(r[p])).filter(Number.isFinite);
      const won = pips.filter(x => x > 0), lost = pips.filter(x => x < 0);
      const gain = won.reduce((x, y) => x + y, 0), loss = -lost.reduce((x, y) => x + y, 0), sum = gain - loss;
      return { part: s.part, from: day(s.lo), to: day(s.hi - 1), trades: pips.length, wins: won.length, sumPips: sum,
        meanPips: pips.length ? sum / pips.length : null, profitFactor: loss > 0 ? gain / loss : null };
    }) };
  }
  const m = monthly.columns.indexOf("month"), n = monthly.columns.indexOf("trades"), sp = monthly.columns.indexOf("sum_pips");
  if (m < 0 || n < 0) return undefined;
  const midMonth = day(mid).slice(0, 7);
  return { byMonth: true, rows: spans.map((s, k) => {
    const rows = monthly.rows.filter(r => k === 0 ? String(r[m]) < midMonth : String(r[m]) >= midMonth);
    const trades = rows.reduce((x, r) => x + num(r[n]), 0);
    const sum = sp < 0 ? undefined : rows.reduce((x, r) => x + num(r[sp]), 0);
    return { part: s.part, from: k === 0 ? day(a) : `${midMonth}-01`, to: k === 0 ? day(Date.parse(`${midMonth}-01T00:00:00+09:00`) - 1) : day(b - 1), trades, sumPips: sum, meanPips: sum === undefined || !trades ? null : sum / trades };
  }) };
}

export type HourRow = { hour: number; trades: number; meanSpread: number | null; maxSpread: number | null; sumPips: number };

/** The trades by the JST hour they were entered in: how many, the spread (pips) of the bar they were entered at, and their pips. */
export function byEntryHour(trades: Table): HourRow[] | undefined {
  const e = trades.columns.indexOf("entry_time"), s = trades.columns.indexOf("entry_spread_pips"), p = trades.columns.indexOf("pips");
  if (e < 0 || s < 0 || p < 0) return undefined;
  const rows = new Map<number, { n: number; spreads: number[]; pips: number }>();
  for (const r of trades.rows) {
    const t = Date.parse(String(r[e]));
    if (!Number.isFinite(t)) continue;
    const hour = new Date(t + 9 * 3_600_000).getUTCHours();
    const x = rows.get(hour) ?? { n: 0, spreads: [], pips: 0 };
    x.n += 1;
    if (Number.isFinite(num(r[s]))) x.spreads.push(num(r[s]));
    if (Number.isFinite(num(r[p]))) x.pips += num(r[p]);
    rows.set(hour, x);
  }
  return [...rows.entries()].sort((x, y) => x[0] - y[0]).map(([hour, x]) => ({
    hour, trades: x.n, sumPips: x.pips,
    meanSpread: x.spreads.length ? x.spreads.reduce((a, b) => a + b, 0) / x.spreads.length : null,
    maxSpread: x.spreads.length ? Math.max(...x.spreads) : null,
  }));
}

/** The slippage of the query (bps of the price) in pips at a price: what a fill at the market is moved by in the trial. */
export function bpsInPips(bps: number, price: number, pip: number): number {
  return bps / 10_000 * price / pip;
}
