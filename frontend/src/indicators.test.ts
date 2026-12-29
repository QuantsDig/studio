import { describe, expect, it } from "vitest";
import { INDICATORS, adx, cci, ema, highest, indicatorOf, linesOf, lookOf, lowest, stdev, macd, overlayOf, pivots, psar, rsi, shift, sma, stochastic, swings, williams, type Look, type Overlay } from "./indicators";

const rise = Array.from({ length: 80 }, (_, i) => 100 + i);

describe("indicators", () => {
  it("SMA is NaN until n values, then the mean of the last n", () => {
    expect(sma([1, 2, 3, 4, 5], 3)).toEqual([NaN, NaN, 2, 3, 4]);
  });
  it("EMA starts at the SMA of the first n values and weighs 2/(n+1); too few values are all NaN", () => {
    const v = ema([1, 2, 3, 4], 3);
    expect(v[2]).toBe(2);
    expect(v[3]).toBeCloseTo(3);
    expect(ema([1, 2], 3).every(Number.isNaN)).toBe(true);
  });
  it("MACD of a steady rise is positive and its signal starts once the MACD has signal-length values", () => {
    const m = macd(rise);
    expect(Number.isNaN(m.macd[24])).toBe(true);
    expect(m.macd[25]).toBeGreaterThan(0);
    expect(Number.isNaN(m.signal[32])).toBe(true);
    expect(Number.isFinite(m.signal[33])).toBe(true);
  });
  it("RSI of a steady rise is 100 and stays within 0–100 on a wave", () => {
    expect(rsi(rise, 14)[20]).toBe(100);
    const wave = Array.from({ length: 100 }, (_, i) => 100 + Math.sin(i / 3) * 5);
    expect(rsi(wave, 14).filter(Number.isFinite).every(v => v >= 0 && v <= 100)).toBe(true);
  });
  it("stochastics and Williams %R stay inside their ranges", () => {
    const h = rise.map(v => v + 1), l = rise.map(v => v - 1);
    const s = stochastic(h, l, rise, 14, 3, 3);
    expect(s.k.filter(Number.isFinite).every(v => v >= 0 && v <= 100)).toBe(true);
    expect(williams(h, l, rise, 14).filter(Number.isFinite).every(v => v >= -100 && v <= 0)).toBe(true);
  });
  it("ADX of a steady rise has +DI over −DI", () => {
    const a = adx(rise.map(v => v + 1), rise.map(v => v - 1), rise, 14);
    expect(a.plus[60]).toBeGreaterThan(a.minus[60]);
    expect(a.adx[60]).toBeGreaterThan(25);
  });
  it("Parabolic SAR stays under the lows of a steady rise", () => {
    const l = rise.map(v => v - 1);
    const s = psar(rise.map(v => v + 1), l, 0.02, 0.2);
    expect(s.slice(2).every((v, i) => v <= l[i + 2])).toBe(true);
  });
  it("shift moves values later or earlier and drops what falls off", () => {
    expect(shift([1, 2, 3], 1)).toEqual([NaN, 1, 2]);
    expect(shift([1, 2, 3], -1)).toEqual([2, 3, NaN]);
  });
  it("pivots come from the FX day before (日本時間 6:00 区切り)", () => {
    const day = Date.UTC(2026, 10, 23, 21, 0);
    const t = [day, day + 3_600_000, day + 86_400_000];
    const p = pivots(t, [10, 12, 11], [8, 9, 10], [9, 11, 10.5], false);
    expect(Number.isNaN(p.p[1])).toBe(true);
    expect(p.p[2]).toBeCloseTo((12 + 8 + 11) / 3);
    expect(p.r1[2]).toBeCloseTo(2 * (31 / 3) - 8);
  });
  it("swings mark a peak and a trough with k bars each side, once for a flat top, never in the last k bars", () => {
    const high = [1, 2, 5, 3, 2, 3, 4, 4, 3, 2, 9];
    const low = [0, 1, 4, 2, 0, 2, 3, 3, 2, 1, 8];
    expect(swings(high, low, 2)).toEqual({ highs: [2, 6], lows: [4] });
  });
  it("every indicator draws over a short and a long set of bars without throwing, in the catalog's order", () => {
    const t = rise.map((_, i) => Date.UTC(2026, 0, 1) + i * 3_600_000);
    const ohlc = [rise, rise.map(v => v + 1), rise.map(v => v - 1), rise];
    const all = Object.fromEntries(INDICATORS.map(d => [d.id, { on: true, p: d.params.map(q => q.value) }]));
    const lines = linesOf(t, ohlc, all, false);
    expect(lines.map(l => l.def.id)).toEqual(INDICATORS.map(d => d.id));
    for (const l of lines) for (const s of l.drawn.series) expect(s.values).toHaveLength(l.def.id === "ichimoku" && s.label.startsWith("先行") ? 80 + 25 : 80);
    expect(() => linesOf([t[0]], ohlc.map(c => c.slice(0, 1)), all, false)).not.toThrow();
  });
  it("the spread pane draws the pips given, and nothing when the bars carry no spread", () => {
    const d = INDICATORS.find(x => x.id === "spread")!;
    const on = { spread: { on: true, p: [] } };
    expect(linesOf([1, 2], [[1, 1], [1, 1], [1, 1], [1, 1]], on, false, [0.2, 3.5])[0].drawn.series).toEqual([{ label: "スプレッド(pips)", values: [0.2, 3.5], colour: "#4b5563", style: "hist" }]);
    expect(d.draw({ t: [1], o: [1], h: [1], l: [1], c: [1], daily: false }, [], { rows: {} }).series).toEqual([]);
  });
  it("ボリンジャーバンド draws the centre, the σ lines switched on and the band, each as its look says", () => {
    const c = [1, 2, 3, 4, 5, 6];
    const one = (p: number[], look?: Look) => linesOf(c, [c, c, c, c], { bb: { on: true, p, v: 2, look } }, false)[0].drawn;
    const labels = (d: ReturnType<typeof one>) => d.series.map(x => x.label);
    // As first met: the centre, ±2σ, and the band of ±2σ in blue at 10% (nothing to type, nothing at 0).
    const d0 = one([3, 1, 2, 3]);
    expect(labels(d0)).toEqual(["BB中心3", "BB+2σ", "BB−2σ"]);
    expect(d0.series.map(x => [x.colour, x.style])).toEqual([["#6b7280", "dash"], ["#2563eb", "line"], ["#2563eb", "line"]]);
    expect(d0.fills).toEqual([expect.objectContaining({ colour: "rgba(37,99,235,0.1)" })]);
    const s = stdev(c, 3)[5], m = 5;
    expect(d0.fills![0].upper[5]).toBeCloseTo(m + 2 * s);
    expect(d0.fills![0].lower[5]).toBeCloseTo(m - 2 * s);
    // Only ±1σ and ±3σ, no centre: the band is still ±2σ (it does not follow the lines).
    const d1 = one([3, 1, 2, 3], { rows: { mid: { on: false }, s1: { on: true }, s2: { on: false }, s3: { on: true } } });
    expect(labels(d1)).toEqual(["BB+1σ", "BB−1σ", "BB+3σ", "BB−3σ"]);
    expect(d1.series[2].values[5]).toBeCloseTo(m + 3 * s);
    expect(d1.fills![0].upper[5]).toBeCloseTo(m + 2 * s);
    // The band alone (every line off), and the lines alone (the band off).
    expect(labels(one([3, 1, 2, 3], { rows: { mid: { on: false }, s2: { on: false } } }))).toEqual([]);
    expect(one([3, 1, 2, 3], { rows: { mid: { on: false }, s2: { on: false } } }).fills).toHaveLength(1);
    expect(one([3, 1, 2, 3], { fill: { on: false } }).fills).toEqual([]);
    // Any multiple (1.5σ), the band bounded by another row, a colour and a kind of line of each, and the band's opacity.
    const d2 = one([3, 1.5, 2, 3], { rows: { s1: { on: true, colour: "#112233", dash: "dotted" } }, fill: { range: "s1", colour: "#ff0000", opacity: 35 } });
    expect(labels(d2)).toEqual(["BB中心3", "BB+1.5σ", "BB−1.5σ", "BB+2σ", "BB−2σ"]);
    expect(d2.series[1]).toMatchObject({ colour: "#112233", style: "dotted" });
    expect(d2.fills![0]).toMatchObject({ colour: "rgba(255,0,0,0.35)" });
    expect(d2.fills![0].upper[5]).toBeCloseTo(m + 1.5 * s);
  });
  it("the look changes what is drawn and nothing of the values (display only)", () => {
    const c = [1, 3, 2, 5, 4, 6, 8, 7];
    const values = (look?: Look) => linesOf(c, [c, c, c, c], { bb: { on: true, p: [3, 1, 2, 3], v: 2, look } }, false)[0].drawn.series.map(x => x.values);
    const base = values({ rows: { s1: { on: true }, s3: { on: true } } });
    expect(values({ rows: { s1: { on: true, colour: "#000000", dash: "dash" }, s3: { on: true, colour: "#ffffff" } }, fill: { opacity: 90, colour: "#00ff00" } })).toEqual(base);
  });
  it("a moving average draws in the colour and kind of line the look says, and keeps the catalog's look as it was", () => {
    const c = [1, 2, 3, 4, 5, 6];
    const one = (id: string, look?: Look) => linesOf(c, [c, c, c, c], { [id]: { on: true, p: [3], look } }, false)[0].drawn.series;
    expect(one("sma")).toEqual([{ label: "SMA3", values: sma(c, 3), colour: "#7c3aed", style: "line" }]);
    expect(one("sma2")[0].colour).toBe("#b45309");
    expect(one("ema")[0]).toMatchObject({ label: "EMA3", colour: "#0f766e" });
    expect(one("wma")[0]).toMatchObject({ label: "WMA3", colour: "#be185d" });
    expect(one("ema", { rows: { line: { colour: "#112233", dash: "dotted" } } })[0]).toMatchObject({ colour: "#112233", style: "dotted" });
    // The one line has no box to switch it: a kept `on: false` for it does not take the line away while the indicator is on.
    expect(one("sma", { rows: { line: { on: false } } })).toHaveLength(1);
    expect(overlayOf(JSON.stringify({ sma: { on: true, p: [5], look: { rows: { line: { on: false } } } } })).sma).toEqual({ on: true, p: [5] });
    expect(overlayOf(JSON.stringify({ sma: { on: true, p: [5], look: { rows: { line: { colour: "#abcdef" } } } } })).sma).toEqual({ on: true, p: [5], look: { rows: { line: { colour: "#abcdef" } } } });
  });
  it("一目均衡表 draws each line and the cloud as the look says, the cloud kept apart from the lines", () => {
    const c = Array.from({ length: 80 }, (_, i) => 100 + Math.sin(i / 5) * 3 + i * 0.1);
    const one = (look?: Look) => linesOf(c.map((_, i) => i), [c, c, c, c], { ichimoku: { on: true, p: [9, 26, 52], look } }, false)[0].drawn;
    const d0 = one();
    expect(d0.series.map(x => x.label)).toEqual(["転換線", "基準線", "先行1", "先行2", "遅行"]);
    expect(d0.series[4].style).toBe("dash");
    expect(d0.fills).toEqual([expect.objectContaining({ colour: "rgba(22,163,74,0.08)" })]);
    const d1 = one({ rows: { tenkan: { on: false }, chikou: { on: false }, kijun: { colour: "#000000", dash: "dotted" } }, fill: { colour: "#ff0000", opacity: 40 } });
    expect(d1.series.map(x => x.label)).toEqual(["基準線", "先行1", "先行2"]);
    expect(d1.series[0]).toMatchObject({ colour: "#000000", style: "dotted" });
    expect(d1.fills![0].colour).toBe("rgba(255,0,0,0.4)");
    expect(d1.fills![0].upper).toEqual(d0.fills![0].upper);
    // The cloud off (the lines stay), and the lines off (the cloud stays).
    expect(one({ fill: { on: false } }).fills).toEqual([]);
    const only = one({ rows: { tenkan: { on: false }, kijun: { on: false }, senkou1: { on: false }, senkou2: { on: false }, chikou: { on: false } } });
    expect(only.series).toEqual([]);
    expect(only.fills).toHaveLength(1);
    // There is no range to set for the cloud: one kept is left out.
    expect(overlayOf(JSON.stringify({ ichimoku: { on: true, p: [9, 26, 52], look: { fill: { range: "s2", opacity: 20 } } } })).ichimoku.look).toEqual({ fill: { opacity: 20 } });
  });
  it("an overlay read back from the device keeps known indicators and falls back on odd values", () => {
    expect(overlayOf(undefined)).toEqual({});
    expect(overlayOf("{")).toEqual({});
    expect(overlayOf(JSON.stringify({ sma: { on: true, p: [0] }, rsi: { on: true, p: [9] }, nope: { on: true } }))).toEqual({
      sma: { on: true, p: [20] }, rsi: { on: true, p: [9] },
    });
  });
  it("a ボリンジャーバンド kept as it was (σ, and two more σ with 0 = none) is carried over: the same lines, the same band", () => {
    const read = (p: number[]) => overlayOf(JSON.stringify({ bb: { on: true, p } })).bb;
    const shown = (o: Overlay[string]) => { const l = lookOf({ bb: o }, indicatorOf("bb")!); return ["s1", "s2", "s3"].filter(k => l.rows[k].on).map(k => `${k}=${o.p[Number(k[1])]}`).concat(`range ${l.fill!.range}`); };
    // The first σ alone (2): the one row of 2σ, and its band.
    expect(read([20, 2, 0, 0]).p).toEqual([20, 1, 2, 3]);
    expect(shown(read([20, 2, 0, 0]))).toEqual(["s2=2", "range s2"]);
    expect(read([20, 2, 0, 0]).v).toBe(2);
    // 2・3・1: all three lines, the band of the first σ (2).
    expect(shown(read([3, 2, 3, 1]))).toEqual(["s1=1", "s2=2", "s3=3", "range s2"]);
    // 2.5 (not one of 1・2・3) takes the first row left; the band is its.
    expect(shown(read([30, 2.5, 0, 0]))).toEqual(["s1=2.5", "range s1"]);
    // 1.5 and 3: 3 to its own row, 1.5 to the first left; the band is the first σ's (1.5).
    expect(shown(read([20, 1.5, 3, 0]))).toEqual(["s1=1.5", "s3=3", "range s1"]);
    // Two numbers kept (before the extra σ) and odd ones fall back to the first σ's 2 and the length 20.
    expect(read([30, 2]).p).toEqual([30, 1, 2, 3]);
    expect(read([2.5, 99, "x" as unknown as number, -1]).p).toEqual([20, 1, 2, 3]);
    // Carried over once: what is kept as the new version is read as it is.
    const now = overlayOf(JSON.stringify({ bb: { on: true, v: 2, p: [20, 1.5, 2, 3], look: { rows: { s1: { on: true, colour: "#112233", dash: "dash" }, mid: { colour: "red", dash: "wavy" } }, fill: { opacity: 50, range: "s9" } } } })).bb;
    expect(now.p).toEqual([20, 1.5, 2, 3]);
    expect(now.look).toEqual({ rows: { s1: { on: true, colour: "#112233", dash: "dash" } }, fill: { opacity: 50 } });
    expect(overlayOf(JSON.stringify(overlayOf(JSON.stringify({ bb: { on: true, p: [20, 2] } }))))).toEqual(overlayOf(JSON.stringify({ bb: { on: true, p: [20, 2] } })));
  });
});

describe("rolling extremes and deviation", () => {
  it("CCI is 0 over a run of equal prices (not ±66.67 from the running mean's drift)", () => {
    const x = [1.1, 1.3, 0.7, ...Array(30).fill(151.237)];
    const v = cci(x, x, x, 20);
    expect(v.slice(23).every(y => y === 0)).toBe(true);
    expect(cci([1, 2, 3, 4], [1, 2, 3, 4], [1, 2, 3, 4], 4)[3]).toBeCloseTo((4 - 2.5) / (0.015 * 1));
  });
  it("highest and lowest match a direct look over the window", () => {
    const x = [3, 1, 4, 1, 5, 9, 2, 6, 5, 3, 5];
    const look = (f: (...v: number[]) => number) => x.map((_, i) => i < 2 ? NaN : f(...x.slice(i - 2, i + 1)));
    expect(highest(x, 3)).toEqual(look(Math.max));
    expect(lowest(x, 3)).toEqual(look(Math.min));
  });
  it("stdev is the population deviation of the window", () => {
    expect(stdev([2, 4, 4, 4, 5, 5, 7, 9], 8)[7]).toBeCloseTo(2);
  });
  it("一目均衡表 counts the bar itself as the first: spans drawn base−1 bars ahead (past the last bar), the lagging span base−1 back", () => {
    const n = 80, t = rise.map((_, i) => i * 60_000), ohlc = [rise, rise.map(v => v + 2), rise.map(v => v - 2), rise];
    const [line] = linesOf(t, ohlc, { ichimoku: { on: true, p: [9, 26, 52] } }, false);
    const [tenkan, kijun, lead1, lead2, lag] = line.drawn.series;
    expect(tenkan.values).toHaveLength(n);
    expect(lead1.values).toHaveLength(n + 25);
    expect(lead2.values).toHaveLength(n + 25);
    expect(lag.values).toHaveLength(n);
    // Bar i's (tenkan+kijun)/2 is drawn at i+25: the 26th bar counting bar i as the first, as lag(…, 25) in QQL.
    expect(lead1.values[n + 24]).toBeCloseTo((tenkan.values[n - 1] + kijun.values[n - 1]) / 2);
    expect(lead1.values[60]).toBeCloseTo((tenkan.values[35] + kijun.values[35]) / 2);
    // 52-bar mid: the high and low of bars 0..51 drawn at 51+25.
    expect(lead2.values[76]).toBeCloseTo((Math.max(...ohlc[1].slice(0, 52)) + Math.min(...ohlc[2].slice(0, 52))) / 2);
    expect(Number.isNaN(lead2.values[75])).toBe(true);
    // The lagging span: today's close drawn 25 bars back.
    expect(lag.values[n - 26]).toBe(rise[n - 1]);
    expect(Number.isNaN(lag.values[n - 25])).toBe(true);
    // 転換線 9 and 基準線 26 are the mids of their windows, the bar itself included.
    expect(tenkan.values[8]).toBeCloseTo((rise[8] + 2 + rise[0] - 2) / 2);
    expect(Number.isNaN(tenkan.values[7])).toBe(true);
    expect(kijun.values[25]).toBeCloseTo((rise[25] + 2 + rise[0] - 2) / 2);
    expect(line.drawn.fills![0].upper).toHaveLength(n + 25);
  });
});
