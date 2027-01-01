import { barsGate } from "./barsGate";
import FxOrderButtons, { FxOrderDesk, useFxTrading, useOrderSettings } from "./FxOrderTicket";
import { trailOf, type StopBars, type Trail } from "./fxStopWays";
import { Fragment, memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import type { ReactNode } from "react";
import { tone, useResolvedTheme } from "./theme";
import { ApiError, fxViewApi, qqlApi, strategyApi, type FxBarColumns, type FxCall, type FxFill, type FxLive, type FxQuote, type FxPairRow, type FxPosition, type FxWatchRow, type FxWatched, type StrategyVersion, type TicksHeld } from "./api";
import { TERM, Term } from "./Term";
import { keyOf, plural, t, useLang } from "./i18n";
import { localeOf, num } from "./i18n/fmt";
import { tn } from "./i18n/nodes";
import { FX_AI } from "./fxViewAi";
import { DASHES, INDICATORS, linesOf, lookOf, overlayOf, paramsOf, type Dash, type IndicatorDef, type Lines, type Look, type Overlay, type Series } from "./indicators";
import { useShowcase, useSynthetic } from "./showcase";
import { isPublicDemo, usePublicDemo } from "./publicDemo";
import { useLives } from "./fxStream";
import { holdOverscroll, releaseOverscroll } from "./chartWindow";
import { LabelRoom } from "./chartLabels";
import { AutoCell, unmarkFacts } from "./FxAutoMark";
import { LedgerBand, LedgerContext, outsideSaid, useAutoLedger, useHeldOutside, useLedgerFacts, type HeldOutside, type OutsideSaid } from "./FxLedger";
import { SkipsList } from "./FxSkips";
import { ExitRow, ExitUnsettledContext, UnsettledBand, UnsettledContext, UnsettledRow, exitsFor, unsettledFor, useExitUnsettledList, useUnsettledFacts, useUnsettledList } from "./FxUnsettled";
import { useScreenHandle } from "./screenBridge";
import { offerFxTrading } from "./fxAiSeat";
import { fxBarsView, jstMinute } from "./screenView";
import { FAMILIES, type ShapeFamily, bookWay, dowOf, familyFirsts, levelsOf, trendName, wayGlyph, type Dow, type Level, bundleOf, shapeLinesOf, nextOf, splitCandidates, stageName, candidatePoints, readShapes, shapeName, shapesPath, wideKOf, runName, runGlyph, type ShapeSegment, type ShapeBranch, type ShapeCandidate, type ShapeLine, type Shapes } from "./fxShapes";
import {
  DAY, FIRST_SPAN, FRAMES, FX_FRAMES, MINUTE, RANGES, RANGE_NAMES, SECOND_FRAMES, ago, autoFrame, isSecondFrame, secondsOf, miniSpan, tradedFrame, tradedFrameWithSeconds, blankBars, rightPad, covers, cutShown, KEEP, frameOf, join, jstText, lastBarsFrom, markRoom, pairNumbers, PICK_KEY, assetOfPair, fxMarket, sideOf, closeBefore, sortRows, tradeMarks, wanted, callsBeside, trialWithoutCall,
  type ChartFrameId, type FrameId, type Kept, type Side, type SortKey, type TradeMark,
  SPREAD_FULL, spreadFaint, tradeSummary, trialTotals, summaryText, faintOf, closeSpread,
} from "./fxViewLogic";
import { priceText } from "./cryptoDigits";
import "./qql.css";
import "./fx-view.css";

const SORT = "qrp.fx-view.sort";
const PICK = PICK_KEY;
const LAYOUT = "qrp.fx-view.layout";
/**
 * The price drawn (remembered on this device). The middle by default: around 5–7 JST (New York's close) the spread widens to
 * 8–20 pips and only the BID falls (measured over 3 years, 2026-11-28), so a BID chart drops there each day while
 * the middle hardly moves. The shapes and the list's 前日比 are counted on the middle too.
 */
const SIDE = "qrp.fx-view.side";
/** The window width from which the upper charts are on until the person turns them off (below it, off until turned on). */
export const UPPER_WIDE = 1400;
const OVERLAY_KEY = "qrp.fx-view.overlay";
const UPPER = "qrp.fx-view.upper";
const read = (key: string) => { try { return localStorage.getItem(key) ?? undefined; } catch { return undefined; } };
const write = (key: string, value: string) => { try { localStorage.setItem(key, value); } catch { /* this page only */ } };

/** How a bar is drawn on every FX chart of this device: a candle, or a box from the high to the low with the open and the close as dividers in it. */
export type BarShape = "candle" | "box";
const BARS_KEY = "qrp.fx-view.bars";
let barShape: BarShape = read(BARS_KEY) === "box" ? "box" : "candle";
const barShapeSeen = new Set<() => void>();
const setBarShape = (shape: BarShape) => { barShape = shape; write(BARS_KEY, shape); barShapeSeen.forEach(f => f()); };
const useBarShape = () => useSyncExternalStore(f => { barShapeSeen.add(f); return () => { barShapeSeen.delete(f); }; }, () => barShape);

/**
 * One bar at x. A candle: the wick, and the body hollow when the close is not lower, filled when it is. A box: the high-to-low range
 * as a pale box, the open a divider on its left half and the close one on its right half, so the way it went reads without a colour
 * (candles are blue both ways). Too narrow for a body, both are the wick alone.
 */
/** The faint ground behind the bars made from the live rates (the candles' blue, very pale). */
const LIVE_GROUND = "rgba(49,92,155,.07)";
/** The legend tells of the faint bars once a bar in view is this faint (a 3-pip spread), so a calm span does not list it. */
const SPREAD_SEEN = faintOf(3);

export function drawBar(g: CanvasRenderingContext2D, shape: BarShape, x: number, y: (v: number) => number, o: number, h: number, l: number, c: number,
  body: number, colour: string, hollow: boolean) {
  g.strokeStyle = tone(colour); g.fillStyle = tone(colour);
  if (shape === "box" && body > 2) {
    // A box reads by its dividers, so it takes a little more of the slot than a candle's body, leaving a gap to the next box.
    body = Math.min(24, body * 1.15);
    const left = Math.round(x - body / 2) + .5, w = Math.max(1, Math.round(body) - 1), top = Math.round(y(h)) + .5, tall = Math.max(1, Math.round(y(l) - y(h)));
    const faint = g.globalAlpha; // the bar's own faintness (its spread), kept for the outline and the dividers
    g.globalAlpha = faint * .14; g.fillRect(left, top, w, tall); g.globalAlpha = faint;
    g.strokeRect(left, top, w, tall);
    const yo = Math.round(y(o)), yc = Math.round(y(c));
    g.lineWidth = 2;
    g.beginPath(); g.moveTo(left, yo); g.lineTo(x, yo); g.moveTo(x, yc); g.lineTo(left + w, yc); g.stroke();
    g.lineWidth = 1;
    return;
  }
  g.beginPath(); g.moveTo(x, y(h)); g.lineTo(x, y(l)); g.stroke();
  const top = y(Math.max(o, c)), tall = Math.max(1, Math.abs(y(o) - y(c)));
  if (hollow && body > 2) { g.fillStyle = tone("#fff"); g.fillRect(x - body / 2, top, body, tall); g.strokeRect(x - body / 2, top, body, tall); g.fillStyle = tone(colour); }
  else g.fillRect(x - body / 2, top, body, tall);
}
const messageOf = (e: unknown) => e instanceof Error ? e.message : String(e);
/** The names the made-up pairs are shown under (runtime.md 1.6.2: XTS_JPY as DIG/JPY), from the list read. */
const SHOWN_AS = new Map<string, string>();
const pairText = (pair: string) => SHOWN_AS.get(pair) ?? pair.replace("_", "/");
/** The made-up pairs: invented prices beside the real pairs, which run on a weekend too. */
const MADE_UP = new Set<string>();
function learnMadeUp(rows: FxPairRow[]) {
  for (const r of rows) if (r.synthetic) { MADE_UP.add(r.pair); if (r.shown_as) SHOWN_AS.set(r.pair, r.shown_as); }
}
/** What is said of a made-up pair in the place of the order buttons (its orders, trials and calls are a later step, 2026-12-19). */
const digits = (pip: number) => pip >= 0.01 ? 3 : 5;

/** `/fx`: every currency pair of the table, sortable, and the chart of the one picked (design 2026-11-25-minute-view, 段1). */
export default function FxView() {
  useLang();
  const showcase = useShowcase();
  const synthetic = useSynthetic();
  // The public demo holds the made-up pair alone (runtime.md 1.6.3): its bars are made up, and the pairs without bars are not listed.
  const publicDemo = usePublicDemo();
  const [rows, setRows] = useState<FxPairRow[]>();
  const [error, setError] = useState("");
  const [now, setNow] = useState(() => Date.now());
  // Unsorted, the pairs stay in the table's order (USD/JPY first); a heading sorts them and is remembered on this device.
  const [sort, setSort] = useState<{ key: SortKey; ascending: boolean } | undefined>(() => {
    const [key, dir] = (read(SORT) ?? "").split(":");
    return ["pair", "mid", "change", "spread", "last"].includes(key) ? { key: key as SortKey, ascending: dir !== "desc" } : undefined;
  });
  const [pick, setPick] = useState<string | undefined>(() => read(PICK));
  const waiting = useRef(false);
  // The fast re-read below stops after this many tries (3 s each, a minute), so a take-in that fails does not keep asking for ever.
  const tries = useRef(0);
  const [gaveUp, setGaveUp] = useState(false);
  // 段3: the Strategies bound to each pair (up to four, in the order bound) and their signals, kept by the Service.
  const [watch, setWatch] = useState<Record<string, FxWatchRow[]>>({});
  // Whether the bound Strategies were asked for once (answered or failed): until then "no Strategy is bound" is not known, and the AI's wait for the Strategy laid over does not end.
  const [watchRead, setWatchRead] = useState(false);
  // Read again every 20 s while the page is in view, so a call written down after a new bar shows in the list and on the chart.
  useEffect(() => {
    const ask = new AbortController();
    const read = () => { if (document.visibilityState !== "hidden") fxViewApi.watch(ask.signal).then(r => { setWatch(boundOf(r)); setWatchRead(true); }, () => { if (!ask.signal.aborted) setWatchRead(true); }); };
    read();
    const every = setInterval(read, 20_000);
    return () => { ask.abort(); clearInterval(every); };
  }, []);
  useEffect(() => {
    const ask = new AbortController();
    let first = true;
    const list = () => {
      // No read time on the screen (2026-11-28, it changed at every read and flickered). The first look takes the menu's read when it is fresh.
      (first ? fxViewApi.recentPairs : fxViewApi.pairs)(ask.signal).then(r => {
        learnMadeUp(r.pairs);
        // The public demo: the made-up pair first, and only the pairs with bars (検証 2026-12-22: 14 real pairs without
        // bars above it, the made-up one last).
        const pairs = isPublicDemo() ? [...r.pairs.filter(x => x.synthetic), ...r.pairs.filter(x => !x.synthetic && x.held)] : r.pairs;
        setRows(pairs);
        // A list that came after a failed one clears the warning (a one-time 500 left it red for good).
        setError("");
        setPick(p => p && pairs.some(x => x.pair === p) ? p : (pairs.find(x => x.held)?.pair ?? pairs[0]?.pair));
      }, e => { if (!ask.signal.aborted) setError(messageOf(e)); });
    };
    list();
    first = false;
    // The list again every minute: the last minute taken in moves on (the official bars every 15 minutes or so), and the chart's
    // faint ground of the bars not taken in yet ends there.
    const again = setInterval(list, 60_000);
    // While the made-up bars of a first start are being made (no pair has bars yet) the list is read again every 3 s, so the note below goes by itself.
    const soon = setInterval(() => {
      if (!waiting.current) return;
      if (tries.current >= 20) { setGaveUp(true); return; }
      tries.current += 1;
      list();
    }, 3_000);
    const tick = setInterval(() => setNow(Date.now()), 30_000);
    return () => { ask.abort(); clearInterval(tick); clearInterval(again); clearInterval(soon); };
  }, []);
  const by = (key: SortKey) => {
    const next = { key, ascending: sort?.key === key ? !sort.ascending : true };
    setSort(next);
    write(SORT, `${key}:${next.ascending ? "asc" : "desc"}`);
  };
  const choose = (pair: string) => { setPick(pair); write(PICK, pair); };
  // A pair picked in the list brings its chart into view when the chart's top is out of it (below 1200px the
  // list is under the chart, and the chart changed out of sight).
  const chartAt = useRef<HTMLDivElement>(null);
  const showChart = () => {
    const at = chartAt.current;
    if (!at || at.getBoundingClientRect().top >= 0) return;
    const still = typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
    at.scrollIntoView?.({ block: "start", behavior: still ? "auto" : "smooth" });
  };
  // 並べる: the picked pair large and every other pair with bars small, all following the large one's frame and span.
  const [layout, setLayout] = useState<"one" | "grid">(() => read(LAYOUT) === "grid" ? "grid" : "one");
  const pickLayout = (l: "one" | "grid") => { setLayout(l); write(LAYOUT, l); };
  const [overlay, setOverlayState] = useState<Overlay>(() => overlayOf(read(OVERLAY_KEY)));
  // Kept the same across redraws, so the open fold of the lines (OverlayTools, memo) is not drawn again on every quote.
  const setOverlay = useCallback((o: Overlay) => { setOverlayState(o); write(OVERLAY_KEY, JSON.stringify(o)); }, []);
  const [view, setView] = useState<View>();
  // The latest quotes (GMO's ticker through the Service), every 2 s while the page is in view; the ticks seen since the page opened make the forming bar.
  const ticks = useRef(new Map<string, FxQuote[]>());
  // While the live minutes are pushed, their last rate is the quote: the ticker is not read.
  const pushing = useRef(false);
  const [quotes, setQuotes] = useState<{ at: Record<string, FxQuote>; ms: number }>();
  // While the market is closed (the Service says so): when it opens next. The last rates kept are not taken as quotes, so nothing is sent on them.
  const [closed, setClosed] = useState<{ opens?: number }>();
  useEffect(() => {
    let stop = false, idle = 0;
    const ask = new AbortController();
    const poll = () => {
      // Without quotes (no provider yet, e.g. just after the Service started, or the market closed), ask again only every 30 s.
      if (stop || pushing.current || document.visibilityState === "hidden" || (idle > 0 && idle++ % 15 !== 0)) return;
      fxViewApi.ticker(ask.signal).then(r => {
        // While closed, the made-up pair still runs (it has no closing hours, runtime.md 1.6.2): its row alone is taken as a quote.
        const running = r.closed ? r.pairs.filter(q => q.synthetic) : r.pairs;
        if (r.closed) { setClosed({ opens: r.opens_at }); if (running.length === 0) { idle = 1; setQuotes(undefined); return; } }
        else setClosed(undefined);
        idle = 0;
        const at: Record<string, FxQuote> = {};
        for (const q of running) {
          at[q.pair] = q;
          const seen = ticks.current.get(q.pair) ?? [];
          if (seen.at(-1)?.t !== q.t) { seen.push(q); if (seen.length > 5000) seen.splice(0, seen.length - 5000); }
          ticks.current.set(q.pair, seen);
        }
        setQuotes({ at, ms: r.elapsed_ms });
      }, e => { if (e instanceof ApiError && e.code === "FX_QUOTES_UNAVAILABLE") idle = 1; });
    };
    poll();
    const every = setInterval(poll, 2000);
    return () => { stop = true; ask.abort(); clearInterval(every); };
  }, []);
  // The minutes the Service makes from the live rates, for the pairs on screen: pushed, or read every 2 s.
  // Every pair with bars, in both layouts: the list's last bar, delay and rate follow the live minutes too (one connection for all).
  const onScreen = !rows ? "" : rows.filter(r => r.held).map(r => r.pair).join(",");
  const liveState = useLives(onScreen);
  const sorted = useMemo(() => !rows ? [] : sort ? sortRows(rows, sort.key, sort.ascending, liveState.lives) : rows, [rows, sort, liveState.lives]);
  const lives = liveState.lives ? { at: liveState.lives, ms: liveState.ms } : undefined;
  pushing.current = liveState.way === "push";
  // The pushed rates are kept with the ticker's (the ticker is not read meanwhile): the bars of seconds after the last one read are
  // made of them (liveBars), one each width, not of the live minutes (the user 2026-12-16: 秒足なんか遅れはありますね).
  useEffect(() => {
    for (const [pair, live] of Object.entries(liveState.lives ?? {})) {
      const last = live.last;
      if (!last) continue;
      const seen = ticks.current.get(pair) ?? [];
      if (seen.length > 0 && seen.at(-1)!.t >= last.t) continue;
      seen.push({ pair, bid: last.bid, ask: last.ask, t: last.t });
      if (seen.length > 5000) seen.splice(0, seen.length - 5000);
      ticks.current.set(pair, seen);
    }
  }, [liveState.lives]);
  const quoteOf = (pair: string): Quote | undefined => {
    // While closed, the live minutes' last rate is not the quote either (2026-11-28: on a Saturday the last rate kept
    // drew a forming bar after the last bar, 「うちリアルタイム1本」 and 「足の空き 7時間」). The bars taken in are the chart.
    if (closed && !MADE_UP.has(pair)) return undefined;
    const live = lives?.at[pair];
    const fromLive = live?.last ? { pair, bid: live.last.bid, ask: live.last.ask, t: live.last.t } : undefined;
    const q = quotes?.at[pair];
    const now = fromLive && (!q || fromLive.t >= q.t) ? fromLive : q;
    return now ? { now, seen: ticks.current.get(pair) ?? [], live } : undefined;
  };
  const header = (key: SortKey, label: string) => <th aria-sort={sort?.key === key ? (sort.ascending ? "ascending" : "descending") : "none"}>
    <button type="button" className="link-button" onClick={() => by(key)}>{label}{sort?.key === key ? (sort.ascending ? " ▲" : " ▼") : ""}</button>
  </th>;
  const picked = rows?.find(r => r.pair === pick);
  // No pair with bars yet (a first start, or a demo without FX): one note in place of the list, without the closing line or the
  // source of the bars, which are of bars there are not.
  const none = rows !== undefined && !rows.some(r => r.held);
  // The synthetic data of the install makes its bars in the first seconds after a start, and nothing is connected for them (the public demo has its own).
  const making = none && synthetic && !publicDemo && !gaveUp;
  // The made-up pair (DIG/JPY) beside real ones: the line of where the prices come from names it, so that it does not say GMO Coin for it.
  const madeUp = (rows ?? []).filter(r => r.synthetic);
  waiting.current = making;
  // Under the chart, as the crypto screen's: shown above it, the note would push the chart down by its own height when it appears.
  const lostNote = liveState.lost ? <p role="status" className="muted fx-view-note">{t("fxv.lost")}</p> : null;
  // Entries whose result is not known, for the accounts the bindings order for: said over the screen and in the row of the binding.
  const unsettled = useUnsettledFacts(watch);
  const ledger = useLedgerFacts(watch, publicDemo);
  return <UnsettledContext.Provider value={unsettled.entries}><ExitUnsettledContext.Provider value={unsettled.exits}><LedgerContext.Provider value={ledger.context}><section className="fx-view">
    {/* The title, its line and the layout on one row, so the chart starts higher. */}
    <div className="fx-view-head">
      <h1>{t("fxv.title")}</h1>
      {/* While closed, the closing line takes the place of the first sentence, so the head stays on one row. */}
      <p className="muted">{none || !closed ? t("fxv.lead") : t("fxv.closed", { opens: closed.opens ? t("fxv.closed.opens", { at: opensText(closed.opens) }) : "" })}{closed && !none ? (rows ?? []).filter(r => r.synthetic).map(r => t("fxv.closed.moving", { pair: pairText(r.pair) })).join("") : ""}{none ? "" : showcase ? t("fxv.src.showcase") : synthetic || publicDemo || (madeUp.length > 0 && madeUp.length === rows?.length) ? t("fxv.src.synthetic") : madeUp.length > 0 ? t("fxv.src.mixed", { pairs: madeUp.map(r => pairText(r.pair)).join(t("varyf.sep")) }) : t("fxv.src.gmo")}</p>
      {rows && !none && <div role="group" aria-label={t("fxv.layout.aria")} className="fx-view-segment fx-view-layout-pick">
        <button type="button" aria-pressed={layout === "one"} onClick={() => pickLayout("one")}>{t("fxv.layout.one")}</button>
        <button type="button" aria-pressed={layout === "grid"} onClick={() => pickLayout("grid")}>{t("fxv.layout.grid")}</button>
      </div>}
    </div>
    <UnsettledBand pairText={pairText} />
    <LedgerBand facts={ledger.facts} refresh={ledger.refresh} marked={ledger.marked} />
    <SkipsList skips={unsettled.skips} pairText={pairText} />
    {error && <p role="alert">{error}</p>}
    {!rows && !error && <p className="muted">{t("fxv.loading")}</p>}
    {making && <p role="status" className="fx-view-none">{t("fxv.making")}</p>}
    {none && gaveUp && synthetic && !publicDemo && <p role="status" className="fx-view-none">{t("fxv.gaveUp")}</p>}
    {none && !making && !(gaveUp && synthetic && !publicDemo) && <p role="status" className="fx-view-none">{tn("fxv.none", { providers: <a href="/setup#setup-providers">{t("fxv.none.providers")}</a>, pairs: <a href="/setup#setup-fx-follow">{t("fxv.none.pairs")}</a> })}</p>}
    {rows && !none && layout === "grid" && <Grid lostNote={lostNote} rows={rows} picked={picked} choose={choose} watch={watch} watchRead={watchRead} setWatch={setWatch} overlay={overlay} setOverlay={setOverlay} view={view} setView={setView} quoteOf={quoteOf} liveOf={pair => liveState.lives?.[pair]} quoteMs={quotes?.ms} liveMs={lives?.ms} liveWay={liveState.way} liveEvents={liveState.events} />}
    {rows && !none && layout === "one" && <div className="fx-view-layout">
      <div className="fx-view-list table-scroll">
        <table className="qql-table" aria-label={t("fxv.table.aria")}>
          <thead><tr>{header("pair", t("fxv.col.pair"))}{header("mid", t("fxv.col.mid"))}{header("change", t("fxv.col.change"))}{header("spread", t("fxv.col.spread"))}{header("last", t("fxv.col.last"))}<th>{t("fxv.col.delay")}</th>{!publicDemo && <th>{t("fxv.col.signal")}</th>}</tr></thead>
          <tbody>{sorted.map(r => {
            const n = pairNumbers(r, liveState.lives?.[r.pair]);
            const d = digits(r.pip_size);
            return <tr key={r.pair} aria-selected={r.pair === pick} className={r.pair === pick ? "fx-view-picked" : undefined}>
              <td><button type="button" className="link-button" aria-pressed={r.pair === pick} onClick={() => { choose(r.pair); showChart(); }}>{pairText(r.pair)}</button>
                {r.synthetic && <small className="fx-made-up" title={t("fxv.madeUp.title")}>{t("fxv.madeUp.tag")}</small>}</td>
              {!r.held ? <td colSpan={5} className="muted">{t("fxv.nobars")}</td> : <>
                <td className="num">{n.mid === null ? "—" : n.mid.toFixed(d)}</td>
                <td className={`num ${n.change === null ? "" : n.change > 0 ? "fx-up" : n.change < 0 ? "fx-down" : ""}`}>{n.change === null ? "—" : `${n.change > 0 ? "+" : ""}${n.change.toFixed(1)} pips`}</td>
                <td className="num">{n.spread === null ? "—" : `${n.spread.toFixed(1)} pips`}</td>
                <td className="num">{n.lastT === null ? "—" : jstText(n.lastT).slice(5)}</td>
                <td>{n.lastT === null ? "—" : ago(now - (n.lastT + MINUTE))}</td>
              </>}
              {/* The public demo binds nothing: no column of signals. */}
              {!publicDemo && <td className="fx-view-call">{((t: string) => { const at = t.indexOf(" "); return at < 0 ? [t] : [t.slice(0, at), t.slice(at + 1)]; })(watchText(watch[r.pair])).map((w, i) => <span key={i}>{w}</span>)}</td>}
            </tr>;
          })}</tbody>
        </table>
        <p className="muted fx-view-note">{t("fxv.table.note")}</p>
      </div>
      <div className="fx-view-chart" ref={chartAt}>
        {picked?.held ? <PairChart key={picked.pair} row={picked} watch={watch[picked.pair]} watchRead={watchRead} setWatch={setWatch} overlay={overlay} setOverlay={setOverlay} quote={quoteOf(picked.pair)} live={liveState.lives?.[picked.pair]} /> : picked ? <p className="muted">{tn("fxv.nobars.pair", { pair: pairText(picked.pair), providers: <a href="/setup#setup-providers">{t("fxv.none.providers")}</a> })}</p> : null}
        {lostNote}
      </div>
    </div>}
  </section></LedgerContext.Provider></ExitUnsettledContext.Provider></UnsettledContext.Provider>;
}

type Timing = { server: number; total: number; bars: number; draw?: number; /** Bars drawn (not read). */ shown?: number; /** Working out the lines laid over (ms). */ calc?: number };
/** What the large chart shows, which the small ones follow. */
type View = { frame: FrameId; from: number; to: number; side: Side };
/** "N bars" in the language (one bar reads in the singular). */
const barsText = (n: number) => plural(n, { one: t("fxv.bars.one"), other: t("fxv.bars") }, { n: num(n) });
/** When the market opens next, in Japan time ("12/1(月) 7:00"). */
export function opensText(at: number): string {
  const d = new Date(at + 9 * 3600_000);
  const day = new Intl.DateTimeFormat(localeOf(), { weekday: "short", timeZone: "UTC" }).format(d);
  return t("fxv.opens", { date: `${d.getUTCMonth() + 1}/${d.getUTCDate()}`, day, time: `${d.getUTCHours()}:${String(d.getUTCMinutes()).padStart(2, "0")}` });
}

/** A pair's latest quote and the quotes seen since the page opened. */
export type Quote = { now: FxQuote; seen: FxQuote[]; live?: FxLive };

/** The chart of one pair: the frame chosen by the span (自動) or by hand, the range buttons, the wheel, the drag and the pinch. */
function PairChart({ row, watch, watchRead, setWatch, overlay, setOverlay, onView, onTiming, quote, live }: {
  quote?: Quote;
  /** The pair's live minutes, read as the list reads them (its end the same as the list's, also while closed). */
  live?: FxLive;
  row: FxPairRow; watch?: FxWatchRow[]; watchRead: boolean; setWatch: (w: Record<string, FxWatchRow[]>) => void;
  overlay: Overlay; setOverlay: (o: Overlay) => void;
  /** The frame, span and side shown, for the small charts laid out beside it. */
  onView?: (v: View) => void;
  /** The last read and drawing, for the load line of the laid-out charts. */
  onTiming?: (t: Timing) => void;
}) {
  const lang = useLang();
  const held = row.held!;
  // The synthetic data of the install: no order on invented prices (design 2026-12-16-bench-synth-fx §9.3, orders are a later step).
  const synthetic = useSynthetic();
  // The made-up pair (runtime.md 1.6.2): no order, trial, binding or call on it yet; its chart carries the word 合成.
  const madeUp = row.synthetic === true;
  // The newest finished bar: the bars taken in, or the minutes made of the live rates.
  const lastT = pairNumbers(row, live ?? quote?.live).lastT;
  const end = endOf(row, quote, live);
  // The rates written down (qql.md 2.9f), for the bars of seconds made of them.
  const ticks = useTicksHeld(row.pair, fxViewApi.ticksHeld);
  const [picked, setMode] = useState<"auto" | ChartFrameId>("auto");
  // A second frame picked while the rates written down could be read, and no longer can: 自動.
  const mode = !ticks && picked !== "auto" && isSecondFrame(picked) ? "auto" : picked;
  const [side, setSideState] = useState<Side>(() => { const v = read(SIDE); return v === "bid" || v === "ask" ? v : "mid"; });
  const setSide = (v: Side) => { setSideState(v); write(SIDE, v); };
  const bars = useBarShape();
  // 上位足: the longer frames over the main chart (remembered on this device; on unless turned off).
  // Off by default on a narrow window (a phone, or a narrow laptop window), so the main chart comes first.
  const [upper, setUpperState] = useState(() => { const v = read(UPPER); return v === undefined ? typeof window === "undefined" || window.innerWidth >= UPPER_WIDE : v !== "off"; });
  const setUpper = (on: boolean) => { setUpperState(on); write(UPPER, on ? "on" : "off"); };
  // How high the row of the higher frames was drawn last: the frame that has none above it keeps that room (a zoom that brings the row back does not move the chart).
  const upperRow = useRef<HTMLDivElement>(null);
  const [upperHeight, setUpperHeight] = useState(131);
  useLayoutEffect(() => {
    const h = upperRow.current?.offsetHeight;
    if (h && h !== upperHeight) setUpperHeight(h);
  });
  const frameFor = (length: number): ChartFrameId => mode === "auto" ? autoFrame(length) : mode;
  // The latest bars first (in 1-minute bars), with RIGHT_BARS empty on the right.
  const [span, setSpanState] = useState(() => initialSpan(held.first_day, end, FIRST_SPAN, autoFrame));
  // Every move but a pan lets 自動 pick the frame again (below).
  const motion = useRef<"pan" | "zoom" | undefined>(undefined);
  type Span = { from: number; to: number };
  const setSpan = useCallback((s: Span | ((was: Span) => Span), how?: "pan" | "zoom") => { motion.current = how; setSpanState(s); }, []);
  // While the latest bar is in view, the span moves on with the live minutes (the candles keep their width, as long charts do);
  // moved back to the past, it stays where it was put.
  // The furthest end seen is kept: when the live minutes drop for a while (the Service restarted) the end falls back to the last
  // minute taken in, and coming back it must move the span on only by what is new, not by the whole fall (2026-11-27).
  // (The span follows `viewEnd` below: `end`, or with bars of seconds the slot of the time now.)
  const lastEnd = useRef(end);
  // 自動 picks the frame by the bars in the span, not by its length in time: a pan moves by bars, so a night or a weekend
  // coming into the span lengthens it in time, and the frame picked by time flipped to a longer one mid-swipe (the bars of the frame
  // before drawn stretched until the new ones came: it looked as a zoom, 2026-11-28 the user: スクロールの体感がちょっと良くない).
  // So the frame follows the traded time in the span (the hours with bars), kept as the span moves: a pan keeps it (the same
  // bars' count), a zoom scales it, and any other move (a range button, 最新へ) starts it again from the calendar span (5/7 of it).
  const autoKept = useRef<{ length: number; traded: number }>(undefined);
  const length = span.to - span.from;
  if (!autoKept.current || autoKept.current.length !== length) {
    const was = autoKept.current, how = motion.current;
    autoKept.current = { length, traded: !was || !how ? length * 5 / 7 : how === "pan" ? was.traded : was.traded * length / was.length };
    motion.current = undefined;
  }
  // 自動 goes to bars of seconds only over the rates written down (the whole span after the first of them), zoomed in under an hour.
  const inTicks = ticks !== undefined && span.from >= ticks.first;
  const frame: ChartFrameId = mode === "auto" ? inTicks ? tradedFrameWithSeconds(autoKept.current.traded) : tradedFrame(autoKept.current.traded) : mode;
  // With bars of seconds the right end is the bar of the time now, moved on each width (2026-12-17, the user: 1秒ごとにずれてって欲しい):
  // `end` is the end of the minute being made, so the bars of seconds filled it in place and the span moved once a minute.
  const viewEnd = useSecondsEnd(end, frame, quote?.now.t);
  const seconds0 = isSecondFrame(frame);
  const wasSeconds = useRef(seconds0);
  useEffect(() => {
    const was = lastEnd.current, d = viewEnd - was;
    if (d <= 0) return;
    lastEnd.current = viewEnd;
    setSpan(s => s.to >= was ? { from: s.from + d, to: s.to + d } : s);
  }, [viewEnd]);
  // A change of frame keeps RIGHT_BARS of the new frame empty on the right while the latest bar is in view (the room grows with a
  // longer frame, so the automatic frame does not flip back).
  useEffect(() => {
    // Into or out of bars of seconds the right end itself changes (the slot now, or the end of the minute): the span is set to it.
    const across = wasSeconds.current !== seconds0;
    wasSeconds.current = seconds0;
    if (across) { const was = lastEnd.current; lastEnd.current = viewEnd; setSpan(s => s.to >= Math.min(was, viewEnd) ? { from: s.from, to: viewEnd + rightPad(frame) } : s, "zoom"); return; }
    setSpan(s => s.to >= lastEnd.current ? { from: s.from, to: lastEnd.current + rightPad(frame) } : s, "zoom");
  }, [frame]);
  // The gaps of the bars of seconds read (where no rate came), drawn as the dashed lines the crypto maintenance is.
  const gaps = useRef(new Map<string, [number, number]>());
  const readBars: BarsRead = useCallback((pair, f, from, to, signal) => isSecondFrame(f)
    ? fxViewApi.secondBars(pair, secondsOf(f), from, to, signal).then(r => { for (const g of r.gaps ?? []) gaps.current.set(`${g[0]}`, g); return r; })
    : fxViewApi.bars(pair, f, from, to, signal), []);
  // The bars of seconds begin where the rates written down do: none are read before.
  const barsFirst = isSecondFrame(frame) && ticks ? ticks.first : held.first_day;
  const { kept, keptFrame: drawnFrame, version, error, loading, timing, setTiming, cut, unlogged, pending } = useBars(row.pair, frame, span, barsFirst, end, readBars);
  const seconds = isSecondFrame(drawnFrame);
  // What follows the frame of the minute bars and longer (the upper charts, the shapes, the order's stop) takes a minute while seconds are drawn.
  const keptFrame: FrameId = isSecondFrame(drawnFrame) ? "m1" : drawnFrame;
  const gapLines = useMemo(() => seconds ? [...gaps.current.values()].map(([from, to]) => ({ from, to })) : undefined, [seconds, version]);
  // The frame wanted and the frame drawn as they are now, for an action of the AI waiting for the new bars (set_frame, set_range).
  const overlaySettled = useRef<() => boolean>(() => true);
  const barsNow = useRef({ frame, keptFrame: drawnFrame, error });
  barsNow.current = { frame, keptFrame: drawnFrame, error };
  const barsSettled = () => (barsNow.current.error !== "" || (!pending.current && barsNow.current.keptFrame === barsNow.current.frame)) && overlaySettled.current();
  // The view, told at most once a frame: it re-renders the whole screen (the small charts follow it), and a drag or a trackpad
  // sends more moves than frames (2026-11-29, スクロールでガクガク). The latest one is told when the frame comes.
  const viewNow = useRef<View | undefined>(undefined);
  const viewFrame = useRef<number | undefined>(undefined);
  useEffect(() => {
    // The small charts laid out beside it read no rates written down: 1-minute bars while seconds are drawn.
    viewNow.current = { frame: isSecondFrame(frame) ? "m1" : frame, ...miniSpan(isSecondFrame(frame), span.from, span.to), side };
    if (viewFrame.current !== undefined || !onView) return;
    if (typeof requestAnimationFrame !== "function") { onView(viewNow.current); return; }
    viewFrame.current = requestAnimationFrame(() => { viewFrame.current = undefined; if (viewNow.current) onView(viewNow.current); });
  }, [frame, span.from, span.to, side]);
  // (StrictMode mounts twice: a frame given back is forgotten, so the next mount asks again.)
  useEffect(() => () => { if (viewFrame.current !== undefined) { cancelAnimationFrame(viewFrame.current); viewFrame.current = undefined; } }, []);

  // 段2: one FX Strategy of this pair (or of no pair: it trades any) laid over the bars, its trades of the last year as marks (remembered on this device, nothing saved).
  const [choices, setChoices] = useState<StrategyVersion[]>([]);
  // Whether the Strategies offered were read (an action of the AI answers the screen only after: 12-09 本番, strategy and calls empty).
  // The Strategies are read once the screen has drawn them: set with the list in one render, and read through a ref by the AI's wait (`overlaySettled`). A flag set
  // when the list answered, before the render, said "read" while no Strategy was drawn yet, so an answer could leave with the Strategy laid over missing its trial.
  const [choicesRead, setChoicesRead] = useState(false);
  const choicesReadNow = useRef(false);
  choicesReadNow.current = choicesRead;
  const watchReadNow = useRef(false);
  watchReadNow.current = watchRead;
  // Every version of those Strategies, for the one bound to the pair (its calls are judged by that version, not the newest).
  const [versions, setVersions] = useState<Record<string, StrategyVersion[]>>({});
  const strategyKey = `qrp.fx-view.strategy.${row.pair}`;
  const bindings = watch ?? [];
  // The Strategy this device last showed; otherwise the first bound to the pair.
  const [strategyId, setStrategyId] = useState<string | undefined>(() => read(strategyKey) || bindings[0]?.strategy.id);
  const [trial, setTrial] = useState<{ marks: TradeMark[]; frame: FrameId; name: string; id: string; version: number; total: number; truncated: boolean; through: string; summary?: unknown }>();
  // The trial's totals, over every mark and over the trades entered inside the span shown (numbers only, no verdict).
  // The year from the Service's own totals (summary.all: every trade, not only the newest 5,000 rows sent); the span from the rows,
  // and not counted when it starts before the oldest row sent (the trades there were not sent) (2026-11-28).
  const trialSums = useMemo(() => {
    if (!trial) return undefined;
    const year = trialTotals(trial.summary);
    const oldest = trial.marks[0]?.entry;
    const cut = trial.truncated && oldest !== undefined && span.from < oldest;
    return {
      all: year ?? tradeSummary(trial.marks, row.pip_size), allLabel: year || !trial.truncated ? t("fxv.sums.year") : t("fxv.sums.newest", { n: num(trial.marks.length) }),
      shown: cut ? undefined : tradeSummary(trial.marks.filter(m => m.entry >= span.from && m.entry < span.to), row.pip_size),
      cut: cut ? oldest : undefined,
    };
  }, [trial, row.pip_size, span.from, span.to, lang]);
  const [trialNote, setTrialNote] = useState("");
  useEffect(() => {
    let live = true;
    strategyApi.list().then(r => {
      if (!live) return;
      const mine = r.strategies.flatMap(x => {
        const latest = x.versions.filter(v => !v.hidden).at(-1) ?? x.versions.at(-1);
        const market = latest && fxMarket(latest);
        // The made-up pair takes any FX Strategy, a pair's own too (its values are made, runtime.md 1.6.2 合図).
        return market && (market.pair === null || market.pair === row.pair || madeUp) ? [{ latest: latest!, all: x.versions }] : [];
      });
      setChoices(mine.map(m => m.latest));
      setVersions(Object.fromEntries(mine.map(m => [m.latest.strategy_id, m.all])));
      setChoicesRead(true);
    }, () => { setChoicesRead(true); });
    return () => { live = false; };
  }, [row.pair]);
  const firstId = bindings[0]?.strategy.id;
  // Whether the first bound Strategy was put in (or the person or the AI chose, "no Strategy" too): until then a Strategy that is bound and not shown yet is coming. Kept apart from
  // `strategyId`, which is undefined also when "no Strategy" was chosen on a pair that has a binding.
  const [pickTaken, setPickTaken] = useState(false);
  useEffect(() => { if (firstId) { setStrategyId(was => was ?? firstId); setPickTaken(true); } }, [firstId]);
  const chosen = choices.find(c => c.strategy_id === strategyId);
  // The binding of the Strategy shown, when it is bound to the pair.
  const bound = chosen ? bindings.find(b => b.strategy.id === chosen.strategy_id) : undefined;
  // The version the trial is drawn with: the one bound to the pair when the Strategy chosen is bound (the marks and the totals then
  // agree with the calls judged), otherwise the newest not hidden (2026-11-29: s35〜s45 bound at 版1, drawn at 版2).
  const boundVersion = bound?.strategy.version;
  const drawn = boundVersion === undefined ? chosen : versions[chosen!.strategy_id]?.find(v => v.version === boundVersion) ?? chosen;
  const [bindError, setBindError] = useState("");
  const [binding, setBinding] = useState(false);
  // One Strategy at a time, beside the others bound (up to four a pair): bound at a version, its signals on or off, or (null) unbound.
  const bind = async (id: string, version: number | null, on: boolean) => {
    setBinding(true);
    try {
      setWatch(boundOf(await fxViewApi.bind(row.pair, id, version, on)));
      setBindError("");
    } catch (e) { setBindError(messageOf(e)); }
    setBinding(false);
  };
  useEffect(() => {
    setTrial(undefined);
    if (!drawn) return;
    let live = true;
    const from = Math.max(held.first_day, end - 365 * DAY);
    setTrialNote(t("fxv.trial.running"));
    // A Strategy without a pair is tried on this one (the trial is told the asset; one with a pair trades its own).
    const market = fxMarket(drawn);
    qqlApi.runQuery({ kind: "fx_trial", strategy: { id: drawn.strategy_id, version: drawn.version }, ...(market?.pair === null || madeUp ? { asset: assetOfPair(row.pair) } : {}), from: jstText(from).slice(0, 10), to: jstText(end + DAY).slice(0, 10), slippage_bps: 0, limit: 5000, order: "desc" })
      .then(r => {
        if (!live) return;
        const result = r as unknown as { columns: string[]; rows: unknown[][]; total_rows: number; truncated: boolean; summary?: unknown };
        setTrial({ marks: tradeMarks(result.columns, result.rows), frame: market?.frame ?? "m1", name: drawn.name, id: drawn.strategy_id, version: drawn.version, total: result.total_rows, truncated: result.truncated, through: jstText(end).slice(0, 10), summary: result.summary });
        setTrialNote("");
      }, e => { if (live) setTrialNote(messageOf(e)); });
    return () => { live = false; };
  }, [drawn?.strategy_id, drawn?.version, row.pair]);
  const pickStrategy = (id: string) => { setStrategyId(id || undefined); setPickTaken(true); write(strategyKey, id); };
  // The trial and its note as they are now, for an action of the AI waiting for its outcome (overlay_trial).
  const overlayAsked = useRef<string | undefined>(undefined);
  const trialNow = useRef(trial);
  trialNow.current = trial;
  const trialNoteNow = useRef(trialNote);
  trialNoteNow.current = trialNote;
  // The Strategy laid over is there as the screen shows it: the Strategies read, and its trial back (or failed with a note).
  const drawnNow = useRef(drawn?.strategy_id);
  drawnNow.current = drawn?.strategy_id;
  // A Strategy is bound and not yet the one shown (the effect above sets it after the render that has the bindings): not settled, its trial is not asked for yet.
  const pickPending = useRef(false);
  pickPending.current = !pickTaken && strategyId === undefined && firstId !== undefined;
  overlaySettled.current = () => watchReadNow.current && !pickPending.current && choicesReadNow.current && (drawnNow.current === undefined || trialNow.current?.id === drawnNow.current
    || (trialNoteNow.current !== "" && trialNoteNow.current !== t("fxv.trial.running")));
  // What this chart shows, for the AI beside the screen (design 2026-12-09-ai-page-aware): the pair, the frame and span, the last
  // bars in view (mid prices), the quote, and the Strategy's trial laid over it with its totals. Nothing is changed by it.
  const frameChoices: readonly { id: ChartFrameId }[] = ticks ? [...SECOND_FRAMES, ...FRAMES] : FRAMES;
  useScreenHandle({
    kind: "fx",
    view: () => ({
      pair: row.pair, frame, bars_frame: drawnFrame, side,
      ...(seconds ? { bars_made_from: FX_AI.secondsMadeFrom } : {}), span: { from: jstMinute(span.from), to: jstMinute(Math.min(span.to, end)) },
      quote: quote?.now ? { bid: quote.now.bid, ask: quote.now.ask, at: jstMinute(quote.now.t) } : null,
      bars_in_view: fxBarsView(kept, span.from, span.to, digits(row.pip_size)),
      strategy: drawn ? { id: drawn.strategy_id, version: drawn.version, name: drawn.name, bound: Boolean(bound) } : null,
      trial: trial && trialSums ? { trades_last_year: trialSums.all, label: trialSums.allLabel, trades_in_view: trialSums.shown ?? null } : null,
      calls: bindings.map(b => ({ strategy: b.strategy, signal: b.signal, last: b.calls.at(-1) ?? null, total: b.total_calls })),
    }),
    // What the AI may change here (runtime.md 1.4 段2): the frame, the span and the Strategy laid over, as the buttons do. Nothing is saved
    // but what the buttons keep on this device; binding a Strategy (the calls) stays the reader's button.
    actions: [
      // The second frames only while this pair's rates are kept (the buttons too): bars made from the rates this machine received.
      { name: "set_frame", about: ticks ? FX_AI.setFrameSeconds : FX_AI.setFrame,
        args: { frame: { type: "string", required: true, enum: ["auto", ...frameChoices.map(f => f.id)] } },
        run: a => { const f = String(a.frame); if (f === "auto") setMode("auto"); else if (frameChoices.some(x => x.id === f)) pickFrame(f as ChartFrameId); else return FX_AI.frameError(frameChoices.map(x => x.id)); },
        // Answered once the bars of the new frame are read and drawn (12-09 本番: answered at once, the AI got the 1分足 still).
        settled: barsSettled },
      { name: "set_range", about: FX_AI.setRange, args: { range: { type: "string", required: true, enum: RANGE_NAMES.map(r => r.name) } },
        run: a => { const r = RANGE_NAMES.find(x => x.name === a.range); if (!r) return FX_AI.rangeError(RANGE_NAMES.map(x => x.name)); zoomTo(r.span); },
        settled: barsSettled },
      ...(choices.length ? [{
        name: "overlay_trial" as const, about: FX_AI.overlayTrial,
        args: { strategy: { type: "string" as const, required: true, enum: ["", ...choices.slice(0, 40).map(c => c.strategy_id)], about: FX_AI.strategyId } },
        run: (a: Record<string, unknown>) => { const id = String(a.strategy ?? ""); overlayAsked.current = id; pickStrategy(id); },
        // Laid over once its trial came back (or failed with a note); taken off at once.
        settled: () => { const id = overlayAsked.current; return id === "" || trialNow.current?.id === id || (trialNoteNow.current !== "" && trialNoteNow.current !== t("fxv.trial.running")); },
      }] : []),
    ],
  });
  // The calls of every Strategy bound, on the chart (each call carries its Strategy; the marks are told apart by it).
  const allCalls = useMemo(() => bindings.flatMap(b => b.calls), [watch]);

  // 形の候補 (useShapes): read on demand, drawn only for the candidate picked or by family.
  const sh = useShapes({ keys: "qrp.fx-view.shapes", id: row.pair, pathOf: (f, from, to, k, wide) => shapesPath(row.pair, f, from, to, k, wide), keptFrame, drawnFrame, span, end, kept, side });
  const { shapesOn, shapes, shapePick, shapeTop } = sh;
  // A frame picked by hand shows 60 of its bars up to the same right end (a span narrower than one bar would draw none of them
  // and leave the bars of the frame before in view), as a pick on an upper chart does.
  const pickFrame = (f: ChartFrameId) => {
    const w = frameOf(f).width, to = Math.min(span.to, end);
    setMode(f);
    // Bars of seconds exist only over the rates written down: a span outside them, or reaching before them, or wider than SECONDS_MOST
    // bars of the width, moves to the newest, 120 bars of the width (a span of hours kept from the minute bars drew the seconds as a
    // sliver at its left that hardly moved: 2026-12-17, the user: 1秒足動かない).
    if (isSecondFrame(f) && ticks && (span.to <= ticks.first || span.from >= end || span.from < ticks.first || span.to - span.from > SECONDS_MOST * w)) {
      const now = secondsEnd(end, w, quote?.now.t);
      setSpan({ from: Math.max(ticks.first, now - 120 * w), to: now + rightPad(f) }); return;
    }
    if (span.to - span.from < 20 * w) setSpan({ from: to - 60 * w, to: to >= end ? end + rightPad(f) : to + 3 * w });
  };
  const zoomTo = useCallback((range: number | null) => setSpan(initialSpan(held.first_day, end, range, frameFor)), [held.first_day, end, mode]);
  // 為替の手動の注文: the account's positions and the day's orders, shared by the buttons and the desk under the chart.
  // The public demo refuses the orders (runtime.md 1.6.3): no order buttons there, and the accounts are not read.
  const publicDemo = usePublicDemo();
  const trade = useFxTrading(madeUp, publicDemo);
  // The positions the record does not have, of the accounts this pair's marks are for (the account of the order buttons is read by `trade`).
  const heldOutside = useHeldOutside(trade, bindings.flatMap(b => b.auto ? [b.auto.account] : []), publicDemo);
  const orderSettings = useOrderSettings();
  // The accounts the person let AIs send for: the browser's AI is offered the order tools for them while this chart is open,
  // never on synthetic bars (no order on invented prices).
  const aiAccounts = useMemo(() => trade.accounts.filter(x => x.ai), [trade.accounts]);
  const refreshTrade = trade.refresh;
  useEffect(() => {
    if (synthetic || aiAccounts.length === 0) return;
    return offerFxTrading({ accounts: aiAccounts.map(({ id, name }) => ({ id, name })), refresh: refreshTrade });
  }, [synthetic, aiAccounts, refreshTrade]);
  // The bars the order's stop and the trailing line are worked out from: those of the chart, in the frame drawn.
  const stopBars: StopBars | undefined = useMemo(() => kept ? { t: kept.t, bid: kept.bid, ask: kept.ask, frameLabel: frameLabelOf(drawnFrame), width: frameOf(drawnFrame).width } : undefined,
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [kept, version, drawnFrame]);
  // 手動のトレーリング: a line per position of the pair, and a call to close when a finished bar's close went past it (no order moves).
  const trails: Trail[] = useMemo(() => (trade.positions?.positions ?? []).filter(p => p.pair === row.pair)
    .map(p => trailOf(orderSettings[0], p, stopBars, row.pip_size)).filter((t): t is Trail => !!t),
  // The settings themselves, not the pair [settings, save] (a new array each render): a new `trails` redraws the chart, and the
  // drawing's report re-renders this, so an unstable one kept the chart redrawing without end (2026-11-29, ガクつき).
  // eslint-disable-next-line react-hooks/exhaustive-deps
  [trade.positions, orderSettings[0], stopBars, row.pair, row.pip_size]);
  // The pair's positions on the chart: one array per answer read (a new one each render would keep the chart redrawing, as `trails` above).
  const holding = useMemo(() => (trade.positions?.positions ?? []).filter(p => p.pair === row.pair), [trade.positions, row.pair]);
  // The lines of the price only, for the longer frames' charts: one object while the overlay is the same (else their lines are
  // worked out and drawn again on every render of this chart).
  const upperOverlay = useMemo(() => priceOnly(overlay), [overlay]);
  const narrow = useNarrow();
  const k = kept;
  const label = frameOf(frame).label;
  return <section className={madeUp ? "fx-view-pair synthetic-data" : "fx-view-pair"} aria-label={t("fxv.chart.aria", { pair: pairText(row.pair) })}>
    <h2>{pairText(row.pair)}{madeUp && <small className="fx-made-up">{t("fxv.madeUp.tag")}</small>}</h2>
    <div className="fx-view-tools">
      <div role="group" aria-label={t("fxv.frame.aria")} className="fx-view-segment">
        <button type="button" aria-pressed={mode === "auto"} onClick={() => setMode("auto")}>{mode === "auto" ? t("fxv.autoWith", { frame: label }) : t("fxv.auto")}</button>
        {ticks && SECOND_FRAMES.map(f => <button key={f.id} type="button" aria-pressed={mode === f.id} onClick={() => pickFrame(f.id)}
          aria-label={t("fxv.secBtn.aria", { frame: f.label })} title={t("fxv.secBtn.title")}>{f.label}</button>)}
        {FRAMES.map(f => <button key={f.id} type="button" aria-pressed={mode === f.id} onClick={() => pickFrame(f.id)}>{f.label}</button>)}
      </div>
      <div role="group" aria-label={t("fxv.range.aria")} className="fx-view-segment">
        {RANGES.map(r => <button key={r.label} type="button" onClick={() => zoomTo(r.span)}>{r.label}</button>)}
      </div>
      <button type="button" className="secondary" aria-pressed={upper} onClick={() => setUpper(!upper)} title={t("fxv.upper.title")}>{t("fxv.upper")}</button>
      <button type="button" className="fx-view-latest" onClick={() => setSpan(s => { const d = s.to - s.from; const to = viewEnd + rightPad(frame); return { from: to - d, to }; })} title={t("fxv.latest.title")}>{t("fxv.latest")}</button>
      {publicDemo ? <span className="muted fx-order-synthetic" role="note">{t("fxv.demo.noOrder")}</span>
        : synthetic ? <span className="muted fx-order-synthetic" role="note">{t("fxv.synthetic.noOrder")}</span>
        : <>{madeUp && <small className="fx-made-up" title={t("fxv.madeUp.note")}>{t("fxv.madeUp.order")}</small>}<FxOrderButtons trade={trade} quote={quote?.now} pair={row.pair} pip={row.pip_size} bars={stopBars} settings={orderSettings} trails={trails} /></>}
    </div>
    {madeUp && !publicDemo && <p className="muted fx-view-note fx-order-synthetic" role="note">{t("fxv.madeUp.note")}</p>}
    {bindError && <p role="alert">{bindError}</p>}
    {error && <p role="alert">{error}</p>}
    {upper && !narrow && upperFrames(keptFrame).length > 0 && <div className="fx-upper" ref={upperRow} aria-label={t("fxv.upper")} style={{ "--n": upperFrames(keptFrame).length } as React.CSSProperties}>
      {upperFrames(keptFrame).map(f => <UpperChart key={f} row={row} frame={f} upTo={Math.min(span.to, end)} band={span} side={side} quote={quote}
        overlay={upperOverlay} pick={() => pickFrame(f)} />)}
    </div>}
    {/* The longest frame has none above it: its place stays (as high as the row was), so that the chart does not move when a zoom brings the row back. */}
    {upper && !narrow && upperFrames(keptFrame).length === 0 && <div className="fx-upper fx-upper-none" style={{ minHeight: upperHeight }}><p className="muted">{t("fxv.upper.none")}</p></div>}
    <Candles kept={k} trails={trails} holding={holding} trial={trial} calls={allCalls} shapes={shapesOn ? shapes : undefined} shapePick={shapesOn && shapes && typeof shapePick === "number" ? shapes.candidates[shapePick] : undefined}
      shapeTop={shapeTop} takenTo={row.last?.t} version={version} side={side} span={span} setSpan={setSpan} pip={row.pip_size} frame={drawnFrame} first={mode === "auto" ? held.first_day : barsFirst} end={isSecondFrame(drawnFrame) ? viewEnd : end} inside={mode !== "auto" && isSecondFrame(mode)} overlay={overlay} quote={quote}
      closed={gapLines} minSpan={ticks ? MINUTE : 30 * MINUTE}
      onDraw={(ms, drawn, calc) => {
        // Only a timing that differs sets the state: a drawing that reports the same numbers must not render the chart again.
        const differs = (t: Timing) => t.shown !== drawn || t.calc !== calc || Math.abs((t.draw ?? 0) - ms) >= 1;
        setTiming(t => t && differs(t) ? { ...t, draw: ms, shown: drawn, calc } : t);
        if (timing && differs(timing)) onTiming?.({ ...timing, draw: ms, shown: drawn, calc });
        const read = unlogged.current;
        if (read) {
          unlogged.current = undefined;
          fxViewApi.log({ pair: row.pair, mode: onView ? "grid" : mode === "auto" ? "auto" : "manual", ...read, draw_ms: ms, ...(calc ? { calc_ms: calc, lines: Object.values(overlay).filter(o => o.on).length } : {}) }).catch(() => {});
        }
      }} />
    {/* Under the chart, not over it: the note comes when a zoom reaches the seconds, and over the chart it moved the chart down. */}
    {seconds && <p className="second-bars-note" role="note">{fxSecondBarsNote()}</p>}
    {/* On a phone, under the main chart: above it they took the first screen. */}
    {upper && narrow && upperFrames(keptFrame).length > 0 && <div className="fx-upper" aria-label={t("fxv.upper")} style={{ "--n": upperFrames(keptFrame).length } as React.CSSProperties}>
      {upperFrames(keptFrame).map(f => <UpperChart key={f} row={row} frame={f} upTo={Math.min(span.to, end)} band={span} side={side} quote={quote}
        overlay={upperOverlay} pick={() => pickFrame(f)} />)}
    </div>}
    {!synthetic && !publicDemo && <FxOrderDesk trade={trade} pair={row.pair} pip={row.pip_size} quote={quote?.now} />}
    {mode !== "auto" && cutShown(cut, kept, span.from, barsFirst) && <p role="status" className="muted">{t("fxv.cut", { frame: label, read: num(5000), keep: num(KEEP) })}</p>}
    {trialNote && <p role="status" className="muted">{trialNote}</p>}
    {trial && chosen && trial.version !== chosen.version && <p className="fx-view-note">{t("fxv.trial.version", { bound: trial.version, latest: chosen.version })}</p>}
    {trial && <p className="muted fx-view-note">{tn("fxv.trial.line", { name: trial.name, frame: frameOf(trial.frame).label, through: trial.through, count: plural(trial.total, { one: t("fxv.trial.count.one"), other: t("fxv.trial.count") }, { n: num(trial.total) }), trunc: trial.truncated ? t("fxv.trial.trunc", { n: num(trial.marks.length) }) : "", term: <Term name={TERM.slippage} /> })}</p>}
    {trial && trialSums && <p className="fx-trial-sums" aria-label={t("fxv.sums.aria")}>
      <span>{trialSums.allLabel}: {trialSums.all ? summaryText(trialSums.all) : t("fxv.sums.none")}</span>
      <span>{t("fxv.sums.inView")}{trialSums.cut !== undefined ? t("fxv.sums.notCounted", { n: num(trial.marks.length), from: jstText(trialSums.cut) }) : trialSums.shown ? summaryText(trialSums.shown) : t("fxv.sums.none")}</span>
      <span className="muted">{t("fxv.sums.rule")}</span>
    </p>}
    <div className="fx-view-tools fx-view-tools-below">
      <label className="fx-view-side">Strategy<select value={chosen?.strategy_id ?? ""} onChange={e => pickStrategy(e.target.value)}>
        <option value="">{t("fxv.none.option")}</option>
        {choices.map(c => <option key={c.strategy_id} value={c.strategy_id}>{t(fxMarket(c)?.pair === null ? keyOf("fxv.choice.all") : keyOf("fxv.choice"), { name: c.name, frame: frameOf(fxMarket(c)?.frame ?? "m1").label })}</option>)}
      </select></label>
      <label className="fx-view-side">{t("fxv.side")}<select value={side} onChange={e => setSide(e.target.value as Side)}>
        <option value="mid">{t("fxv.col.mid")}</option><option value="bid">BID</option><option value="ask">ASK</option>
      </select></label>
      <label className="fx-view-side">{t("fxv.barShape")}<select value={bars} onChange={e => setBarShape(e.target.value as BarShape)}>
        <option value="candle">{t("fxv.shape.candle")}</option><option value="box">{t("fxv.shape.box")}</option>
      </select></label>
    </div>
    <OverlayTools overlay={overlay} setOverlay={setOverlay} />
    <ShapesPanel {...sh.panel} latest={end} frameLabel={frameLabelOf(keptFrame)} digits={digits(row.pip_size)} />
    {!publicDemo && (chosen || bindings.length > 0) && <SignalPanel pair={row.pair} chosen={chosen} bindings={bindings} names={choices} busy={binding} bind={bind} show={pickStrategy}
      marked={w => { setWatch(boundOf(w)); setBindError(""); }} failed={setBindError}
        outsideOf={account => heldOutside(account, row.pair)} accountName={id => trade.accounts.find(a => a.id === id)?.name ?? id} tradeAccount={trade.account} />}
    <p className="muted fx-view-note">
      {/* No read or draw times here (2026-11-28, the user: 描画のmsいらない、ちらつきひどい): they changed at every frame. The Service log keeps them. */}
      {loading ? t("fxv.note.loading") : ""}
      {lastT !== null ? t("fxv.note.last", { at: jstText(lastT), ago: ago(Date.now() - (lastT + MINUTE)) }) : ""}
      {t("fxv.note.how")}
      {ticks && t("fxv.note.ticks", { from: jstText(ticks.first), to: jstText(ticks.last, true, true) })}
    </p>
    {/* The calls of each Strategy bound apart, the one shown first and open (set beside its trial), the others folded. */}
    {[...(bound ? [bound] : []), ...bindings.filter(b => b !== bound)].map(b => <SignalCalls key={b.strategy.id} watch={b} name={nameOf(choices, b.strategy.id)} shown={b === bound} digits={digits(row.pip_size)} trial={b === bound ? trial : undefined} fills={trade.orders?.fills ?? []} pair={row.pair} pip={row.pip_size} heldTo={row.last?.t} />)}
  </section>;
}

/** How often the span of the ticks written down is read again while a chart is open (they grow while being written down). */
const TICKS_EVERY = 60_000;

/** The ticks of a pair or symbol written down at this machine (qql.md 2.9f・2.9h): what its bars of seconds can be made of; none when none. */
type SpanBounds = { end: number; first: number; widest: number; minSpan: number; pad: number };

/**
 * A span moved or scaled, kept inside what is held: from minSpan to the widest long, beginning at or after the first bar (the bars
 * are drawn from the left, so a span reaching before them drew them squeezed at the left with the rest empty, as if the newest were
 * missing: 2026-12-17 本番, 日足・1秒の縮小), with at least a fifth of it before the end. A span cut to the widest keeps its right end
 * while it reaches the end, otherwise its middle: it kept its left end, so each zoom out past the widest slid the span into the past
 * (2026-12-17 本番: 日足で直近1年が出ない、1秒で3日前へ飛ぶ).
 */
export function clampSpan(from: number, to: number, { end, first, widest, minSpan }: SpanBounds) {
  const d = Math.min(Math.max(to - from, minSpan), widest);
  let f = d === to - from ? from : to >= end ? to - d : (from + to - d) / 2;
  f = Math.min(f, end - d * 0.2); f = Math.max(f, first);
  return { from: f, to: f + d };
}

/**
 * A zoom with the latest bar in view: it stays at the right edge, as long charts do, with its room scaled, at most ROOM_MOST of the
 * span (scaled on every step, 20 steps out left most of the chart empty), and at the widest what is left after all that is held.
 */
export function zoomAtLatest(span: { from: number; to: number }, factor: number, b: SpanBounds) {
  const d = (span.to - span.from) * factor;
  const dc = Math.min(d, b.widest), left = dc >= b.end - b.first ? Math.max(b.pad, dc - (b.end - b.first)) : Infinity;
  const to = b.end + Math.min((span.to - b.end) * factor, dc * ROOM_MOST, left);
  return clampSpan(to - d, to, b);
}

/** The share of the span the room on the right of the latest bar keeps at most while zooming out. */
const ROOM_MOST = 0.3;

/** The widest span a picked frame of seconds keeps, in its bars (wider, picking it goes to the newest 120). */
const SECONDS_MOST = 3_600;

/** The end of the bar of seconds the time now is in (`now`: the latest rate's time), not past `end` (the end of the minute being made). */
export function secondsEnd(end: number, width: number, now: number | undefined): number {
  return now === undefined ? end : Math.min(end, Math.floor(now / width) * width + width);
}

/**
 * The right end the chart follows: `end`, or with bars of seconds the end of the bar the time now is in, moved on each width also
 * while no rate comes (the time now is the latest rate's time carried on by this page's clock).
 */
export function useSecondsEnd(end: number, frame: ChartFrameId, rate: number | undefined): number {
  const seconds = isSecondFrame(frame);
  const width = seconds ? secondsOf(frame) * 1000 : 0;
  // The Service's clock against this page's: the latest rate's time is at or before the time now, so the largest seen is nearest.
  const skew = useRef<number | undefined>(undefined);
  if (rate !== undefined) { const s = rate - Date.now(); if (skew.current === undefined || s > skew.current) skew.current = s; }
  const [slot, setSlot] = useState(0);
  useEffect(() => {
    if (!seconds || skew.current === undefined) return;
    const tick = () => setSlot(Math.floor((Date.now() + (skew.current ?? 0)) / width));
    tick();
    const id = window.setInterval(tick, 250);
    return () => window.clearInterval(id);
  }, [seconds, width, rate === undefined]);
  if (!seconds || rate === undefined) return end;
  return secondsEnd(end, width, Math.max(rate, slot * width));
}

export function useTicksHeld(key: string, read: (key: string, signal?: AbortSignal) => Promise<TicksHeld>, every = TICKS_EVERY): { first: number; last: number } | undefined {
  return useTicksHeldState(key, read, every).held;
}

/** The same, and whether the first read of this key has been answered (or refused): until then the end of the bars may still move. */
export function useTicksHeldState(key: string, read: (key: string, signal?: AbortSignal) => Promise<TicksHeld>, every = TICKS_EVERY) {
  const [state, setState] = useState<{ key: string; held: TicksHeld["held"] }>();
  useEffect(() => {
    const ask = new AbortController();
    const set = (h: TicksHeld["held"]) => setState(was => was && was.key === key && (was.held === h || (was.held && h && was.held.first === h.first && was.held.last === h.last)) ? was : { key, held: h });
    const look = () => read(key, ask.signal).then(r => set(r.held), () => { if (!ask.signal.aborted) set(null); });
    look();
    const again = setInterval(() => { if (document.visibilityState !== "hidden") look(); }, every);
    return () => { clearInterval(again); ask.abort(); };
  }, [key, every]);
  const mine = state?.key === key ? state : undefined;
  return { held: mine?.held ?? undefined, answered: mine !== undefined };
}

/** What a currency pair's bars of seconds are, said over the chart while they are drawn (the user 2026-12-15・16: 警告は出す、注意喚起しつつ). */
export const fxSecondBarsNote = () => t("fxv.secondNote");

/** How far before the bars kept a read ahead to the left goes at least (days): past a weekend and a holiday. */
export const AHEAD_DAYS = 4;

/** The bars of one pair and frame around a span: read once the span has stopped moving (150 ms), only the side that is missing, and kept. */
export type BarsRead = (pair: string, frame: ChartFrameId, from: number, to: number, signal?: AbortSignal) => Promise<FxBarColumns>;
/** The small charts follow the large one's view: they come after it in the window, wait a little longer for the view to stand still (but not through a whole drag) and read nothing ahead. */
export const MINI_BARS: BarsOptions = { priority: 2, settleMs: 250, maxWaitMs: 1000, ahead: false };
/** The bars of seconds at the right edge left to the rates seen (liveBars) before they are read again, in bars of the frame. */
const SECONDS_UNREAD = 60;
/** The quiet between the bars of seconds held and the live ones marked as missing (ms): FX_SECOND_BARS_NOTE's 15秒. */
const SECONDS_QUIET_MS = 15_000;
/** How often those are read again at the latest (ms). */
const SECONDS_REREAD_MS = 60_000;

/**
 * Whether a read of bars of seconds is left out: only the newest at the right are missing (at most SECONDS_UNREAD bars past
 * what is kept), the newest were read less than SECONDS_REREAD_MS ago (`lastRead`, `now`: performance.now()), and the last bar kept is
 * still in view (at or after `viewFrom`): the rates seen make the bars after it meanwhile (liveBars), and none once it has left the view.
 */
export function leftToRates(frame: ChartFrameId, have: { from: number; to: number; t: number[] } | undefined, a: number, b: number, lastRead: number | undefined, now: number, viewFrom: number): boolean {
  return isSecondFrame(frame) && !!have && a >= have.from && b > have.to && b - have.to <= SECONDS_UNREAD * frameOf(frame).width
    && (have.t.at(-1) ?? -Infinity) >= viewFrom && lastRead !== undefined && now - lastRead < SECONDS_REREAD_MS;
}

/**
 * The empty slots drawn before the first bar: the part of the span before `start` (the first bar held, or read so far), in
 * the slots the bars take (`items` bars over `covered` ms), at most the slots left over by the bars.
 */
export function leadSlots(items: number, slots: number, from: number, start: number, covered: number): number {
  return Math.min(Math.max(0, slots - items), Math.max(0, Math.round(items * (start - from) / covered)));
}

/**
 * `ratesFill`: the bars of seconds after the last read are made from the rates seen meanwhile (FX: liveBars), so they are read again
 * once a minute, not on each width. False where nothing fills them (a crypto symbol's, until the trades seen make them).
 */
export type BarsOptions = {
  /** Where its reads stand in the window (barsGate): the large chart's 0 (default), its upper frames and reads ahead 1, a small chart of the grid 2. */
  priority?: 0 | 1 | 2;
  /** How long the span has to stand still before a read is sent (ms): 150 for the chart looked at, longer for the small ones that follow it. */
  settleMs?: number;
  /** The longest a span that keeps moving (a drag) holds the read back (ms): after it the read goes out, so the chart does not stay empty all through a long move. */
  maxWaitMs?: number;
  /** Whether bars beside the span are read ahead of the move (the small charts do not: they follow the large one's view). */
  ahead?: boolean;
};
export function useBars<F extends ChartFrameId>(pair: string, frame: F, span: { from: number; to: number }, first: number, end: number, read: BarsRead = fxViewApi.bars, ratesFill = true, options: BarsOptions = {}) {
  const priority = options.priority ?? 0, settleMs = options.settleMs ?? 150, maxWaitMs = options.maxWaitMs ?? Infinity, readAhead = options.ahead !== false;
  const kept = useRef(new Map<string, Kept>());
  const [version, setVersion] = useState(0);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(false);
  // A read is wanted for the span now shown and not out yet (it waits for the view to stand still): a small chart says it is coming, not that there are no bars.
  const [waiting, setWaiting] = useState(false);
  const [timing, setTiming] = useState<Timing>();
  const [cut, setCut] = useState(false);
  // A read waiting for its first drawing, to be written to the Service log with it.
  const unlogged = useRef<{ frame: ChartFrameId; bars: number; server_ms: number; total_ms: number } | undefined>(undefined);
  // A read asked for and not answered yet (also in its 150 ms wait): an action of the AI waits until there is none (screen action set_frame).
  const pending = useRef(false);
  // The span each frame was last read over to its end (what a read that found no bar there leaves nothing in `kept` to tell by).
  const readOver = useRef(new Map<string, [number, number]>());
  // When the bars of seconds were last read up to the newest (performance.now()), by frame.
  const liveRead = useRef(new Map<string, number>());
  // The end (the newest minute known) when each frame was last read up to it: an end that has moved since is read for.
  const liveEnd = useRef(new Map<string, number>());
  // The read out for the span now (one at a time) and the span that was wanted when it was sent. A span that moves on while it is out does
  // not call it off if it still takes in what is wanted, and one that needs more waits like any other move (本番 2026-12-31 14:36: with
  // nothing kept yet, every step of a drag sent a whole new read at once, 75 of them in 5 seconds, each calling off the one before).
  const out = useRef<{ pair: string; frame: string; from: number; to: number; need: [number, number]; ask: AbortController } | undefined>(undefined);
  // The span wanted last; and a count that brings the look at the span again when a read ends after the span moved beyond what it took in.
  const needNow = useRef<[number, number] | undefined>(undefined);
  // When the wait of the read to come began (performance.now()), kept while the span moves on before it is over (the wait is cut at maxWaitMs).
  const waitBegan = useRef<number | undefined>(undefined);
  const [again, setAgain] = useState(0);
  const stopOut = () => { out.current?.ask.abort(); out.current = undefined; waitBegan.current = undefined; setWaiting(false); };
  useEffect(() => () => { out.current?.ask.abort(); out.current = undefined; }, [pair, frame]);

  // Reads what the span needs, once the span has stopped moving (150 ms): only the side that is missing when one is.
  useEffect(() => {
    const [a0, b0] = wanted(span.from, span.to);
    const a = Math.max(a0, first), b = Math.min(b0, end + frameOf(frame).width);
    const have = kept.current.get(frame);
    // (A read stopped by this span's change leaves nothing loading: setLoading(false) here as where a read ends.)
    needNow.current = [a, b];
    // Nothing to read for this span: a read still out was for a span that was left (it is called off, nothing is left loading).
    if (a >= b || covers(have, a, b)) { stopOut(); pending.current = false; setLoading(false); return; }
    // The bars of seconds flow on each width: what is missing is only the newest few at the right, and those are made from the
    // rates seen (liveBars). Read again once a minute there, not on each width (89 reads in 90 seconds of 1秒).
    if (ratesFill && leftToRates(frame, have, a, b, liveRead.current.get(frame), performance.now(), span.from)) { stopOut(); pending.current = false; setLoading(false); return; }
    // Only the newest side missing, and the newest was read less than a minute ago: what lies there is the bar still forming (it is made from
    // the rates seen, and read again a minute after the last read), so a step of a drag does not ask for it again (本番 2026-12-31: the same
    // read of one bar at each step).
    const newestAt = liveRead.current.get(frame), newestFresh = newestAt !== undefined && performance.now() - newestAt < SECONDS_REREAD_MS;
    if (have && have.t.length > 0 && a >= have.from && b > have.to && newestFresh && end <= (liveEnd.current.get(frame) ?? -Infinity)) { stopOut(); pending.current = false; setLoading(false); return; }
    // A read out for this pair and frame already takes in what is wanted: its answer is waited for (the span is looked at again then).
    const sent = out.current;
    if (sent && sent.pair === pair && sent.frame === frame && sent.from <= a && sent.to >= b) { waitBegan.current = undefined; setWaiting(false); pending.current = true; return; }
    pending.current = true;
    // A move to the left reads only what is missing on the left, and a screen more (the next steps of the move then need no read). The right end of what is kept stops at the newest bar read (the newest
    // minute is read again, below), so with the newest read less than a minute ago it is not asked for again at each step of a drag
    // (本番 2026-12-31 14:36: 75 reads of the whole span in 5 seconds, each a few bars wider on the left).
    const [from, to] = have && a < have.from && (b <= have.to || newestFresh) && b >= have.from ? [Math.max(first, a - (span.to - span.from)), have.from]
      : have && b > have.to && a >= have.from && a <= have.to ? [have.to, b] : [a, b];
    // The first read of a frame goes at once (measured 2026-12-16: the 150 ms wait came after four round trips before the chart); a span
    // that moves waits for it to stop, also while the first read is still out (nothing is kept yet then).
    const settle = have || out.current ? settleMs : 0, began = waitBegan.current ?? (waitBegan.current = performance.now());
    setWaiting(true);
    const wait = setTimeout(() => {
      waitBegan.current = undefined;
      setWaiting(false);
      // A read for another span of this frame still out is called off: this one takes in more than it.
      out.current?.ask.abort();
      const ask = new AbortController();
      const mine = { pair, frame: frame as string, from, to, need: [a, b] as [number, number], ask };
      out.current = mine;
      setLoading(true);
      const started = performance.now();
      barsGate.run(priority, ask.signal, signal => read(pair, frame, from, to, signal)).then(r => {
        if (out.current === mine) out.current = undefined;
        // Called off while its answer was being read (the frame or the span moved on): the answer may be cut (null), and is not wanted.
        if (ask.signal.aborted || !r) { if (!ask.signal.aborted) { setError(t("fxv.err.bars")); setLoading(false); pending.current = false; } return; }
        // A read that reaches the end (the newest minute) and past the newest bar there is covers only up to that bar's start: the newest bar (maybe still
        // forming) and what comes after it are read again when the span next moves (each minute while the latest is in view),
        // so the bars made later from the live rates (the Service returns them after the last bar taken in) join what is kept.
        const newest = r.t.at(-1);
        if (to >= end) { liveRead.current.set(frame, started); liveEnd.current.set(frame, end); }
        const reached = newest === undefined ? Math.max(from, kept.current.get(frame)?.to ?? from) : newest;
        kept.current.set(frame, join(kept.current.get(frame), r, from, to >= end && to > reached + frameOf(frame).width ? Math.max(from, reached) : to, (span.from + span.to) / 2));
        const total = Math.round(performance.now() - started);
        setTiming({ server: r.elapsed_ms, total, bars: r.t.length });
        unlogged.current = { frame, bars: r.t.length, server_ms: r.elapsed_ms, total_ms: total };
        setCut(r.truncated);
        setError("");
        setLoading(false);
        pending.current = false;
        readOver.current.set(frame, [a, b]);
        setVersion(v => v + 1);
        // The span moved on while it was out, beyond what it took in: look at it again.
        const now = needNow.current;
        if (now && (now[0] !== mine.need[0] || now[1] !== mine.need[1]) && !covers(kept.current.get(frame), now[0], now[1])) setAgain(n => n + 1);
      }, e => {
        if (out.current === mine) out.current = undefined;
        if (!ask.signal.aborted) { setError(messageOf(e)); setLoading(false); pending.current = false; }
      });
    }, Math.max(0, Math.min(settle, began + maxWaitMs - performance.now())));
    return () => { clearTimeout(wait); };
  }, [pair, frame, span.from, span.to, again]);
  // Read ahead while a move goes on (2026-11-28, the user: 端まで行く前に先読み): once less than a screen of bars is kept past either
  // edge of the span, the next two screens on that side are read at once, not when the move stops, and a further step of the move
  // does not cancel them, so a swipe into the past reaches bars already read instead of the edge of what is kept.
  const ahead = useRef(new Map<string, AbortController>());
  // The edge each side was last read ahead from. A span that needs more bars than a frame keeps (KEEP: a span of weeks of 1分) drops
  // what was read before the edge again (trim), so the edge stays: it is not read from again until it moves (2026-12-22 本番 /crypto:
  // 818 reads in 67 s, about 10 a second, until the screen was left).
  const aheadEdge = useRef(new Map<string, number>());
  useEffect(() => () => { for (const c of ahead.current.values()) c.abort(); ahead.current.clear(); aheadEdge.current.clear(); }, [pair]);
  // What each read ahead asks for, to call it off once it is no longer wanted.
  const aheadSpan = useRef(new Map<string, [number, number]>());
  useEffect(() => {
    if (!readAhead) return;
    // A read ahead of another frame, or one that no longer touches what is kept of its frame (the span moved far away: 1日 picked after
    // 1分 on a span of a month), is called off: its answer would not be joined (below), and it holds the Service meanwhile.
    for (const [key, c] of ahead.current) {
      const [f] = key.split(":"), [from, to] = aheadSpan.current.get(key) ?? [0, 0], k = kept.current.get(f);
      if (f !== frame || !k || to < k.from || from > k.to) { c.abort(); ahead.current.delete(key); aheadEdge.current.delete(key); }
    }
    const have = kept.current.get(frame);
    if (!have || have.t.length === 0) return;
    // A frame that keeps as many bars as it can (KEEP) and still does not cover the span (1分 over a month) reads no more ahead: each
    // read would only drop as many again (trim).: 7 to 8 reads cut to 5,000 bars, half of them dropped.
    if (have.t.length >= KEEP && !covers(have, Math.max(span.from, first), Math.min(span.to, end))) return;
    const d = span.to - span.from, w = frameOf(frame).width;
    const asks: [string, number, number, number][] = [];
    // To the left at least AHEAD_DAYS, so a weekend or a holiday without bars is crossed in one read (the Service sends the newest
    // MAX_BARS of a longer span, the ones next to the bars kept).
    if (have.from > first && span.from - have.from < d) asks.push([`${frame}:left`, Math.max(first, have.from - Math.max(2 * d, AHEAD_DAYS * DAY)), have.from, have.from]);
    // Only bars well before the newest (the read up to the end makes the newest bars apart, above).
    if (have.to < end - w && have.to - span.to < d && have.to + 2 * d < end - w) asks.push([`${frame}:right`, have.to, have.to + 2 * d, have.to]);
    for (const [key, from, to, edge] of asks) {
      if (ahead.current.has(key) || from >= to || aheadEdge.current.get(key) === edge) continue;
      const ask = new AbortController();
      ahead.current.set(key, ask);
      aheadEdge.current.set(key, edge);
      aheadSpan.current.set(key, [from, to]);
      barsGate.run(1, ask.signal, signal => read(pair, frame, from, to, signal)).then(r => {
        if (ask.signal.aborted || !r) return;
        // The span may have moved far away meanwhile (a period picked): bars that no longer touch what is kept are not
        // wanted, and joined they would take its place (join keeps the new read alone), leaving the span shown without bars.
        const now = kept.current.get(frame);
        if (now && (to < now.from || from > now.to)) return;
        kept.current.set(frame, join(now, r, from, to, (span.from + span.to) / 2));
        setVersion(v => v + 1);
      }, () => {}).finally(() => { if (ahead.current.get(key) === ask) ahead.current.delete(key); });
    }
  }, [pair, frame, span.from, span.to, version]);
  // While the bars of a new frame (zooming across a frame) or span are being read, the bars drawn last stay on screen,
  // so the chart does not go blank; the frame they are in is returned with them.
  const drawn = useRef<F>(frame);
  const now = kept.current.get(frame);
  const fits = (k: Kept | undefined) => !!k && k.t.length > 0 && k.from < span.to && k.to > span.from;
  // A frame whose bars were read over the whole span and are none there (the 1分 over days the minute bars do not reach) is drawn
  // empty, as read: the bars of another frame are not left on it under the picked frame's name.
  const [a0, b0] = wanted(span.from, span.to);
  const over = readOver.current.get(frame);
  const [wa, wb] = [Math.max(a0, first), Math.min(b0, end + frameOf(frame).width)];
  const readEmpty = !!now && (covers(now, wa, wb) || (!!over && over[0] <= wa && over[1] >= wb));
  if (fits(now) || readEmpty || !fits(kept.current.get(drawn.current))) drawn.current = frame;
  return { kept: kept.current.get(drawn.current), keptFrame: drawn.current, version, error, setError, loading, waiting, timing, setTiming, cut, unlogged, pending };
}

/** 並べる: the picked pair large, the other pairs with bars small under it, and the load of the whole (each read and drawing, and the time until all are drawn). */
function Grid({ lostNote, rows, picked, choose, watch, watchRead, setWatch, overlay, setOverlay, view, setView, quoteOf, liveOf, quoteMs, liveMs, liveWay, liveEvents }: {
  /** The note that the pushed rates have stopped coming (under the large chart). */
  lostNote?: ReactNode;
  quoteOf: (pair: string) => Quote | undefined; liveOf: (pair: string) => FxLive | undefined; quoteMs?: number; liveMs?: number; liveWay?: string; liveEvents?: number;
  rows: FxPairRow[]; picked?: FxPairRow; choose: (pair: string) => void; watch: Record<string, FxWatchRow[]>; watchRead: boolean; setWatch: (w: Record<string, FxWatchRow[]>) => void;
  overlay: Overlay; setOverlay: (o: Overlay) => void; view?: View; setView: (v: View) => void;
}) {
  useLang();
  const held = rows.filter(r => r.held);
  const large = picked?.held ? picked : held[0];
  const small = held.filter(r => r.pair !== large?.pair);
  // The load: the last read and drawing of each chart, and when the view last changed.
  const loads = useRef(new Map<string, Timing & { at: number }>());
  // 負荷の試し: each small chart laid out this many times (each reads and draws on its own); not kept.
  const [copies, setCopies] = useState(1);
  const [, setTick] = useState(0);
  // When the view last changed: set while rendering, before the charts draw (their effects run before this one's).
  const changed = useRef({ key: "", at: performance.now() });
  const key = `${view?.frame}.${view?.from}.${view?.to}.${view?.side}.${large?.pair}.${copies}.${JSON.stringify(overlay)}`;
  if (changed.current.key !== key) changed.current = { key, at: performance.now() };
  // A chart's first drawing after the view changed is when it was ready; later redrawings (a new quote) keep that time.
  const report = useCallback((pair: string, t: Timing) => {
    const was = loads.current.get(pair);
    const at = was && was.at >= changed.current.at ? was.at : performance.now();
    // The same numbers again (a redrawing without a change) are not a new load: no state is set, so the charts are not rendered again for it.
    if (was && was.at === at && was.server === t.server && was.total === t.total && was.bars === t.bars && was.shown === t.shown && was.calc === t.calc
      && Math.abs((was.draw ?? 0) - (t.draw ?? 0)) < 1) return;
    loads.current.set(pair, { ...t, at });
    setTick(x => x + 1);
  }, []);
  const names = new Set([large?.pair, ...small.flatMap(r => Array.from({ length: copies }, (_, k) => k === 0 ? r.pair : `${r.pair}#${k}`))]);
  const all = [...loads.current.entries()].filter(([p]) => names.has(p)).map(([, t]) => t);
  const sum = (f: (t: Timing) => number) => Math.round(all.reduce((x, t) => x + f(t), 0));
  const max = (f: (t: Timing) => number) => Math.round(all.reduce((x, t) => Math.max(x, f(t)), 0) * 10) / 10;
  // The large chart draws before the view reaches this one, so only the small ones are waited for.
  const fresh = all.filter(t => t.at >= changed.current.at);
  const charts = small.length * copies + (large ? 1 : 0);
  const smallFresh = [...loads.current.entries()].filter(([p, t]) => p !== large?.pair && names.has(p) && t.at >= changed.current.at).length;
  const until = smallFresh === charts - 1 && charts > 1 ? Math.round(Math.max(...fresh.map(t => t.at)) - changed.current.at) : undefined;
  return <div className="fx-grid">
    {large && <PairChart key={large.pair} row={large} watch={watch[large.pair]} watchRead={watchRead} setWatch={setWatch} overlay={overlay} setOverlay={setOverlay} onView={setView} onTiming={t => report(large.pair, t)} quote={quoteOf(large.pair)} live={liveOf(large.pair)} />}
    {lostNote}
    {/* The load of the charts laid out, folded: its times change at every frame (2026-11-28, the user: ちらつきひどい). */}
    <details className="fx-view-note"><summary className="muted">{t("fxv.load.summary")}</summary>
    <p className="muted fx-view-note" aria-label={t("fxv.load.aria")}>{t("fxv.load.base", { charts, sum: sum(t => t.server), max: max(t => t.server), total: max(t => t.total), dsum: sum(t => t.draw ?? 0), dmax: max(t => t.draw ?? 0) })}{all.some(t => t.calc) ? t("fxv.load.calc", { sum: sum(t => t.calc ?? 0), max: max(t => t.calc ?? 0) }) : ""}{t("fxv.load.shown", { n: num(all.reduce((x, t) => x + (t.shown ?? 0), 0)) })}{until !== undefined ? t("fxv.load.until", { ms: num(until) }) : ""}{quoteMs !== undefined ? t("fxv.load.quote", { ms: quoteMs }) : ""}{liveWay === "push" ? t("fxv.load.push", { pairs: plural(held.length, { one: t("fxv.pairs.one"), other: t("fxv.pairs") }), events: num(liveEvents ?? 0) }) : liveMs !== undefined ? t("fxv.load.poll", { ms: liveMs, pairs: plural(held.length, { one: t("fxv.pairs.one"), other: t("fxv.pairs") }) }) : ""}</p></details>
    {view && <div className="fx-grid-small">
      {Array.from({ length: copies }, (_, k) => small.map(r => <MiniChart key={`${r.pair}#${k}`} name={k === 0 ? r.pair : `${r.pair}#${k}`} row={r} view={view} overlay={overlay} charts={charts} pick={() => choose(r.pair)} report={report} quote={quoteOf(r.pair)} live={liveOf(r.pair)} />))}
    </div>}
    {rows.length > held.length && <p className="muted fx-view-note">{t("fxv.grid.noBars", { n: rows.length - held.length })}</p>}
    {small.length > 0 && <label className="fx-view-side fx-view-note">{t("fxv.load.try")}<select value={copies} onChange={e => setCopies(Number(e.target.value))}>
      {[1, 2, 3, 4, 6].map(k => <option key={k} value={k}>{k === 1 ? t("fxv.none.option") : t("fxv.load.copies", { k, n: small.length * k + 1 })}</option>)}
    </select></label>}
  </div>;
}

/** A small chart of 並べる: the pair's name, its last middle price and move, and its candles over the large chart's span. Pressing it makes it the large one. */
function MiniChart({ name, row, view, overlay, charts, pick, report, quote, live }: {
  quote?: Quote;
  /** The pair's live minutes, read as the list reads them (its middle and 前日比 the same as the list's row, also while closed). */
  live?: FxLive;
  /** The pair, or the pair and its copy number for 負荷の試し. */
  name: string; row: FxPairRow; view: View; overlay: Overlay; charts: number; pick: () => void; report: (name: string, t: Timing) => void;
}) {
  useLang();
  const synthetic = useSynthetic();
  const held = row.held!;
  const end = endOf(row, quote, live);
  const span = { from: view.from, to: view.to };
  const { kept, keptFrame, version, error, loading, waiting, timing, unlogged } = useBars(row.pair, view.frame, span, held.first_day, end, fxViewApi.bars, true, MINI_BARS);
  // As the list's row (EUR/GBP's card said 0.83675 −2.1 pips, its row 0.83369 −32.7 pips while closed).
  const n = pairNumbers(quote ? { ...row, last: { t: quote.now.t, bid: quote.now.bid, ask: quote.now.ask } } : row, live ?? quote?.live);
  const d = digits(row.pip_size);
  // The card says 合成 itself: with the cards side by side the page's top band and the large chart's mark are out of sight (the made-up pairs, or the install's synthetic data).
  const madeUp = row.synthetic === true || synthetic;
  return <section className={row.synthetic === true ? "fx-grid-card synthetic-data" : "fx-grid-card"} aria-label={t("fxv.mini.aria", { pair: pairText(row.pair) })}>
    <button type="button" className="link-button fx-grid-name" onClick={pick}>
      <strong>{pairText(row.pair)}</strong>
      {madeUp && <small className="fx-made-up" title={row.synthetic === true ? t("fxv.madeUp.title") : undefined}>{t("fxv.madeUp.tag")}</small>}
      <span className="num">{n.mid === null ? "—" : n.mid.toFixed(d)}</span>
      <span className={`num ${n.change === null ? "" : n.change > 0 ? "fx-up" : n.change < 0 ? "fx-down" : ""}`}>{n.change === null ? "" : `${n.change > 0 ? "+" : ""}${n.change.toFixed(1)} pips`}</span>
    </button>
    {error ? <p role="alert" className="fx-view-note">{error}</p>
      : <Candles waiting={waiting || loading} kept={kept} takenTo={row.last?.t} version={version} side={view.side} span={span} pip={row.pip_size} frame={keptFrame} first={held.first_day} end={end} overlay={overlay} quote={quote} compact label={pairText(row.pair)}
        onDraw={(ms, drawn, calc) => {
          report(name, { ...(timing ?? { server: 0, total: 0, bars: 0 }), draw: ms, shown: drawn, calc });
          const read = unlogged.current;
          if (read) {
            unlogged.current = undefined;
            fxViewApi.log({ pair: row.pair, mode: "grid", charts, ...read, draw_ms: ms, ...(calc ? { calc_ms: calc, lines: Object.values(overlay).filter(o => o.on).length } : {}) }).catch(() => {});
          }
        }} />}
  </section>;
}

/** The lines drawn on the price only (the panes below are left to the main chart). */
export const priceOnly = (o: Overlay): Overlay => Object.fromEntries(Object.entries(o).filter(([id]) => INDICATORS.find(d => d.id === id)?.where === "price"));

/** The longer frames laid over the main chart, coarsest first: 日足 and down, longer than the main one, four at most. */
export function upperFrames(main: FrameId): FrameId[] {
  const w = frameOf(main).width;
  return FRAMES.filter(f => f.width > w).map(f => f.id).reverse().slice(0, 4);
}

/** How many bars of its frame an upper chart shows. */
export const UPPER_BARS = 60;

/** The bars of a longer frame: the last 60 up to where the main chart ends, with what the main chart shows shaded; a click shows that frame large. */
function UpperChart({ row, frame, upTo, band, side, quote, overlay, pick }: {
  row: FxPairRow; frame: FrameId; upTo: number; band: { from: number; to: number }; side: Side; quote?: Quote; overlay: Overlay; pick: () => void;
}) {
  useLang();
  const held = row.held!;
  const end = endOf(row, quote);
  const w = frameOf(frame).width;
  // Show the last 60 bars kept: hours without bars (a weekend, a night) are closed up, so 60 bars' length of time held only a few bars
  // of 1時間 on a Monday (2026-11-30, the user: 上位足荒い). The read reaches AHEAD_DAYS further back, past a weekend or a holiday, so
  // that 60 bars are there to count (15分 on a Monday morning read only Monday's bars and stayed at 50, 2026-11-30).
  const byTime = upTo - UPPER_BARS * w;
  const read = { from: byTime - AHEAD_DAYS * DAY, to: upTo + 3 * w };
  const { kept, keptFrame, version, error, loading, waiting } = useBars(row.pair, frame, read, held.first_day, end, fxViewApi.bars, true, { priority: 1 });
  const from = keptFrame === frame ? lastBarsFrom(kept, upTo, UPPER_BARS, held.first_day) : undefined;
  const span = { from: from ?? byTime, to: read.to };
  return <section className="fx-upper-card" aria-label={t("fxv.upperCard.aria", { pair: pairText(row.pair), frame: frameOf(frame).label })}>
    <button type="button" className="link-button fx-grid-name" onClick={pick} title={t("fxv.upperCard.title", { frame: frameOf(frame).label })}><strong>{frameOf(frame).label}</strong></button>
    {error ? <p role="alert" className="fx-view-note">{error}</p>
      : <Candles waiting={waiting || loading} kept={kept} takenTo={row.last?.t} band={band} version={version} side={side} span={span} pip={row.pip_size} frame={keptFrame} first={held.first_day} end={end} overlay={overlay} quote={upTo >= end ? quote : undefined} compact short label={`${pairText(row.pair)} ${frameOf(frame).label}`} onDraw={() => {}} />}
  </section>;
}

/** The end of what there is of a pair: after the last bar taken in, or the newest live minute when that is later. */
function endOf(row: FxPairRow, quote?: Quote, seen?: FxLive): number {
  // The live minutes read as the list reads them, also while no quote comes (closed): a pair whose bars taken in stop days ago
  // (EUR/GBP, not among the pairs taken in) still has its live minutes up to now (its small chart was empty).
  // Of those, the finished minutes only (the Service joins them to the bars it returns); the minute being made counts with a quote.
  const live = quote?.live;
  const minute = Math.max(live?.bars.at(-1)?.t ?? -Infinity, live?.current?.t ?? -Infinity, seen?.bars.at(-1)?.t ?? -Infinity);
  // And the live minutes the Service keeps after the last minute taken in: while closed, the live rates come without them.
  return Math.max(row.last?.t ?? row.held!.last_day, row.live_to ?? -Infinity, minute) + MINUTE;
}

/** The last `range` up to `end` (all that is held for null), with RIGHT_BARS of the frame it is shown in empty on the right. */
export function initialSpan(first: number, end: number, range: number | null, frameFor: (length: number) => ChartFrameId) {
  const from = range === null ? first : Math.max(first, end - range);
  return { from, to: end + rightPad(frameFor(end - from)) };
}

const RIGHT_WIDE = 64;
const TOP = 10;
const BOTTOM_WIDE = 22;

/** The candles on a canvas, evenly spaced by bar (the hours without bars are closed up), with the last price at the right. */
export function Candles({ kept, trails, holding, trial, calls, shapes, shapePick, shapeTop, takenTo, band, closed, version, side, span, setSpan, pip, frame, first, end, onDraw, overlay, compact, short, label: name, quote, minSpan = 30 * MINUTE, inside = false, emptyAction, waiting = false, madeFrom, digits: decimals }: {
  /** The times the market is shut (a crypto symbol's weekly maintenance): no bars there, so a dashed line where the bars step over one. */
  closed?: { from: number; to: number }[];
  /** The swing points (a thin zigzag, with a small ring where each became known) and the candidate picked (its points, the open tip dotted, the band of its next point). */
  shapes?: Shapes; shapePick?: ShapeCandidate; shapeTop?: ShapeTop;
  /** A span of time shaded behind the candles (on a longer frame's chart: what the main chart shows). */
  band?: { from: number; to: number };
  /** The start of the last minute taken in (UTC ms): the live minutes after it only are added to the last bar held. */
  takenTo?: number;
  /** The calls written down for the pair (the newest 50): hollow marks where the bar they were filled in is. */
  calls?: FxCall[];
  /** The latest quote: a line at it, and the forming bar after the last one (made of the quotes seen since the page opened). */
  quote?: Quote;
  kept?: Kept; trial?: { marks: TradeMark[]; frame: FrameId }; version: number;
  /** 手動のトレーリング: each position's line (a step at each finished bar) and the bar whose close went past it. */
  trails?: Trail[]; side: Side; span: { from: number; to: number };
  /** The positions held in the pair now: a dot where each was opened, at its price, a line from it to the right and a badge there. */
  holding?: FxPosition[];
  /** Moves the span (wheel, drag, pinch, keys); a chart without it only shows. A pan or a zoom says so, for the frame 自動 picks. */
  setSpan?: (s: { from: number; to: number }, how?: "pan" | "zoom") => void;
  pip: number; frame: ChartFrameId; first: number; end: number; onDraw: (ms: number, shown: number, calc: number) => void; overlay: Overlay;
  /** The decimals the prices are written with, where the pip does not say it (a crypto symbol has a pip of 1 yen and trades to more decimals as XRP/JPY does). */
  digits?: number;
  /** The narrowest span a zoom goes to (ms): 30 minutes, or a minute on a chart with bars of seconds. */
  minSpan?: number;
  /** A frame of seconds picked by hand: a zoom keeps the span inside the rates written down and at most SECONDS_MOST bars (自動 goes on to minutes instead). */
  inside?: boolean;
  /** A small chart of the laid-out ones: shorter, no time labels and no readout. */
  compact?: boolean; label?: string;
  /** Lower still than a compact chart: the upper charts over the main one, so the main chart stays near the top. */
  short?: boolean;
  /** The main chart with no bar in its span (the crypto chart past the last minute bar): the chart says so, and this is put beside it (a button to where bars are). */
  emptyAction?: ReactNode;
  /** A small chart whose bars are being read or about to be: it says so in place of "no bars in this range". */
  waiting?: boolean;
  /**
   * The minutes after the last one taken in are made of the market's trades written down (a crypto symbol), not of live rates: they are told so
   * (not 「リアルタイム」), and a minute with no trade is an empty slot at its time (a market open all day has no closed hours to close up).
   */
  madeFrom?: "trades";
}) {
  useLang();
  const liveWord = t(madeFrom ? keyOf("cry.made") : keyOf("fxv.live"));
  const canvas = useRef<HTMLCanvasElement>(null);
  const box = useRef<HTMLDivElement>(null);
  // Bars of seconds (a crypto symbol's, made from the trades written down) write their times to the second.
  const seconds = frameOf(frame).width < MINUTE;
  const shape = useBarShape();
  const theme = useResolvedTheme();
  const [width, setWidth] = useState(800);
  const [hover, setHover] = useState<number>();
  // The price axis held by hand (2026-11-28, the user: 自動での伸び縮みやめようかなぁ): a drag on the price labels stretches it and
  // holds it there; a double click (or the button) gives it back to the bars in view. Not kept: a new frame or value starts on auto.
  const [held, setHeld] = useState<{ lo: number; hi: number }>();
  useEffect(() => setHeld(undefined), [frame, side]);
  // The price range last drawn and where (a drag on the axis starts from it).
  const drawnRange = useRef<{ lo: number; hi: number; top: number; bottom: number }>(undefined);
  // The price labels' room. A crypto symbol's yen prices run to 8 digits and more (15,635,541): the room grows with them, so they are not
  // cut at the right edge (2026-12-22, the small charts of 上位足 cut them).
  const labelRoom = pip >= 1 ? Math.ceil(priceText(kept?.bid[3]?.at(-1) ?? 0, decimals ?? 0).length * (compact ? 6 : 6.6) + 10) : 0;
  const RIGHT = Math.max(compact ? 52 : RIGHT_WIDE, labelRoom);
  const panes = INDICATORS.filter(d => d.where === "pane" && overlay[d.id]?.on).length;
  const paneHeight = compact ? 32 : 80;
  // A crypto symbol's bars carry their volume: a pane of its own under the indicator panes.
  const volumePane = kept?.volume ? paneHeight : 0;
  const pane = panes * paneHeight + volumePane;
  const height = (short ? 84 : compact ? 130 : width < 600 ? 300 : 440) + pane;
  const BOTTOM = compact ? 6 : BOTTOM_WIDE;
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    const measure = () => setWidth(Math.max(compact ? 120 : 280, Math.floor(el.clientWidth)));
    measure();
    const watch = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(measure);
    watch?.observe(el);
    return () => watch?.disconnect();
  }, []);
  // The bars inside the span.
  const shown = useMemo(() => {
    if (!kept) return undefined;
    let a = kept.t.findIndex(t => t >= span.from);
    if (a < 0) a = kept.t.length;
    let b = a;
    while (b < kept.t.length && kept.t[b] < span.to) b++;
    return { a, b, ohlc: sideOf(kept, side) };
  }, [kept, version, side, span.from, span.to]);
  // The lines over every bar held (so a line has its warm-up from the bars before the span when they are held).
  const calc = useRef(0);
  const lines: Lines = useMemo(() => {
    const started = performance.now();
    const out = shown && kept ? linesOf(kept.t, shown.ohlc, overlay, frame === "d1", overlay.spread?.on ? closeSpread(kept, pip) : undefined) : [];
    calc.current = Math.round((performance.now() - started) * 10) / 10;
    return out;
  }, [shown?.ohlc, overlay, frame, pip]);
  const plot = width - RIGHT;
  const n = shown ? shown.b - shown.a : 0;
  // Each bar drawn fainter for its spread (the wider, the fainter): New York's close widens it and drops the BID alone.
  const spread = useMemo(() => kept && shown ? spreadFaint(kept, shown.a, shown.b, pip, frameOf(frame).width) : [], [kept, version, shown, pip, frame]);
  const spreadSeen = spread.some(v => v <= SPREAD_SEEN);
  // The bars after the last one held (live minutes, or the quotes seen), when the last bar held is in view.
  const fresh = useMemo(() => quote && kept && shown && shown.b === kept.t.length && shown.b > 0
    ? liveBars(quote, kept.t[shown.b - 1], frameOf(frame).width, { o: shown.ohlc[0][shown.b - 1], h: shown.ohlc[1][shown.b - 1], l: shown.ohlc[2][shown.b - 1], c: shown.ohlc[3][shown.b - 1] }, side, takenTo) : [],
  [quote?.now.t, quote?.now.bid, quote?.live, kept, version, shown, frame, side, takenTo]);
  // The first bar held that is not all taken in (a minute in it after the last minute taken in), or none: the Service's bars run on
  // past `takenTo` with the live minutes joined, and those read apart from the bars taken in (2026-11-27, the user: 確定足と区別したい).
  const liveFrom = useMemo(() => {
    if (!kept || takenTo === undefined) return undefined;
    const width = frameOf(frame).width;
    let i = kept.t.length;
    while (i > 0 && kept.t[i - 1] + width - MINUTE > takenTo) i--;
    return i < kept.t.length ? i : undefined;
  }, [kept, version, frame, takenTo]);
  // Room for the bars of the whole span, so a span beyond the last bar leaves its right side empty; the bars after the
  // last one held follow it bar by bar (a gap of hours or days between them is closed up and marked, as the hours without bars are).
  // The last bar held with the live minutes inside it, and the live bars after it (each in its own slot).
  const merged = fresh[0]?.at === 0 ? fresh[0] : undefined;
  // Kept as one array while `fresh` is the same: `called` and the drawing below depend on it, and a new array at every render
  // made the chart draw at every render, each drawing setting a timing state and rendering again (a loop of 100+ drawings a second).
  const after = useMemo(() => merged ? fresh.slice(1) : fresh, [merged, fresh]);
  // `end` reaches the newest live minute, so the live bars count as bars of the span (the candles keep their width as they come).
  // The slot of a bar after the last one held, counted from the slot after it (-1: the last bar held itself, made whole with the live minutes): one
  // after another, or at its own time where the market is open all day (a minute with no trade stays an empty slot, not closed up).
  const slotOf = (x: LiveBar, k: number) => madeFrom ? x.at - 1 : k;
  const items = n + (madeFrom ? Math.max(0, after.at(-1)?.at ?? 0) : after.length);
  // The bars up to `end` (scaled when the span starts before the first bar), then the empty slots after it counted in bars of the
  // frame, so the room on the right is a number of bars whatever the width (RIGHT_BARS while the latest bar is in view).
  // Counted over the bars kept, not over the whole history: a span running past the bars read so far (a swipe ahead of the read)
  // leaves that part empty at the candles' width, rather than stretching the bars kept across it (it looked as a zoom, 2026-11-28).
  // (On the right only away from the latest bar: there the live bars after the bars kept fill the span up to `end`.)
  const keptRight = span.to >= end || !kept || kept.t.length === 0 ? end : Math.max(kept.to, kept.t[kept.t.length - 1] + frameOf(frame).width);
  // Where the bars begin in the span: not before the first bar held, the bars read, nor the first bar itself when it is in view (a read
  // whose first part has no bars, as the first tick held before the bars of seconds).
  const barsStart = Math.max(span.from, first, kept?.from ?? first, kept && shown && shown.a === 0 && shown.b > 0 ? kept.t[0] : -Infinity);
  const covered = Math.max(1, Math.min(span.to, end, keptRight) - barsStart);
  const slots = Math.max(items, Math.round(items * (Math.min(span.to, end) - span.from) / covered + blankBars(span.to, end, frameOf(frame).width)) || 1);
  const step = plot / Math.max(1, slots);
  // The slots before the first bar drawn, when the span begins before the bars (before the first bar held, before the bars of seconds
  // written down, or past the bars read so far while a swipe into the past waits for its read): the bars are drawn at their place in
  // the span, that part left empty on the left, not drawn from the left edge with the right side left empty (as if the newest
  // were missing). The drawing below is moved right by it; the pointer is counted from it.
  const lead = leadSlots(items, slots, span.from, barsStart, covered);
  const leadX = lead * step;
  // A crypto symbol's chart is drawn with a pip of 1 yen: its prices in whole yen unless the decimals it trades to are given (`decimals`).
  const digits = decimals ?? (pip >= 1 ? 0 : pip >= 0.01 ? 3 : 5);
  const fmt = (v: number) => pip >= 1 ? priceText(v, digits) : digits === 0 ? Math.round(v).toLocaleString("en-US") : v.toFixed(digits);
  // The bar of the shown frame a time falls in (the last bar beginning at or before it).
  const barAt = (t: number) => {
    if (!kept) return -1;
    let lo = 0, hi = kept.t.length;
    while (lo < hi) { const mid = (lo + hi) >> 1; if (kept.t[mid] <= t) lo = mid + 1; else hi = mid; }
    return lo - 1;
  };
  const marks = useMemo(() => {
    if (!trial || !shown || !kept || n === 0) return { shown: [] as { m: TradeMark; i: number; j: number }[], hidden: 0 };
    const lo = kept.t[shown.a], hi = shown.b < kept.t.length ? kept.t[shown.b] : Infinity;
    const inside = trial.marks.filter(m => m.entry >= lo && m.entry < hi);
    if (inside.length > markRoom(plot)) return { shown: [], hidden: inside.length };
    return { shown: inside.map(m => ({ m, i: barAt(m.entry), j: barAt(m.exit) })), hidden: 0 };
  }, [trial, shown, kept, n, plot]);
  // The calls written down: each at the bar it is filled in (the bar starting at its decision), among the bars held or the live ones after them.
  const called = useMemo(() => {
    if (!calls?.length || !shown || !kept || n === 0) return { shown: [] as { c: FxCall; x: number; price: number }[], hidden: 0 };
    const w = frameOf(frame).width, lastT = kept.t[kept.t.length - 1];
    const out: { c: FxCall; x: number; price: number }[] = [];
    for (const c of calls) {
      if (c.decided < lastT + w) {
        const i = barAt(c.decided);
        if (i < shown.a || i >= shown.b) continue;
        out.push({ c, x: (i - shown.a + .5) * step, price: c.price ?? shown.ohlc[3][i] });
      } else {
        const at = Math.floor((c.decided - lastT) / w);
        const k = after.findIndex(f => f.at === at);
        if (k < 0) continue;
        out.push({ c, x: (n + slotOf(after[k], k) + .5) * step, price: c.price ?? after[k].c });
      }
    }
    return out.length > markRoom(plot) ? { shown: [], hidden: out.length } : { shown: out, hidden: 0 };
  }, [calls, shown, kept, n, plot, step, after, frame]);

  useEffect(() => {
    const c = canvas.current;
    const g = c?.getContext?.("2d");
    if (!c || !g) return;
    const started = performance.now();
    const ratio = window.devicePixelRatio || 1;
    c.width = width * ratio; c.height = height * ratio;
    g.setTransform(ratio, 0, 0, ratio, 0, 0);
    g.clearRect(0, 0, width, height);
    if (!shown || n === 0) { onDraw(Math.round(performance.now() - started), 0, calc.current); return; }
    const { a, b, ohlc } = shown;
    let lo = Infinity, hi = -Infinity;
    for (let i = a; i < b; i++) { lo = Math.min(lo, ohlc[2][i]); hi = Math.max(hi, ohlc[1][i]); }
    // The forming bar and the latest quote, when the last bar held is in view.
    for (const x of fresh) { lo = Math.min(lo, x.l); hi = Math.max(hi, x.h); }
    const now = quote && fresh.length > 0 ? priceOf(quote.now, side) : undefined;
    if (now !== undefined) { lo = Math.min(lo, now); hi = Math.max(hi, now); }
    // The Strategy's fills and exits and the calls written down, in view: a fill at a wide spread (early morning) is past the bars' mids,
    // and was cut off the chart (2026-11-28, the user: シグナルの約定金額が画面外).
    for (const { m, i, j } of marks.shown) {
      if (i >= a && i < b) { lo = Math.min(lo, m.entryPrice); hi = Math.max(hi, m.entryPrice); }
      if (j >= a && j < b) { lo = Math.min(lo, m.exitPrice); hi = Math.max(hi, m.exitPrice); }
    }
    for (const { price } of called.shown) { lo = Math.min(lo, price); hi = Math.max(hi, price); }
    let pad = (hi - lo) * 0.06 || pip;
    lo -= pad; hi += pad;
    if (held) { lo = held.lo; hi = held.hi; pad = 0; }
    const priceBottom = height - BOTTOM - pane;
    drawnRange.current = { lo, hi, top: TOP, bottom: priceBottom };
    const y = (v: number) => TOP + (hi - v) / (hi - lo) * (priceBottom - TOP);
    // The words written inside the price area take their places here, so none is written over another; the band of the runs at the
    // foot (drawn later, where it must be) is held first.
    const room = new LabelRoom(TOP, priceBottom);
    if (shapes?.segments?.length && kept) room.hold(0, priceBottom - 12, plot, priceBottom);
    // Grid and price labels.
    g.font = compact ? "10px system-ui, sans-serif" : "11px system-ui, sans-serif";
    g.strokeStyle = tone("#e5e7eb"); g.fillStyle = tone("#6b7280"); g.lineWidth = 1;
    // A label under the tag of the latest price (drawn over the labels at the right) is left out, so it does not peek out from behind it
    // (2026-11-30, the user's screen: the top label showed half under the tag).
    const tagY = y(now ?? ohlc[3][b - 1]);
    for (let k = 0; k <= 4; k++) {
      const v = lo + (hi - lo) * k / 4;
      g.beginPath(); g.moveTo(0, Math.round(y(v)) + .5); g.lineTo(plot, Math.round(y(v)) + .5); g.stroke();
      if (Math.abs(y(v) - tagY) >= 14) g.fillText(fmt(v), plot + 4, y(v) + 4);
    }
    // The bars and what is laid over them, moved right by the empty slots before the first bar (`lead`), inside the plot; the price at
    // the right is drawn after, unmoved.
    g.save(); g.translate(leadX, 0); g.beginPath(); g.rect(-leadX, 0, plot, height); g.clip();
    // Time labels: about one per 110 px.
    const every = Math.max(1, Math.round(110 / step));
    const daily = frame === "d1";
    for (let i = a; i < b && !compact; i += every) {
      const x = (i - a + .5) * step;
      if (x > plot - 70) break;
      g.fillText(daily ? jstText(kept!.t[i]).slice(0, 10) : jstText(kept!.t[i], true, seconds).slice(5), x, height - 6);
    }
    // The span shaded (what the main chart shows), from the bar it begins in to the bar it ends in (or the right end).
    if (band && kept) {
      const i0 = Math.max(a, barAt(band.from)), lastHeld = kept.t[b - 1];
      const x0 = Math.max(0, (i0 - a) * step);
      const x1 = band.to > lastHeld + frameOf(frame).width ? plot : Math.min(plot, (Math.min(b - 1, barAt(band.to)) - a + 1) * step);
      if (x1 > x0) { g.fillStyle = tone("rgba(49,92,155,.09)"); g.fillRect(x0, TOP, x1 - x0, priceBottom - TOP); }
    }
    // The bars held that are not all taken in yet (the Service joins the live minutes after the last one taken in to the bars it
    // returns): on the faint ground of the live bars, from the first bar holding a minute after `takenTo` (a bar half taken in counts).
    const heldLive = liveFrom !== undefined && liveFrom < b ? Math.max(0, (Math.max(a, liveFrom) - a) * step) : undefined;
    if (heldLive !== undefined && heldLive < plot) {
      g.fillStyle = tone(LIVE_GROUND); g.fillRect(heldLive, TOP, Math.min(plot, (b - a) * step) - heldLive, priceBottom - TOP);
      if (!compact && Math.min(plot, (b - a) * step) - heldLive + (fresh.length > 0 ? plot : 0) > 70) {
        const at = room.place(heldLive + 4, priceBottom - 4, g.measureText(liveWord).width, 3);
        if (at !== undefined) { g.fillStyle = tone("#6b7280"); g.fillText(liveWord, heldLive + 4, at); }
      }
    }
    // Candles: blue both ways, rising hollow and falling filled.
    const body = Math.max(1, Math.min(12, step * .7));
    g.strokeStyle = tone("#315c9b"); g.fillStyle = tone("#315c9b");
    // Narrower than a pixel per bar: one high–low line per pixel column (the same picture, far fewer strokes).
    // A column is as faint as its faintest bar (the widest spread in it), the columns of one faintness in one stroke.
    if (step < 1) {
      const paths = new Map<number, Path2D>();
      let col = -1, h = -Infinity, l = Infinity, f = 1;
      const flush = () => {
        if (col < 0) return;
        const k = Math.round(f * 20) / 20;
        const p = paths.get(k) ?? new Path2D(); paths.set(k, p);
        p.moveTo(col + .5, y(h)); p.lineTo(col + .5, y(l) + 1);
      };
      for (let i = a; i < b; i++) {
        const c = Math.floor((i - a + .5) * step);
        if (c !== col) { flush(); col = c; h = -Infinity; l = Infinity; f = 1; }
        h = Math.max(h, ohlc[1][i]); l = Math.min(l, ohlc[2][i]); f = Math.min(f, spread[i - a] ?? 1);
      }
      flush();
      for (const [k, p] of paths) { g.globalAlpha = k; g.stroke(p); }
      g.globalAlpha = 1;
    }
    for (let i = step < 1 ? b : a; i < b; i++) {
      if (merged && i === b - 1 && now !== undefined) continue;
      const x = Math.round((i - a + .5) * step) + .5;
      const [o, h, l, cl] = [ohlc[0][i], ohlc[1][i], ohlc[2][i], ohlc[3][i]];
      g.globalAlpha = spread[i - a] ?? 1;
      drawBar(g, shape, x, y, o, h, l, cl, body, "#315c9b", cl >= o);
      g.globalAlpha = 1;
    }
    const names = drawPrice(g, lines, a, b, step, y, plot, TOP, priceBottom, ohlc, lo + pad, hi - pad, digits, compact ?? false, room);
    lines.filter(l => l.def.where === "pane").forEach((l, k) => drawPane(g, l, a, b, step, plot, priceBottom + k * paneHeight + (compact ? 3 : 6), priceBottom + (k + 1) * paneHeight, compact ?? false));
    if (volumePane && kept?.volume) drawVolume(g, kept.volume, a, b, step, plot, priceBottom + panes * paneHeight + (compact ? 3 : 6), priceBottom + panes * paneHeight + paneHeight, compact ?? false);
    // The market shut between two bars (a crypto symbol's maintenance): a dashed line between them, over the price and the panes.
    if (closed?.length && kept) {
      g.save(); g.strokeStyle = tone("#9ca3af"); g.setLineDash([3, 3]); g.lineWidth = 1;
      for (let i = Math.max(a, 1); i < b; i++) {
        const was = kept.t[i - 1], at = kept.t[i];
        if (!closed.some(w => w.from >= was && w.from < at)) continue;
        const x = Math.round((i - a) * step) + .5;
        g.beginPath(); g.moveTo(x, TOP); g.lineTo(x, height - BOTTOM); g.stroke();
      }
      g.restore();
    }
    // The Strategy's trades: the judged bar shaded when it is longer than the bars shown, a triangle at the fill, a circle at the exit.
    const strategyWidth = trial ? frameOf(trial.frame).width : 0;
    // Inside the price axis only: a trade whose fill or exit is off the bars in view (or past their range) is cut at the axis' ends,
    // not drawn over the time labels or above the chart.
    g.save(); g.beginPath(); g.rect(0, TOP, plot, priceBottom - TOP); g.clip();
    for (const { m, i, j } of marks.shown) {
      const xi = (i - a + .5) * step, xj = (j - a + .5) * step;
      if (strategyWidth > frameOf(frame).width) {
        const from = barAt(m.entry - strategyWidth);
        g.fillStyle = tone("rgba(49,92,155,.12)");
        g.fillRect((from + 1 - a) * step, TOP, Math.max(1, (i - from - 1) * step), priceBottom - TOP);
      }
      const colour = m.won ? "#1f6fb5" : "#d9731a";
      g.strokeStyle = tone(colour); g.fillStyle = tone(colour); g.setLineDash([3, 3]);
      g.beginPath(); g.moveTo(xi, y(m.entryPrice)); g.lineTo(xj, y(m.exitPrice)); g.stroke(); g.setLineDash([]);
      const up = m.side === "long", ty = y(m.entryPrice) + (up ? 10 : -10);
      g.beginPath(); g.moveTo(xi, ty + (up ? -7 : 7)); g.lineTo(xi - 5, ty + (up ? 2 : -2)); g.lineTo(xi + 5, ty + (up ? 2 : -2)); g.closePath(); g.fill();
      g.beginPath(); g.arc(xj, y(m.exitPrice), 3.5, 0, Math.PI * 2); g.fill();
    }
    // The calls written down (hollow, dark): a triangle for an entry (up to buy, down to sell), a square for an exit.
    g.strokeStyle = tone("#111827"); g.fillStyle = tone("#fff"); g.lineWidth = 1.5;
    // With the calls of more than one Strategy on the pair, each mark carries its Strategy's id (the same ink for all: no colour
    // stands for a Strategy), written after the marks so they never cover it.
    const tagged = new Set(called.shown.map(x => x.c.strategy.id)).size > 1;
    for (const { c, x, price } of called.shown) {
      const py = y(price);
      g.beginPath();
      if (c.entry) {
        const up = c.side === "long", ty = py + (up ? 12 : -12);
        g.moveTo(x, ty + (up ? -7 : 7)); g.lineTo(x - 6, ty + (up ? 3 : -3)); g.lineTo(x + 6, ty + (up ? 3 : -3)); g.closePath();
      } else g.rect(x - 4, py - 4, 8, 8);
      g.fill(); g.stroke();
    }
    if (tagged && !compact) {
      g.font = "10px system-ui, sans-serif"; g.fillStyle = tone("#111827");
      for (const { c, x, price } of called.shown) {
        const py = y(price), want = c.entry ? (c.side === "long" ? py + 30 : py - 22) : py + 16, w = g.measureText(c.strategy.id).width;
        const at = room.place(x - w / 2, want, w, 1);
        if (at !== undefined) g.fillText(c.strategy.id, x - w / 2, at);
      }
      g.font = "11px system-ui, sans-serif";
    }
    if (shapes && kept) {
      // Inside the price axis only: a line to a level past the bars drawn (a pattern's target) is cut at the axis' ends
      // rather than drawn over the time labels or the pane under it.
      g.save(); g.beginPath(); g.rect(0, TOP, width, priceBottom - TOP); g.clip();
      if (shapes.segments) drawSegments(g, shapes.segments, t => { const i = barAt(t); return i < 0 ? 0 : Math.min(plot, (i - a + .5) * step); }, plot, TOP, priceBottom);
      drawShapes(g, shapes, shapePick, shapeTop, t => { const i = barAt(t); return i < a || i >= b ? undefined : (i - a + .5) * step; },
        t => { const i = barAt(t); return i < 0 ? undefined : (i - a + .5) * step; }, y, plot, TOP, priceBottom, digits, room);
      g.restore();
    }
    // The names of the lines over the candles, after the shapes' words (a name never pushes those away), by the end of each line.
    // A name never goes over the candles either (with SMA, BB and 一目 on, 「BB中心20」 and 「遅行」 sat on them).
    if (!compact) nameLines(g, names, y, plot, TOP, priceBottom, room, (l, r) => barsUnder(ohlc, a, b, step, l, r, y));
    if (holding?.length && kept && !compact) {
      g.save(); g.beginPath(); g.rect(0, TOP, plot, priceBottom - TOP); g.clip();
      // A position opened after the last bar held (its bar not taken in yet): its dot goes in the slot after that bar, where the live bars are drawn.
      const past = (t: number) => b === kept.t.length && kept.t.length > 0 && t >= kept.t[kept.t.length - 1] + frameOf(frame).width;
      drawHolding(g, holding, t => { if (past(t)) return Math.min(plot, (b - a + .5) * step); const i = barAt(t); return i < a ? -Infinity : i >= b ? undefined : (i - a + .5) * step; }, y, plot, TOP, priceBottom, digits, room);
      g.restore();
    }
    if (trails?.length && kept) {
      g.save(); g.beginPath(); g.rect(0, TOP, plot, priceBottom - TOP); g.clip();
      drawTrails(g, trails, t => { const i = barAt(t); return i < a || i >= b ? undefined : (i - a) * step; }, step, y, plot, TOP, priceBottom, digits);
      g.restore();
    }
    g.lineWidth = 1;
    g.restore();
    // The forming bar (grey, after the last bar) and the latest quote: a dashed line and its label at the right.
    if (now !== undefined) {
      // The bars after the last one held: finished ones from the live rates in the candles' blue (paler when rates may be missing), the forming one grey.
      // Bars missing between the last bar held and the first live one: a dashed line and how long is missing.
      // Bars of seconds: a second whose rate did not change has no bar, so only a quiet of SECONDS_QUIET_MS or more is marked (the note's
      // 15秒, as the Service's gaps); the bars after the last held are left to the rates seen for up to a minute.
      const missing = after.length > 0 ? after[0].at - 1 : 0;
      if (missing > 0 && (!isSecondFrame(frame) || missing * frameOf(frame).width >= SECONDS_QUIET_MS)) {
        const gx = Math.round((b - a) * step) + .5;
        g.strokeStyle = tone("#b45309"); g.setLineDash([2, 3]);
        g.beginPath(); g.moveTo(gx, TOP); g.lineTo(gx, priceBottom); g.stroke(); g.setLineDash([]);
        if (!compact) {
          const text = t("fxv.gap", { ago: ago(missing * frameOf(frame).width) }), x = Math.max(2, gx - 90), at = room.place(x, TOP + 12, g.measureText(text).width, 3);
          if (at !== undefined) { g.fillStyle = tone("#b45309"); g.fillText(text, x, at); }
        }
      }
      // The bars made from the live rates (not taken in yet) on a faint ground, so they read apart from the bars taken in.
      if (fresh.length > 0) {
        const slot0 = slotOf(fresh[0], merged ? -1 : 0), slot1 = slotOf(fresh[fresh.length - 1], merged ? fresh.length - 2 : fresh.length - 1);
        const x0 = Math.max(0, (b - a + (madeFrom ? slot0 : merged ? -1 : 0)) * step), x1 = Math.min(plot, (b - a + (madeFrom ? slot1 + 1 : merged ? fresh.length - 1 : fresh.length)) * step);
        // The part already on the ground of the bars held (above) is not laid twice.
        const from = heldLive !== undefined ? Math.max(x0, (b - a) * step) : x0;
        if (x1 > from) {
          g.fillStyle = tone(LIVE_GROUND); g.fillRect(from, TOP, x1 - from, priceBottom - TOP);
          if (!compact && heldLive === undefined && x1 - x0 > 70) {
            const at = room.place(x0 + 4, priceBottom - 4, g.measureText(liveWord).width, 3);
            if (at !== undefined) { g.fillStyle = tone("#6b7280"); g.fillText(liveWord, x0 + 4, at); }
          }
        }
      }
      // The last bar held, made whole with the live minutes inside it, takes its own slot; the bars after it the next ones.
      fresh.forEach((x, k) => {
        const px = Math.round((b - a + (madeFrom ? x.at - 1 : merged ? k - 1 : k) + .5) * step) + .5;
        if (px >= plot) return;
        const colour = x.forming ? "#6b7280" : x.gap ? "rgba(49,92,155,.45)" : "#315c9b";
        // As faint as the bars held for their spread (2026-11-29, the user: 箱、ローソクもスプレッド悪い時は薄く); a day's bar never.
        // The last bar held, made whole with the live minutes, is as faint as the fainter of the two.
        const own = x.spread !== undefined && frameOf(frame).width < DAY ? faintOf(x.spread / pip) : 1;
        g.globalAlpha = Math.min(own, x.at === 0 ? spread[b - 1 - a] ?? 1 : 1);
        drawBar(g, shape, px, y, x.o, x.h, x.l, x.c, body, colour, !x.forming && x.c >= x.o);
        g.globalAlpha = 1;
      });
      g.restore();
      g.strokeStyle = tone("#111827"); g.setLineDash([3, 3]);
      g.beginPath(); g.moveTo(0, Math.round(y(now)) + .5); g.lineTo(plot, Math.round(y(now)) + .5); g.stroke(); g.setLineDash([]);
      g.fillStyle = tone("#111827"); g.fillRect(plot, y(now) - 8, RIGHT, 16);
      g.fillStyle = tone("#fff"); g.fillText(fmt(now), plot + 4, y(now) + 4);
      onDraw(Math.round((performance.now() - started) * 10) / 10, n, calc.current);
      return;
    }
    g.restore();
    // The last shown close: a thin line to the right edge and its label.
    const last = ohlc[3][b - 1];
    g.strokeStyle = tone("rgba(49,92,155,.45)"); g.setLineDash([]);
    g.beginPath(); g.moveTo(0, Math.round(y(last)) + .5); g.lineTo(plot, Math.round(y(last)) + .5); g.stroke();
    g.fillStyle = tone("#315c9b"); g.fillRect(plot, y(last) - 8, RIGHT, 16);
    g.fillStyle = tone("#fff"); g.fillText(fmt(last), plot + 4, y(last) + 4);
    onDraw(Math.round((performance.now() - started) * 10) / 10, n, calc.current);
  }, [shown, width, height, step, leadX, marks, called, lines, fresh, liveFrom, spread, band?.from, band?.to, shapes, shapePick, shapeTop, shape, theme, trails, holding, held, digits]);

  // Wheel and pinch zoom around the pointer, drag and arrow keys pan; the span stays inside what is held (with room).
  const secs = inside && isSecondFrame(frame);
  // The widest span: all that is held with a little room (a frame of seconds picked by hand: at most SECONDS_MOST of its bars).
  const all = (end - first) * 1.1 + rightPad(frame);
  const widest = Math.max(minSpan, secs ? Math.min(SECONDS_MOST * frameOf(frame).width, all) : all);
  const bounds = { end, first, widest, minSpan, pad: rightPad(frame) };
  const clamp = (from: number, to: number) => clampSpan(from, to, bounds);
  // The time under the pointer: the bar drawn there (the bars are evenly spaced, not the hours), else the span's own time.
  const timeAt = (fraction: number) => {
    const i = shown ? shown.a + Math.floor(fraction * slots - lead) : -1;
    return kept && shown && i >= shown.a && i < shown.b ? kept.t[i] : span.from + (span.to - span.from) * fraction;
  };
  const zoom = (fraction: number, factor: number) => {
    const d = (span.to - span.from) * factor;
    if (span.to >= end && span.from < end) { setSpan?.(zoomAtLatest(span, factor, bounds), "zoom"); return; }
    const at = timeAt(fraction);
    setSpan?.(clamp(at - d * fraction, at - d * fraction + d), "zoom");
  };
  // A pan moves by bars, not hours: the bars are drawn evenly spaced with the hours without bars closed up (nights, weekends, the
  // minutes missing while the Service was restarted), so a move by time would jump the candles as such a gap passes the edges and
  // change their width (2026-11-27, the user: 入れ替えの時の窓抜けでスクロールの動きとか変). Parts of a bar are kept until whole.
  const panRest = useRef(0);
  const pan = (fraction: number) => {
    const d = span.to - span.from;
    if (!kept || !shown || kept.t.length === 0) { setSpan?.(clamp(span.from + d * fraction, span.to + d * fraction), "pan"); return; }
    const by = fraction * slots + panRest.current, whole = Math.trunc(by);
    panRest.current = by - whole;
    if (whole === 0) return;
    const w = frameOf(frame).width, t = kept.t, len = t.length;
    // The time of the bar at an index, counted on in bars of the frame before the first bar and after the last.
    const at = (i: number) => i < 0 ? t[0] + i * w : i >= len ? t[len - 1] + (i - len + 1) * w : t[i];
    // The span as bar places: its first bar and as many slots as it draws (the room on the right counted in bars too).
    const ia = shown.a + whole, ib = shown.a + slots + whole;
    // Only over bars read: where the span runs past the bars read so far (on the left while the earlier bars are still being read,
    // or on the right short of the latest bar), it moves by time as before, until they are read (2026-11-27: held ← went on
    // shrinking the bars in view at the left end of the bars read).
    const leftRead = ia >= 0 && span.from >= t[0], rightRead = ib < len || t[len - 1] + w >= end;
    if (!leftRead || !rightRead) { panRest.current = 0; setSpan?.(clamp(span.from + d * fraction, span.to + d * fraction), "pan"); return; }
    const from = at(ia), to = at(ib);
    setSpan?.(clamp(from, Math.max(to, from + minSpan)), "pan");
  };
  const pointers = useRef(new Map<number, number>());
  const last = useRef<{ x?: number; y?: number; gap?: number }>({});
  // As the Strategy's charts (chartWindow): a pinch or Ctrl+wheel zooms, a sideways swipe or a drag pans, and an upright wheel
  // scrolls the page, except over the time axis under the chart, where it zooms (as does an upright drag there, by mouse or finger).
  const axis = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const c = canvas.current, band = axis.current;
    if (!c || !setSpan) return;
    const zoomBy = (e: WheelEvent) => {
      const r = c.getBoundingClientRect();
      zoom(Math.min(1, Math.max(0, (e.clientX - r.left) / plot)), Math.exp(Math.max(-0.5, Math.min(0.5, e.deltaY * (e.ctrlKey ? 0.01 : 0.002)))));
    };
    const wheel = (e: WheelEvent) => {
      if (e.ctrlKey) { e.preventDefault(); zoomBy(e); }
      else if (Math.abs(e.deltaX) > Math.abs(e.deltaY)) { e.preventDefault(); pan(e.deltaX / plot); }
    };
    const bandWheel = (e: WheelEvent) => {
      e.preventDefault();
      if (Math.abs(e.deltaX) > Math.abs(e.deltaY)) pan(e.deltaX / plot); else zoomBy(e);
    };
    c.addEventListener("wheel", wheel, { passive: false });
    band?.addEventListener("wheel", bandWheel, { passive: false });
    // As on the Strategy's charts: while the pointer is over the chart, the browser's sideways overscroll (a trackpad's
    // two-finger swipe going back in the history) is off, so a swipe into the past moves the chart, not the page.
    for (const el of [c, band]) { el?.addEventListener("mouseenter", holdOverscroll); el?.addEventListener("mouseleave", releaseOverscroll); }
    return () => {
      c.removeEventListener("wheel", wheel); band?.removeEventListener("wheel", bandWheel);
      for (const el of [c, band]) { el?.removeEventListener("mouseenter", holdOverscroll); el?.removeEventListener("mouseleave", releaseOverscroll); }
    };
  });
  // A chart removed under the pointer sends no mouseleave.
  useEffect(() => releaseOverscroll, []);
  // An upright drag on the time axis: up narrows the span (zooms in), down widens it, around where the drag began.
  const axisDrag = useRef<{ y: number; fraction: number }>(undefined);
  const axisDown = (e: React.PointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    e.currentTarget.setPointerCapture?.(e.pointerId);
    const r = e.currentTarget.getBoundingClientRect();
    axisDrag.current = { y: e.clientY, fraction: Math.min(1, Math.max(0, (e.clientX - r.left) / plot)) };
  };
  const axisMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const was = axisDrag.current;
    if (!was || Math.abs(e.clientY - was.y) < 2) return;
    zoom(was.fraction, Math.exp(Math.max(-0.5, Math.min(0.5, (e.clientY - was.y) * 0.01))));
    axisDrag.current = { ...was, y: e.clientY };
  };
  const axisUp = () => { axisDrag.current = undefined; };
  // An upright drag on the price labels: down widens the prices shown (the bars shrink), up narrows them, around the middle; the axis is then held.
  const priceDrag = useRef<{ y: number; lo: number; hi: number }>(undefined);
  const priceDown = (e: React.PointerEvent<HTMLDivElement>) => {
    const r = held ?? drawnRange.current;
    if (!r) return;
    e.preventDefault();
    e.currentTarget.setPointerCapture?.(e.pointerId);
    priceDrag.current = { y: e.clientY, lo: r.lo, hi: r.hi };
  };
  const priceMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const was = priceDrag.current;
    if (!was || Math.abs(e.clientY - was.y) < 2) return;
    setHeld(stretched(was, e.clientY - was.y));
  };
  const priceUp = () => { priceDrag.current = undefined; };
  const down = (e: React.PointerEvent<HTMLCanvasElement>) => {
    // A drag that leaves the chart must not select the page's text.
    e.preventDefault();
    e.currentTarget.focus?.();
    e.currentTarget.setPointerCapture?.(e.pointerId);
    pointers.current.set(e.pointerId, e.clientX);
    last.current = { x: e.clientX, y: e.clientY, gap: gapOf(pointers.current) };
  };
  const move = (e: React.PointerEvent<HTMLCanvasElement>) => {
    const r = e.currentTarget.getBoundingClientRect();
    const fraction = (e.clientX - r.left) / plot;
    if (!pointers.current.has(e.pointerId)) {
      setHover(shown && fraction >= 0 && fraction < 1 && fraction * slots >= lead ? shown.a + Math.floor(fraction * slots - lead) : undefined);
      return;
    }
    pointers.current.set(e.pointerId, e.clientX);
    if (pointers.current.size === 2) {
      const gap = gapOf(pointers.current);
      if (last.current.gap && gap) zoom(Math.min(1, Math.max(0, fraction)), last.current.gap / gap);
      last.current.gap = gap;
    } else if (last.current.x !== undefined) {
      pan(-(e.clientX - last.current.x) / plot);
      last.current.x = e.clientX;
      // While the axis is held, a mouse drag moves the prices too (a finger's upright move scrolls the page, so it is left alone).
      const r = drawnRange.current;
      if (held && r && e.pointerType === "mouse" && last.current.y !== undefined) {
        const d = (e.clientY - last.current.y) / (r.bottom - r.top) * (held.hi - held.lo);
        if (d !== 0) setHeld({ lo: held.lo + d, hi: held.hi + d });
      }
      last.current.y = e.clientY;
    }
  };
  const up = (e: React.PointerEvent<HTMLCanvasElement>) => { pointers.current.delete(e.pointerId); last.current = { x: [...pointers.current.values()][0] }; };
  const key = (e: React.KeyboardEvent) => {
    const act: Record<string, () => void> = { ArrowLeft: () => pan(-0.1), ArrowRight: () => pan(0.1), "+": () => zoom(0.5, 0.8), "=": () => zoom(0.5, 0.8), "-": () => zoom(0.5, 1.25) };
    if (act[e.key]) { e.preventDefault(); act[e.key](); }
  };
  const h = hover !== undefined && kept && shown && hover < shown.b ? hover : undefined;
  const near = h === undefined ? undefined : marks.shown.find(x => Math.abs(x.i - h) * step <= Math.max(6, step / 2));
  const hx = h === undefined || !shown ? undefined : (h - shown.a + .5) * step;
  const nearCall = hx === undefined ? undefined : called.shown.find(x => Math.abs(x.x - hx) <= Math.max(6, step / 2));
  const told = nearCall ? callText(nearCall.c, digits) : near && trial ? signalText(near.m, trial.frame, digits) : undefined;
  // The pair's last bar: of those read, or the last taken in when none was read.
  const lastHeld = kept && kept.t.length > 0 ? kept.t[kept.t.length - 1] : takenTo;
  return <div ref={box} className="fx-view-candles">
    {/* Above the chart: the time axis strip is placed at the bottom of this box, so nothing may follow the canvas. */}
    {!compact && <MarkKey madeFrom={madeFrom} spread={spreadSeen} live={fresh.length > 0 || (liveFrom !== undefined && shown !== undefined && liveFrom < shown.b)} trades={marks.shown.length > 0} calls={called.shown.length > 0} shapes={Boolean(shapes)} top={Boolean(shapeTop)} pick={Boolean(shapePick)} segments={Boolean(shapes?.segments?.length)} trailsShown={Boolean(trails?.some(t => t.line.length > 0))} holding={holding?.length ? side : undefined} />}
    {marks.hidden > 0 && <p role="status" className="muted fx-view-note">{t("fxv.marks.hidden", { n: num(marks.hidden) })}</p>}
    {called.hidden > 0 && <p role="status" className="muted fx-view-note">{t("fxv.calls.hidden", { n: num(called.hidden) })}</p>}
    {!compact && <p className="fx-view-readout" aria-live="off">{told ?? (h !== undefined
      ? t("fxv.readout.bar", { at: jstText(kept!.t[h], true, seconds), o: fmt(shown!.ohlc[0][h]), h: fmt(shown!.ohlc[1][h]), l: fmt(shown!.ohlc[2][h]), c: fmt(shown!.ohlc[3][h]), lines: lineValues(lines, h, digits) })
      : n > 0 ? t("fxv.readout.span", { from: jstText(kept!.t[shown!.a], true, seconds), to: jstText(after.length > 0 ? kept!.t[shown!.b - 1] + after.at(-1)!.at * frameOf(frame).width : kept!.t[shown!.b - 1], true, seconds), frame: frameOf(frame).label, bars: barsText(items), live: after.length > 0 ? t("fxv.readout.live", { bars: barsText(after.length) }) : "" }) : kept && !emptyAction ? t("fxv.readout.empty") : "\u00a0")}</p>}
    {compact ? <canvas ref={canvas} role="img" style={{ width, height }} aria-label={t("fxv.candles.aria.named", { name: name ?? "", frame: frameOf(frame).label, bars: barsText(n) })} />
      : <canvas ref={canvas} role="img" tabIndex={0} style={{ width, height }} onKeyDown={key}
      aria-label={n > 0 ? t("fxv.candles.aria", { frame: frameOf(frame).label, bars: barsText(n), from: jstText(kept!.t[shown!.a], true, seconds), to: jstText(kept!.t[shown!.b - 1], true, seconds) }) : t("fxv.candles.aria.none")}
      onPointerDown={down} onPointerMove={move} onPointerUp={up} onPointerCancel={up} onPointerLeave={() => setHover(undefined)} />}
    {/* A small chart with no bar in its span says so (a pair not taken in up to the span of the large one, while the market is shut). */}
    {/* Also when nothing was read: a span after the pair's end is not asked for (useBars), so there are no bars held to tell by. */}
    {(emptyAction || (compact && fresh.length === 0)) && (kept || end < span.from) && n === 0 && <p role="status" className="muted fx-view-empty" style={{ top: TOP, width: plot }}>
      {waiting && !emptyAction ? t("fxv.loading") : <>{t("fxv.empty")}{lastHeld !== undefined && lastHeld < span.from && <span className="fx-view-empty-last">{t("fxv.empty.last", { at: jstText(lastHeld) })}</span>}{emptyAction}</>}</p>}
    {!compact && setSpan && <div className="fx-view-yaxis" data-testid="price-axis" style={{ left: plot, top: TOP, width: RIGHT, height: height - BOTTOM - pane - TOP }}
      title={t("fxv.yaxis.title")}
      onPointerDown={priceDown} onPointerMove={priceMove} onPointerUp={priceUp} onPointerCancel={priceUp} onDoubleClick={() => setHeld(undefined)} />}
    {!compact && held && <button type="button" className="secondary fx-view-yauto" style={{ right: RIGHT + 4, top: TOP + 2 }} onClick={() => setHeld(undefined)}>{t("fxv.yauto")}</button>}
    {!compact && setSpan && <div ref={axis} className="fx-view-axis" style={{ width: plot, height: BOTTOM }} title={t("fxv.axis.title")}
      onPointerDown={axisDown} onPointerMove={axisMove} onPointerUp={axisUp} onPointerCancel={axisUp} />}
  </div>;
}

/** What the marks on the chart are, only those drawn now (folded; the words say what a mark is, never what it means for a trade). */
export function MarkKey({ madeFrom, spread, live, trades, calls, shapes, top, pick, segments, trailsShown, holding }: { madeFrom?: "trades"; spread?: boolean; live: boolean; trades: boolean; calls: boolean; shapes: boolean; top: boolean; pick: boolean; segments?: boolean; trailsShown?: boolean; holding?: Side }) {
  useLang();
  // Once the key has been shown, its line keeps its place when nothing is drawn (the chart moved to the past, where there is no live bar and
  // no mark in view): the chart under it does not move up by the line and down again when it is moved back (about 20px).
  // The place is the height it last had, opened or folded, and an opened key comes back opened.
  const seen = useRef(false), height = useRef(0), box = useRef<HTMLDetailsElement>(null);
  const [open, setOpen] = useState(false);
  const drawn = !(!spread && !live && !trades && !calls && !shapes && !trailsShown && !holding);
  useLayoutEffect(() => { if (drawn && box.current) height.current = box.current.getBoundingClientRect().height; });
  if (!drawn) return seen.current ? <div className="fx-mark-key fx-mark-key-room" aria-hidden="true" style={height.current ? { minHeight: height.current } : undefined} /> : null;
  seen.current = true;
  return <details className="fx-mark-key" ref={box} open={open} onToggle={e => setOpen(e.currentTarget.open)}>
    <summary>{t("fxk.title")}</summary>
    <ul>
      {spread && <li>{tn("fxk.spread", { glyph: <span className="fx-key-glyph fx-key-spread">▮</span>, spread: <Term name={TERM.spread} />, full: SPREAD_FULL, pips: <Term name={TERM.pips} /> })}</li>}
      {live && <li>{tn(madeFrom ? keyOf("cry.key.made") : keyOf("fxk.live"), { glyph: <span className="fx-key-glyph fx-key-live">▮</span> })}</li>}
      {trades && <li>{tn("fxk.trades", { g1: <span className="fx-key-glyph fx-key-trade">▲▼</span>, g2: <span className="fx-key-glyph fx-key-trade">●</span> })}</li>}
      {calls && <li>{tn("fxk.calls", { g1: <span className="fx-key-glyph">△▽</span>, g2: <span className="fx-key-glyph">□</span> })}</li>}
      {shapes && <li>{tn("fxk.shapes", { g1: <span className="fx-key-glyph fx-key-shape">╱╲</span>, g2: <span className="fx-key-glyph fx-key-shape">○</span> })}</li>}
      {shapes && top && <li>{tn("fxk.top", { g1: <span className="fx-key-glyph fx-key-shape">{t("fxk.glyph.dow")}</span>, g2: <span className="fx-key-glyph fx-key-shape">{t("fxk.glyph.reversal")}</span> })}</li>}
      {holding && <li>{tn("fxk.holding", { glyph: <span className="fx-key-glyph">●─</span>, side: t(holding === "mid" ? keyOf("fxk.side.mid") : holding === "bid" ? keyOf("fxk.side.bid") : keyOf("fxk.side.ask")), shift: t(holding === "mid" ? keyOf("fxk.shift.mid") : holding === "bid" ? keyOf("fxk.shift.bid") : keyOf("fxk.shift.ask")) })}</li>}
      {trailsShown && <li>{tn("fxk.trails", { g1: <span className="fx-key-glyph">┅</span>, g2: <span className="fx-key-glyph">◇</span> })}</li>}
      {segments && <li>{tn("fxk.segments", { glyph: <span className="fx-key-glyph fx-key-shape">▬</span> })}</li>}
      {shapes && pick && <li>{tn("fxk.pick", { glyph: <span className="fx-key-glyph fx-key-shape">●</span> })}</li>}
    </ul>
  </details>;
}

/** The Strategies bound to each pair, in the order bound (up to four a pair). */
export function boundOf(watched: FxWatched): Record<string, FxWatchRow[]> {
  return Object.fromEntries(Object.entries(watched.pairs ?? {}).flatMap(([pair, of]) => of.bindings?.length ? [[pair, of.bindings]] : []));
}

/** The name of a Strategy among those offered, or its id. */
const nameOf = (names: StrategyVersion[], id: string) => names.find(n => n.strategy_id === id)?.name ?? id;

/**
 * The list's column of a pair's signals: none bound, all off, on with nothing yet, or the newest call of those on;
 * with more than one bound, how many are on and whose the newest call is.
 */
export function watchText(ws: FxWatchRow[] | undefined): string {
  if (!ws?.length) return "—";
  const on = ws.filter(w => w.signal);
  const count = ws.length > 1 ? t("fxs.count", { on: on.length, n: ws.length }) : "";
  if (on.length === 0) return ws.length > 1 ? t("fxs.allOff", { n: ws.length }) : t("fxs.off");
  const last = on.flatMap(w => w.calls.slice(0, 1)).sort((a, b) => b.decided - a.decided)[0];
  return last ? t("fxs.last", { count, word: last.entry ? t(last.side === "long" ? keyOf("fxs.entry.long") : keyOf("fxs.entry.short")) : t("fxs.close"), at: jstText(last.decided).slice(5), who: ws.length > 1 ? t("fxs.who", { id: last.strategy.id }) : "" }) : t("fxs.none", { state: ws.length > 1 ? t("fxs.onOf", { on: on.length, n: ws.length }) : t("fxs.on") });
}

/**
 * The side each Strategy bound last entered on by its calls (an entry not closed by a later exit), for the pairs where two hold
 * opposite sides at once (design 2026-12-04-fx-watch-multi-strategy §4: told as a fact, nothing netted or skipped).
 */
export function heldSides(ws: FxWatchRow[]): { id: string; side: "long" | "short" }[] {
  return ws.flatMap(w => { const last = w.calls.find(c => c.strategy.id === w.strategy.id && c.strategy.version === w.strategy.version); return w.signal && last?.entry ? [{ id: w.strategy.id, side: last.side }] : []; });
}

const REASON = { STOP: keyOf("fx.reason.stop"), TAKE: keyOf("fx.reason.take"), EXIT: keyOf("fx.reason.exit"), MAX_BARS: keyOf("fx.reason.maxBars"), TIME: keyOf("fx.reason.time") } as const;
const reasonText = (r: string | null | undefined) => (r && r in REASON ? t(REASON[r as keyof typeof REASON]) : r) ?? "";
/** A call in a word or two: 買いで建て, 売りで建て, 決済（利確）. */
export function callWord(c: FxCall): string {
  return c.entry ? t(c.side === "long" ? keyOf("fxs.call.long") : keyOf("fxs.call.short")) : t("fxs.call.close", { reason: reasonText(c.reason) });
}

/** Why the signals, unbinding and the version of a marked binding cannot be changed (the Service refuses them, 409 FX_AUTO_MARKED). */
const markedNote = (ledger: "ok" | "stopped" | "unknown" = "ok", outside: OutsideSaid = 0) => t("fxs.marked", { facts: unmarkFacts(ledger, true, outside) });

/** The most Strategies the Service binds to one pair. */
const MAX_BOUND = 4;

/**
 * The Strategies bound to the pair, each with its signals on or off and a way to unbind it, and the binding of the Strategy shown:
 * bound beside the others (up to four), its version, and whether it is judged (design §2d; 2026-12-04-fx-watch-multi-strategy §2).
 */
function SignalPanel({ pair, chosen, bindings, names, busy, bind, show, marked, failed, outsideOf, accountName = id => id, tradeAccount }: {
  /** The positions of the pair the record does not have, by account (said under the bindings, marked or not, and in the words of a mark). */ outsideOf?: (account: string) => HeldOutside;
  accountName?: (id: string) => string; /** The account the order buttons use: whose positions are said where no binding is marked. */ tradeAccount?: string;
  pair: string; chosen?: StrategyVersion; bindings: FxWatchRow[]; names: StrategyVersion[]; busy: boolean;
  bind: (id: string, version: number | null, on: boolean) => void; show: (id: string) => void;
  marked: (w: FxWatched) => void; failed: (message: string) => void;
}) {
  useLang();
  // The ledger of the automatic orders of the accounts the marks are for: what taking a mark off does is said by it.
  const markAccounts = [...new Set(bindings.flatMap(b => b.auto ? [b.auto.account] : []))];
  const ledgerOf = useAutoLedger(markAccounts);
  // The positions the record does not have, of the accounts the marks are for: what the words of a mark say of them (none yet read: nothing is said, so the line does not flicker).
  const markStates = outsideOf ? markAccounts.map(a => outsideOf(a)) : [];
  const outside = outsideSaid(markStates, 0);
  const markPending = outside === 0 && markStates.some(s => s.state === "pending");
  // The words of a mark: while the positions are not read yet, only what does not depend on them (the same in the tooltips as in the paragraph).
  const noteText = markPending ? t("fxs.marked", { facts: "" }).trim() : markedNote(ledgerOf, outside);
  const noteAccounts = markAccounts.length > 0 ? markAccounts : tradeAccount ? [tradeAccount] : [];
  const mine = chosen ? bindings.find(b => b.strategy.id === chosen.strategy_id) : undefined;
  const held = heldSides(bindings);
  const both = held.some(h => h.side === "long") && held.some(h => h.side === "short");
  // The public demo refuses the marks that order by themselves (runtime.md 1.6.3).
  const publicDemo = usePublicDemo();
  const unsettled = useUnsettledList();
  const exits = useExitUnsettledList();
  return <div className="fx-signal">
    {bindings.length > 0 && <p className="muted fx-view-note">{t("fxs.bound.note", { n: bindings.length, max: MAX_BOUND })}</p>}
    {bindings.length > 0 && <div className="table-scroll"><table className="qql-table fx-signal-bound" aria-label={t("fxs.bound.aria")}>
      <thead><tr><th>{t("fxs.th.strategy")}</th><th>{t("fxs.th.signal")}</th><th>{t("fxs.th.last")}</th><th>{t("fxs.th.orders")}</th><th></th></tr></thead>
      <tbody>{bindings.map(b => { const open = unsettledFor(unsettled, pair, b.strategy.id); return <Fragment key={b.strategy.id}><tr aria-current={b === mine ? "true" : undefined}>
        <td>{t("fxs.nameVersion", { name: nameOf(names, b.strategy.id), id: b.strategy.id, version: b.strategy.version })}</td>
        <td><button type="button" className={b.signal ? undefined : "secondary"} aria-pressed={b.signal} aria-label={t("fxs.signal.aria", { name: nameOf(names, b.strategy.id) })} disabled={busy || Boolean(b.auto)} title={b.auto ? noteText : undefined} onClick={() => bind(b.strategy.id, b.strategy.version, !b.signal)}>{b.signal ? t("fxs.on") : t("fxs.off")}</button></td>
        <td className="num">{b.error ? t("fxs.stopped") : watchText([b])}</td>
        <td className="fx-signal-acts">{publicDemo ? <span className="muted">{t("fxs.demo.none")}</span> : <AutoCell pair={pair} binding={b} name={nameOf(names, b.strategy.id)} busy={busy} done={marked} failed={failed} outsideOf={outsideOf} />}</td>
        <td className="fx-signal-acts">
          {b !== mine && <button type="button" className="link-button" onClick={() => show(b.strategy.id)}>{t("fxs.show")}</button>}
          <button type="button" className="link-button" aria-label={t("fxs.unbind.aria", { name: nameOf(names, b.strategy.id) })} disabled={busy || Boolean(b.auto)} title={b.auto ? noteText : undefined} onClick={() => bind(b.strategy.id, null, false)}>{t("fxs.unbind")}</button>
        </td>
      </tr>{open && <UnsettledRow unsettled={open} columns={5} />}<ExitRow exits={exitsFor(exits, pair, b.strategy.id)} columns={5} /></Fragment>; })}</tbody>
    </table></div>}
    {bindings.length > 0 && outsideOf && noteAccounts.map(a => {
      const state = outsideOf(a), prefix = noteAccounts.length > 1 ? t("fxs.accountPrefix", { account: accountName(a) }) : "";
      if (state.state === "read" && state.n > 0) return <p key={a} className="fx-view-note" role="status" data-outside={state.n}>{prefix}{t("fxs.outside", { n: state.n })}</p>;
      // Not read: said only where a mark orders for the account (without a mark nothing is closed by a signal anyway).
      if (state.state === "unread" && markAccounts.includes(a)) return <p key={a} className="fx-view-note" role="status" data-outside="unknown">{prefix}{t("fxs.outsideUnknown")}</p>;
      return null;
    })}
    {bindings.some(b => b.auto) && !markPending && <p className="muted fx-view-note">{noteText}</p>}
    {both && <p className="muted fx-view-note" role="status">
      {t("fxs.both", { held: held.map(h => t(h.side === "long" ? keyOf("fxs.held.long") : keyOf("fxs.held.short"), { id: h.id })).join(t("fxv.join")) })}
    </p>}
    {chosen && !mine && <div className="fx-signal-row">
      <button type="button" disabled={busy || bindings.length >= MAX_BOUND} onClick={() => bind(chosen.strategy_id, chosen.version, false)}>{bindings.length > 0 ? t("fxs.bindAlso", { name: chosen.name }) : t("fxs.bind")}</button>
      <span className="muted">{bindings.length >= MAX_BOUND ? t("fxs.bind.max", { max: MAX_BOUND })
        : bindings.length > 0 ? t("fxs.bind.beside") : t("fxs.bind.then")}</span>
    </div>}
    {chosen && mine && <>
      <div className="fx-signal-row">
        <span>{t("fxs.mine", { name: chosen.name, version: mine.strategy.version })}</span>
        {mine.strategy.version !== chosen.version && <button type="button" disabled={busy || Boolean(mine.auto)} title={mine.auto ? noteText : undefined} onClick={() => bind(chosen.strategy_id, chosen.version, mine.signal)}>{t("fxs.switch", { version: chosen.version })}</button>}
      </div>
      <p className="muted fx-view-note">{mine.signal && mine.since !== null
        ? t("fxs.since", { at: jstText(mine.since) })
        : t("fxs.sinceOnce")}</p>
      {mine.signal && <JudgedLine watch={mine} />}
    </>}
    {bindings.filter(b => b !== mine && b.signal && b.error).map(b => <p key={b.strategy.id} className="fx-view-note" role="alert">{nameOf(names, b.strategy.id)}: {judgedText(b, Date.now())}</p>)}
  </div>;
}

/**
 * Whether the signals are being judged, in one line (with no call for hours, nothing told a quiet rule from
 * a stopped one): the last judgement (it moves every minute, whatever the frame), the bar it reached, and the calls of the version bound
 * since it was on. With an error, the judgement has stopped, said with the Service's words.
 */
export function judgedText(watch: FxWatchRow, now: number): string {
  const since = watch.since ?? -Infinity;
  const listed = watch.calls.filter(c => c.strategy.id === watch.strategy.id && c.strategy.version === watch.strategy.version && c.decided >= since);
  // Only the newest calls are listed: when every one listed is of this version and more were written, there are at least as many.
  const more = watch.total_calls > watch.calls.length && listed.length === watch.calls.length;
  const count = t("fxs.judged.count", { id: watch.strategy.id, version: watch.strategy.version, n: num(listed.length), more: more ? t("fxs.judged.more") : "" });
  const last = watch.checked === null ? t("fxs.judged.notYet")
    : t("fxs.judged.last", { at: jstText(watch.checked, false), ago: ago(Math.max(0, now - watch.checked)), bar: watch.last_bar !== null ? t("fxs.judged.bar", { at: jstText(watch.last_bar, false) }) : "" });
  return watch.error ? t("fxs.judged.error", { message: watch.error.message, last }) : t("fxs.judged.ok", { last, count });
}
function JudgedLine({ watch }: { watch: FxWatchRow }) {
  const error = Boolean(watch.error);
  return <p className={error ? "fx-view-note" : "muted fx-view-note"} role={error ? "alert" : "status"}>{judgedText(watch, Date.now())}</p>;
}

/** The calls written down for the pair, the newest first (under the chart). */
function SignalCalls({ watch, name, shown, digits, trial, fills, pair, pip, heldTo }: {
  watch: FxWatchRow; name: string; shown: boolean; digits: number; trial?: { marks: TradeMark[]; frame: FrameId; id: string; version: number }; fills: FxFill[];
  pair: string; pip: number; heldTo: number | undefined;
}) {
  useLang();
  const calls = watch.calls.slice(0, 20);
  // Beside the trial only when it is drawn with the version the calls are judged by (the bound one) and in the same frame.
  const same = trial && trial.id === watch.strategy.id && trial.version === watch.strategy.version ? trial : undefined;
  const width = frameOf(same?.frame ?? "m1").width;
  const rows = callsBeside(calls, same?.marks, fills, pair, width, pip, heldTo, watch.strategy);
  // Only the calls of the binding now are set beside its trial; those of a Strategy or version bound before are counted apart.
  const bound = calls.filter(c => c.strategy.id === watch.strategy.id && c.strategy.version === watch.strategy.version);
  const others = calls.length - bound.length;
  const found = rows.filter(r => typeof r.trial === "object").length, missing = rows.filter(r => r.trial === "missing").length;
  // From when the signals were on, or from the oldest call listed when older ones are not listed, up to the bars held.
  const from = watch.since === null ? undefined : Math.max(watch.since, watch.total_calls > calls.length ? calls.at(-1)?.decided ?? watch.since : watch.since);
  const without = same && from !== undefined && heldTo !== undefined ? trialWithoutCall(bound, same.marks, from, heldTo + MINUTE - width) : undefined;
  const signed = (x: number) => !Number.isFinite(x) ? "—" : `${x > 0 ? "+" : ""}${x.toFixed(1)}`;
  // The calls of the binding now in the table; those of a Strategy or version bound before, folded apart.
  const isMine = (c: FxCall) => c.strategy.id === watch.strategy.id && c.strategy.version === watch.strategy.version;
  const mineRows = rows.filter(r => isMine(r.call)), otherRows = rows.filter(r => !isMine(r.call));
  // The account's fills: a column only when one falls in a call's bar; otherwise one line says so.
  const filled = mineRows.some(r => r.fill);
  return <>
    {watch.total_calls > 0 && <details className="fx-signal-calls" open={shown}>
      <summary>{t("fxs.calls.summary", { name, id: watch.strategy.id, version: watch.strategy.version, total: num(watch.total_calls), part: watch.total_calls > calls.length ? t("fxs.calls.part", { n: calls.length }) : "" })}</summary>
      {bound.length === 0 ? <p className="muted fx-view-note" role="status">
        {t("fxs.calls.none", { id: watch.strategy.id, version: watch.strategy.version, n: calls.length, tail: same && without !== undefined && from !== undefined ? t("fxs.calls.noneTail", { at: jstText(from), n: without }) : "" })}
      </p> : same && <p className="muted fx-view-note" role="status">
        {t("fxs.calls.compare", { id: watch.strategy.id, version: watch.strategy.version, bound: bound.length, found, missing, others: others > 0 ? t("fxs.calls.others", { n: others }) : "", without: without !== undefined && from !== undefined ? t("fxs.calls.without", { at: jstText(from), n: without }) : "" })}
      </p>}
      {mineRows.length > 0 && <div className="table-scroll"><table className="qql-table" aria-label={t("fxs.calls.aria", { id: watch.strategy.id })}>
        <thead><tr><th>{t("fxs.th.judgedAt")}</th><th>{t("fxs.th.call")}</th><th>{t("fxs.th.fill")}</th>{same && <th>{t("fxs.th.trial")}</th>}{filled && <th>{t("fxs.th.account")}</th>}<th>{t("fxs.th.recorded")}</th></tr></thead>
        <tbody>{mineRows.map(({ call: c, trial: tr, fill: f }) => <tr key={`${c.strategy.id}.${c.strategy.version}.${c.entry}.${c.side}.${c.decided}`}>
          <td className="num">{jstText(c.decided)}</td>
          <td>{callWord(c)}</td>
          <td className="num">{c.filled === null || c.price === null ? t("fxs.waitOpen") : `${jstText(c.filled, false)} ${c.price.toFixed(digits)}`}</td>
          {same && <td className="num">{tr === "missing" ? t("fxs.notInTrial") : tr === "waiting" ? t("fxv.nobars") : tr ? `${tr.price.toFixed(digits)}（${signed(tr.pips)}）` : ""}</td>}
          {filled && <td className="num">{f ? `${jstText(f.at)} ${f.price.toFixed(digits)}${f.pips === undefined ? "" : `（${signed(f.pips)}）`}` : "—"}</td>}
          <td className="num">{jstText(c.recorded, false)}（{ago(c.recorded - c.decided)}）</td>
        </tr>)}</tbody>
      </table></div>}
      {mineRows.length > 0 && !filled && <p className="muted fx-view-note">{t("fxs.noFills")}</p>}
      {otherRows.length > 0 && <details className="fx-signal-others">
        <summary className="muted">{t("fxs.others.summary", { n: otherRows.length })}</summary>
        <div className="table-scroll"><table className="qql-table" aria-label={t("fxs.others.aria")}>
          <thead><tr><th>{t("fxs.th.judgedAt")}</th><th>{t("fxs.th.call")}</th><th>{t("fxs.th.strategy")}</th><th>{t("fxs.th.fill")}</th></tr></thead>
          <tbody>{otherRows.map(({ call: c }) => <tr key={`${c.strategy.id}.${c.strategy.version}.${c.entry}.${c.side}.${c.decided}`}>
            <td className="num">{jstText(c.decided)}</td><td>{callWord(c)}</td><td>{t("fxs.idVersion", { id: c.strategy.id, version: c.strategy.version })}</td>
            <td className="num">{c.filled === null || c.price === null ? t("fxs.waitOpen") : `${jstText(c.filled, false)} ${c.price.toFixed(digits)}`}</td>
          </tr>)}</tbody>
        </table></div>
      </details>}
      {mineRows.length > 0 && <details className="fx-view-note"><summary className="muted">{t("fxs.how.title")}</summary>
        <p className="muted">{t("fxs.how")}</p>
      </details>}
    </details>}
  </>;
}

function gapOf(points: Map<number, number>): number | undefined {
  const xs = [...points.values()];
  return xs.length === 2 ? Math.abs(xs[0] - xs[1]) || undefined : undefined;
}

/** A call written down, in words for the readout: what, when it was judged, and its fill. */
export function callText(c: FxCall, digits: number): string {
  return t("fxs.callText", { id: c.strategy.id, version: c.strategy.version, word: callWord(c), at: jstText(c.decided), fill: c.filled === null || c.price === null ? t("fxs.waitOpen") : t("fxs.filled", { at: jstText(c.filled, false), price: c.price.toFixed(digits) }) });
}

/** A trade's signal in words: the judged bar, the signal and the fill (design §2c''). */
export function signalText(m: TradeMark, frame: FrameId, digits: number): string {
  const w = frameOf(frame).width;
  const side = t(m.side === "long" ? keyOf("fxs.side.buy") : keyOf("fxs.side.sell"));
  return t("fxs.signalText", { frame: frameLabelOf(frame), from: jstText(m.entry - w).slice(5), to: jstText(m.entry, false), side, price: m.entryPrice.toFixed(digits), exit: jstText(m.exit).slice(5), reason: reasonText(m.reason), exitPrice: m.exitPrice.toFixed(digits) });
}

/** The values of the lines at one bar, for the readout. */
function lineValues(lines: Lines, i: number, digits: number): string {
  const v = (x: number) => !Number.isFinite(x) ? "—" : Math.abs(x) >= 10 ? x.toFixed(Math.min(digits, 2)) : x.toFixed(digits);
  return lines.flatMap(l => l.drawn.series.map(x => `　${x.label} ${v(x.values[i])}`)).join("");
}

/** A series as a line, a dashed line or dots over the bars a..b. */
function drawSeries(g: CanvasRenderingContext2D, x: Series, a: number, b: number, step: number, y: (v: number) => number) {
  g.strokeStyle = tone(x.colour); g.fillStyle = tone(x.colour);
  if (x.style === "dots") {
    const r = Math.max(1, Math.min(2.5, step / 3));
    for (let i = a; i < b; i++) if (Number.isFinite(x.values[i])) { g.beginPath(); g.arc((i - a + .5) * step, y(x.values[i]), r, 0, Math.PI * 2); g.fill(); }
    return;
  }
  g.setLineDash(x.style === "dash" ? [4, 3] : x.style === "dotted" ? [1.5, 3] : []);
  g.beginPath();
  let on = false, col = -1;
  for (let i = a; i < b; i++) {
    if (!Number.isFinite(x.values[i])) { on = false; continue; }
    const px = (i - a + .5) * step;
    // Narrower than a pixel per bar: the last value of each pixel column only.
    if (step < 1 && on && Math.floor(px) === col && i + 1 < b && Number.isFinite(x.values[i + 1]) && Math.floor(px + step) === col) continue;
    col = Math.floor(px);
    if (on) g.lineTo(px, y(x.values[i])); else { g.moveTo(px, y(x.values[i])); on = true; }
  }
  g.stroke();
  g.setLineDash([]);
}

/** The indicators over the candles: bands filled, lines, swing marks and Fibonacci levels, inside the price area. */
function drawPrice(g: CanvasRenderingContext2D, lines: Lines, a: number, b: number, step: number, y: (v: number) => number,
  plot: number, top: number, bottom: number, ohlc: number[][], low: number, high: number, digits: number, compact: boolean, room: LabelRoom): LineName[] {
  const names: LineName[] = [];
  g.save(); g.beginPath(); g.rect(0, top, plot, bottom - top); g.clip();
  g.lineWidth = compact ? 1 : 1.5;
  // With the last bar in view, a line that runs past it (the leading spans of 一目均衡表) goes on into the room on the right.
  const held = ohlc[0].length, past = (len: number) => b >= held ? Math.max(b, len) : b;
  for (const { def, drawn } of lines) {
    if (def.where !== "price") continue;
    for (const f of drawn.fills ?? []) {
      g.fillStyle = tone(f.colour);
      // One filled run per stretch where both edges are known.
      const e = past(Math.min(f.upper.length, f.lower.length));
      let i = a;
      while (i < e) {
        while (i < e && !(Number.isFinite(f.upper[i]) && Number.isFinite(f.lower[i]))) i++;
        const s0 = i;
        while (i < e && Number.isFinite(f.upper[i]) && Number.isFinite(f.lower[i])) i++;
        if (i - s0 < 2) continue;
        g.beginPath();
        for (let j = s0; j < i; j++) g.lineTo((j - a + .5) * step, y(f.upper[j]));
        for (let j = i - 1; j >= s0; j--) g.lineTo((j - a + .5) * step, y(f.lower[j]));
        g.closePath(); g.fill();
      }
    }
    for (const x of drawn.series) {
      const e = past(x.values.length);
      drawSeries(g, x, a, e, step, y);
      // The last value in view of a line (not of the dots of SAR), for its name.
      if (x.style === "dots") continue;
      for (let i = Math.min(e, x.values.length) - 1; i >= a; i--) if (Number.isFinite(x.values[i])) { names.push({ text: x.label, colour: x.colour, x: (i - a + .5) * step, v: x.values[i] }); break; }
    }
    // Swings: only when they are not crowded (one per 6 px at most).
    const sw = drawn.marks;
    if (sw) {
      const highs = sw.highs.filter(i => i >= a && i < b), lows = sw.lows.filter(i => i >= a && i < b);
      if (highs.length + lows.length <= plot / 6) {
        g.fillStyle = tone("#374151");
        const tri = (x: number, ty: number, down: boolean) => {
          g.beginPath(); g.moveTo(x, ty + (down ? 4 : -4)); g.lineTo(x - 4, ty + (down ? -3 : 3)); g.lineTo(x + 4, ty + (down ? -3 : 3)); g.closePath(); g.fill();
        };
        for (const i of highs) tri((i - a + .5) * step, y(ohlc[1][i]) - 8, true);
        for (const i of lows) tri((i - a + .5) * step, y(ohlc[2][i]) + 8, false);
      }
    }
    // Fibonacci: from the highest high (0%) to the lowest low (100%) of the bars shown.
    for (const r of drawn.levels ?? []) {
      const v = high - (high - low) * r;
      g.strokeStyle = tone("rgba(180,83,9,.6)"); g.setLineDash([2, 3]);
      g.beginPath(); g.moveTo(0, Math.round(y(v)) + .5); g.lineTo(plot, Math.round(y(v)) + .5); g.stroke(); g.setLineDash([]);
      if (!compact) {
        const text = `${(r * 100).toFixed(1)}% ${v.toFixed(digits)}`, at = room.place(4, y(v) - 3, g.measureText(text).width, 1);
        if (at !== undefined) { g.fillStyle = tone("#b45309"); g.fillText(text, 4, at); }
      }
    }
  }
  g.restore();
  g.lineWidth = 1;
  return names;
}

/** A line over the candles to name: its words, colour, and the x and value of its last point in view. */
type LineName = { text: string; colour: string; x: number; v: number };

/**
 * Each line's name by its last point in view, after it or ending there (SMA and the like had no name on the chart),
 * or a line below; left out where there is no room near it (a name away from its line would name another).
 */
function nameLines(g: CanvasRenderingContext2D, names: LineName[], y: (v: number) => number, plot: number, top: number, bottom: number, room: LabelRoom,
  bars: (l: number, r: number) => { t: number; b: number } | undefined) {
  g.font = "10px system-ui, sans-serif";
  for (const n of names) {
    const py = y(n.v);
    if (py < top || py > bottom) continue;
    // Right of the end, in the room after the last bar when there is some (off the candles), else ending at it.
    const w = g.measureText(n.text).width, after = n.x + 4 + w <= plot - 3, x = after ? n.x + 4 : Math.max(2, Math.min(plot - w - 3, n.x - w));
    // On the line's height after it; just above the line ending at it.
    const under = bars(x, x + w);
    const at = room.place(x, after ? py + 3.5 : py - 4, w, 1, under && ((t, b) => b <= under.t || t >= under.b));
    if (at === undefined) continue;
    g.fillStyle = tone(n.colour); g.fillText(n.text, x, at);
  }
}

/**
 * The top and bottom (px) of the candles drawn between `l` and `r` (px from the left of the bars: bar i at (i - a + .5) * step,
 * its body about 0.7 of a step wide), wicks included; undefined when none is there.
 */
export function barsUnder(ohlc: number[][], a: number, b: number, step: number, l: number, r: number, y: (v: number) => number): { t: number; b: number } | undefined {
  const half = step * 0.35, end = Math.min(b, ohlc[1].length);
  let hi = -Infinity, lo = Infinity;
  for (let i = Math.max(a, Math.floor(l / step + a - .5)); i < end; i++) {
    const c = (i - a + .5) * step;
    if (c - half >= r) break;
    if (c + half <= l || !Number.isFinite(ohlc[1][i]) || !Number.isFinite(ohlc[2][i])) continue;
    hi = Math.max(hi, ohlc[1][i]); lo = Math.min(lo, ohlc[2][i]);
  }
  return hi >= lo ? { t: y(hi), b: y(lo) } : undefined;
}

/** The prices shown after an upright drag of `dy` px on the price labels (down widens, up narrows), around their middle. */
export function stretched(r: { lo: number; hi: number }, dy: number): { lo: number; hi: number } {
  const mid = (r.lo + r.hi) / 2, half = (r.hi - r.lo) / 2 * Math.exp(Math.max(-3, Math.min(3, dy * 0.01)));
  return { lo: mid - half, hi: mid + half };
}

/** A log scale from `lo` (at `bottom`) to `hi` (at `top`); values outside are held at the ends (a spread of 0 sits on the bottom). */
export const logY = (lo: number, hi: number, top: number, bottom: number) => (v: number) =>
  top + (Math.log(hi) - Math.log(Math.min(hi, Math.max(lo, v)))) / (Math.log(hi) - Math.log(lo)) * (bottom - top);

/** One pane under the price: its guide lines, a histogram and lines, on the indicator's scale (fixed, or the values shown). */
/** A pane of each bar's volume (grey: it is neither a gain nor a loss), its top the largest volume in view. */
function drawVolume(g: CanvasRenderingContext2D, volume: number[], a: number, b: number, step: number, plot: number, top: number, bottom: number, compact: boolean) {
  let hi = 0;
  for (let i = a; i < b; i++) if (Number.isFinite(volume[i])) hi = Math.max(hi, volume[i]);
  g.save(); g.beginPath(); g.rect(0, top - 2, plot, bottom - top + 2); g.clip();
  g.strokeStyle = tone("#e5e7eb"); g.beginPath(); g.moveTo(0, top - 2.5); g.lineTo(plot, top - 2.5); g.stroke();
  if (hi > 0) {
    const w = Math.max(1, Math.min(10, step * .7));
    g.fillStyle = tone("rgba(107,114,128,.45)");
    for (let i = a; i < b; i++) {
      const v = volume[i];
      if (!Number.isFinite(v) || v <= 0) continue;
      const h = Math.max(1, v / hi * (bottom - top));
      g.fillRect((i - a + .5) * step - w / 2, bottom - h, w, h);
    }
  }
  if (!compact) { g.fillStyle = tone("#6b7280"); g.font = "10px system-ui, sans-serif"; g.fillText(t("fxd.volume"), 4, top + 10); }
  g.restore();
}

function drawPane(g: CanvasRenderingContext2D, l: Lines[number], a: number, b: number, step: number, plot: number, top: number, bottom: number, compact: boolean) {
  let [lo, hi] = l.def.range ?? [Infinity, -Infinity];
  if (!l.def.range) {
    for (const x of l.drawn.series) for (let i = a; i < b; i++) if (Number.isFinite(x.values[i])) { lo = Math.min(lo, x.values[i]); hi = Math.max(hi, x.values[i]); }
    for (const v of l.def.guides ?? []) { lo = Math.min(lo, v); hi = Math.max(hi, v); }
    if (!Number.isFinite(lo)) { lo = 0; hi = 1; }
    if (hi === lo) hi = lo + 1;
  }
  const log = l.def.log && lo > 0;
  const y = log
    ? logY(lo, hi, top, bottom)
    : (v: number) => top + (hi - v) / (hi - lo) * (bottom - top);
  g.save(); g.beginPath(); g.rect(0, top - 2, plot, bottom - top + 2); g.clip();
  g.strokeStyle = tone("#e5e7eb"); g.beginPath(); g.moveTo(0, top - 2.5); g.lineTo(plot, top - 2.5); g.stroke();
  g.strokeStyle = tone("#cbd5e1"); g.setLineDash([2, 3]);
  for (const v of l.def.guides ?? []) { g.beginPath(); g.moveTo(0, Math.round(y(v)) + .5); g.lineTo(plot, Math.round(y(v)) + .5); g.stroke(); }
  g.setLineDash([]);
  // A log scale's guides say their values (at the right), since the steps are not even.
  if (log) { g.fillStyle = tone("#6b7280"); g.textAlign = "right"; for (const v of l.def.guides ?? []) g.fillText(String(v), plot - 3, y(v) - 2); g.textAlign = "left"; }
  g.lineWidth = compact ? 1 : 1.25;
  for (const x of l.drawn.series) {
    if (x.style === "hist") {
      const w = Math.max(1, Math.min(10, step * .7)), y0 = log ? bottom : y(0);
      for (let i = a; i < b; i++) {
        const v = x.values[i];
        if (!Number.isFinite(v)) continue;
        g.fillStyle = tone(v >= 0 ? "rgba(49,92,155,.35)" : "rgba(217,115,26,.35)");
        g.fillRect((i - a + .5) * step - w / 2, Math.min(y0, y(v)), w, Math.max(1, Math.abs(y(v) - y0)));
      }
    } else drawSeries(g, x, a, b, step, y);
  }
  g.restore();
  g.lineWidth = 1;
  if (!compact) { g.fillStyle = tone("#6b7280"); g.fillText(`${l.def.name} ${l.p.join(t("fxv.join"))}`, 4, top + 11); }
}

/** A phone's width (the longer frames go under the main chart there). */
const NARROW = "(max-width: 720px)";
export function useNarrow(): boolean {
  return useSyncExternalStore(change => {
    const q = typeof matchMedia === "function" ? matchMedia(NARROW) : undefined;
    q?.addEventListener?.("change", change);
    return () => q?.removeEventListener?.("change", change);
  }, () => typeof matchMedia === "function" && matchMedia(NARROW).matches);
}

/** A number typed for a line, as it is taken on leaving the box: brought into the range and onto the steps; undefined when it is not a number. */
export function paramFrom(text: string, min: number, max: number, step: number): number | undefined {
  const v = Number(text);
  if (text.trim() === "" || !Number.isFinite(v)) return undefined;
  const on = Math.round((Math.min(max, Math.max(min, v)) - min) / step) * step + min;
  return Number(Math.min(max, on).toFixed(10));
}

/**
 * A number of a line, typed freely: the text stays as typed (emptied to type anew: it went back to 20 at once),
 * a number in the range is taken as it is typed, and leaving the box takes a number out of the range as the nearest end
 * (-5 → 1, 2000 → 999; before, it went back to whatever was taken last while typing) and puts back the number in use for no number.
 */
function ParamInput({ min, max, step, label, value, set }: { min: number; max: number; step: number; label: string; value: number; set: (v: number) => void }) {
  const [text, setText] = useState<string>();
  return <input type="number" min={min} max={max} step={step} aria-label={label} value={text ?? String(value)}
    onChange={e => { const t = e.target.value, v = Number(t); setText(t); if (t.trim() !== "" && Number.isFinite(v) && v >= min && v <= max) set(v); }}
    onBlur={() => { if (text !== undefined) { const v = paramFrom(text, min, max, step); if (v !== undefined && v !== value) set(v); } setText(undefined); }} />;
}

/** What the summary of 重ねる線 says of an indicator on: its numbers, and for one with rows the multiples of the rows shown (±2σ). */
function summaryOf(overlay: Overlay, d: IndicatorDef): string {
  if (!d.params.length) return "";
  const p = paramsOf(overlay, d), look = d.rows ? lookOf(overlay, d) : undefined;
  const nums = p.filter((v, i) => !(d.params[i].min === 0 && v === 0) && !d.rows?.some(r => r.mult === i));
  // The multiples of the rows shown, the smallest first (whichever row holds them).
  const shown = (d.rows ?? []).filter(r => r.mult !== undefined && look?.rows[r.key].on).map(r => ({ v: p[r.mult!], unit: r.unit ?? "" }))
    .sort((x, y) => x.v - y.v).map(x => `±${x.v}${x.unit}`);
  return ` ${[...nums, ...shown].join(t("fxv.join"))}`;
}

/**
 * The look of an indicator that has rows: each line on or off with its colour and kind of line (a σ's multiple is its own number),
 * and the band between a pair (on or off, its range, colour and opacity). Kept with the overlay on this device; 初期値に戻す gives the catalog's back.
 */
function LookEditor({ d, overlay, set }: { d: IndicatorDef; overlay: Overlay; set: (id: string, patch: Partial<{ on: boolean; p: number[]; look: Look | undefined }>) => void }) {
  useLang();
  const p = paramsOf(overlay, d), look = lookOf(overlay, d), kept = overlay[d.id]?.look;
  const setRow = (key: string, part: { on?: boolean; colour?: string; dash?: Dash }) =>
    set(d.id, { look: { ...kept, rows: { ...kept?.rows, [key]: { ...kept?.rows?.[key], ...part } } } });
  const setFill = (part: NonNullable<Look["fill"]>) => set(d.id, { look: { ...kept, fill: { ...kept?.fill, ...part } } });
  const f = look.fill;
  return <div className="fx-look" role="group" aria-label={t("fxo.look.aria", { name: d.name })}>
    {d.rows!.map(r => {
      const x = look.rows[r.key];
      return <div key={r.key} className="fx-look-row">
        {r.fixed ? <span className="fx-look-name">{r.label}</span>
          : <label className="fx-look-name"><input type="checkbox" checked={x.on} aria-label={t("fxo.show", { label: r.label })} onChange={e => setRow(r.key, { on: e.target.checked })} />{r.mult === undefined ? r.label : "±"}</label>}
        {r.mult !== undefined && <label className="fx-overlay-param"><ParamInput min={d.params[r.mult].min} max={d.params[r.mult].max} step={d.params[r.mult].step ?? 1} label={t("fxo.param", { name: d.name, label: r.label })} value={p[r.mult]}
          set={v => { const q = paramsOf(overlay, d); q[r.mult!] = v; set(d.id, { p: q }); }} />{r.unit}</label>}
        <input type="color" value={x.colour} aria-label={t("fxo.colour", { label: r.label })} onChange={e => setRow(r.key, { colour: e.target.value })} />
        <select value={x.dash} aria-label={t("fxo.dash", { label: r.label })} onChange={e => setRow(r.key, { dash: e.target.value as Dash })}>{DASHES.map(q => <option key={q.id} value={q.id}>{q.label}</option>)}</select>
      </div>;
    })}
    {f && <div className="fx-look-row">
      <label className="fx-look-name"><input type="checkbox" checked={f.on} aria-label={d.fill!.words.on} onChange={e => setFill({ on: e.target.checked })} />{d.fill!.words.on}</label>
      {f.range !== undefined && <label className="fx-overlay-param">{t("fxo.range")}
        <select value={f.range} aria-label={d.fill!.words.range} onChange={e => setFill({ range: e.target.value })}>
          {d.rows!.filter(r => r.mult !== undefined).map(r => <option key={r.key} value={r.key}>{p[r.mult!]}{r.unit}</option>)}
        </select></label>}
      <input type="color" value={f.colour} aria-label={d.fill!.words.colour} onChange={e => setFill({ colour: e.target.value })} />
      <label className="fx-overlay-param">{t("fxo.opacity")}
        <ParamInput min={0} max={100} step={5} label={d.fill!.words.opacity} value={f.opacity} set={v => setFill({ opacity: v })} />%</label>
    </div>}
    <button type="button" className="fx-look-reset" onClick={() => set(d.id, { p: d.params.map(q => q.value), look: undefined })}>{t("fxo.reset")}</button>
  </div>;
}

/**
 * The indicators to lay over the candles: the ones on as chips, and every one in a fold with its parameters (kept on this device).
 * Drawn again only when the lines change (open, every quote and live minute drew its 40-odd inputs again,
 * and React sets their name and type each time, some 900 changes to the page a second).
 */
/** What is said under 線の決め方 of the currency pairs' bars (the crypto chart says its own: its bars have a volume). */
const fxLinesNote = () => t("fxo.fxNote");
export const OverlayTools = memo(function OverlayTools({ overlay, setOverlay, note }: { overlay: Overlay; setOverlay: (o: Overlay) => void; note?: string }) {
  useLang();
  const on = INDICATORS.filter(d => overlay[d.id]?.on);
  const set = (id: string, patch: Partial<{ on: boolean; p: number[]; look: Look | undefined }>) => {
    const d = INDICATORS.find(x => x.id === id)!;
    const look = overlay[id]?.look;
    setOverlay({ ...overlay, [id]: { on: overlay[id]?.on ?? false, p: paramsOf(overlay, d), ...(d.version !== undefined ? { v: d.version } : {}), ...(look ? { look } : {}), ...patch } });
  };
  // The rows only while open (folded, every redraw of the chart, every 2 s with live rates, still set the
  // attributes of its 40-odd inputs again, some 4,000 changes to the page each 5 s).
  const [open, setOpen] = useState(false);
  return <div className="fx-overlay">
    <details onToggle={e => setOpen(e.currentTarget.open)}>
      <summary>{t("fxo.title")}{on.length > 0 ? t("fxo.on", { list: on.map(d => `${d.name.replace(/（.*）/, "")}${summaryOf(overlay, d)}`).join(t("varyf.sep")) }) : ""}</summary>
      {open && <div className="fx-overlay-list">
        {(["price", "pane"] as const).map(where => <fieldset key={where}>
          <legend>{t(where === "price" ? keyOf("fxo.price") : keyOf("fxo.pane"))}</legend>
          {INDICATORS.filter(d => d.where === where).map(d => <div key={d.id} className="fx-overlay-row">
            <label title={d.help}><input type="checkbox" checked={overlay[d.id]?.on ?? false} onChange={e => set(d.id, { on: e.target.checked })} />{d.name}</label>
            {d.params.map((q, i) => d.rows?.some(r => r.mult === i) ? null : <label key={q.label} className="fx-overlay-param">{q.label}
              <ParamInput min={q.min} max={q.max} step={q.step ?? 1} label={t("fxo.param", { name: d.name, label: q.label })} value={paramsOf(overlay, d)[i]}
                set={v => { const p = paramsOf(overlay, d); p[i] = v; set(d.id, { p }); }} />
            </label>)}
            {d.rows && overlay[d.id]?.on && <LookEditor d={d} overlay={overlay} set={set} />}
          </div>)}
        </fieldset>)}
        <details className="fx-overlay-help"><summary>{t("fxo.help")}</summary>
          <ul className="muted fx-view-note">{INDICATORS.map(d => <li key={d.id}><strong>{d.name}</strong>: {d.help}</li>)}</ul>
          <p className="muted fx-view-note">{t("fxo.helpNote", { note: note ?? fxLinesNote() })}</p>
        </details>
      </div>}
    </details>
  </div>;
});

const priceOf = (x: { bid: number; ask: number }, side: Side) => side === "bid" ? x.bid : side === "ask" ? x.ask : (x.bid + x.ask) / 2;

/** A bar from the last one held on: its place (0 = the last bar held, with the live minutes inside it added; 1 = the next slot), its prices, whether it is still forming, and whether rates may be missing. */
export type LiveBar = { at: number; o: number; h: number; l: number; c: number; forming: boolean; gap: boolean; spread?: number };

/**
 * The bars after the last one held, in the frame shown. From the minutes the Service makes of the live rates when there are any
 * (each bar of the frame is the minutes inside it; the one holding the minute being made, or not yet over, is forming);
 * otherwise one forming bar of the quotes seen since the page opened (its open is the first quote in it, or the last close
 * when none was seen at its start).
 */
export function liveBars(q: Quote, lastT: number, width: number, last: { o: number; h: number; l: number; c: number }, side: Side, takenTo = lastT): LiveBar[] {
  if (width < MINUTE) return secondsAfter(q, lastT, width, last, side);
  const live = q.live;
  // The minutes inside the last bar held too: a longer bar taken in part (an hour bar of its first 14 minutes) is made whole,
  // with the minutes after the last minute taken in only (`takenTo`), so a minute taken in is not mixed with its live twin.
  const minutes = live ? [...live.bars, ...(live.current ? [live.current] : [])].filter(m => m.t >= lastT && m.t > takenTo).sort((x, y) => x.t - y.t) : [];
  const lastClose = last.c;
  if (minutes.length > 0) {
    const now = live!.as_of ?? q.now.t;
    const out: LiveBar[] = [];
    if (minutes[0].t < lastT + width) out.push({ at: 0, ...last, forming: lastT + width > now, gap: false });
    for (const m of minutes) {
      const p = side === "bid" ? m.bid : side === "ask" ? m.ask : m.bid.map((v, i) => (v + m.ask[i]) / 2);
      const at = Math.floor((m.t - lastT) / width);
      const bar = out.at(-1);
      const current = m === live!.current;
      // The widest spread of the minute (ASK − BID at its open, high, low and close), as for the bars held (spreadFaint).
      const spread = Math.max(...m.ask.map((v, i) => v - m.bid[i]));
      if (bar && bar.at === at) {
        bar.h = Math.max(bar.h, p[1]); bar.l = Math.min(bar.l, p[2]); bar.c = p[3];
        bar.forming ||= current; bar.gap ||= m.gap; bar.spread = Math.max(bar.spread ?? 0, spread);
      } else out.push({ at, o: p[0], h: p[1], l: p[2], c: p[3], forming: current || lastT + (at + 1) * width > now, gap: m.gap, spread });
    }
    return out;
  }
  if (q.now.t < lastT + width) return [];
  const k = Math.floor((q.now.t - lastT) / width);
  const start = lastT + k * width;
  const inside = q.seen.filter(x => x.t >= start).map(x => priceOf(x, side));
  const c = priceOf(q.now, side);
  const o = inside.length > 1 ? inside[0] : k === 1 ? lastClose : c;
  const all = [o, c, ...inside];
  return [{ at: k, o, h: Math.max(...all), l: Math.min(...all), c, forming: true, gap: false }];
}

/**
 * The bars of seconds after the last one read, made of the rates seen on this page (pushed, or the ticker's): one bar each width with a
 * rate in it, in its own slot, the last bar read made whole with the rates seen inside it. A minute of the live minutes is wider than
 * the bar, so those are not used (they put a whole minute's high and low in one bar of 5 seconds). The rates come about 5 a second at
 * most (the stream's 200 ms), so a move between two of them is not in these bars; the next read of the bars written down replaces them.
 */
function secondsAfter(q: Quote, lastT: number, width: number, last: { o: number; h: number; l: number; c: number }, side: Side): LiveBar[] {
  const rates = q.seen.at(-1)?.t === q.now.t ? q.seen : [...q.seen, q.now];
  const now = q.now.t;
  const out: LiveBar[] = [];
  let i = rates.length;
  while (i > 0 && rates[i - 1].t >= lastT) i--;
  for (const x of rates.slice(i)) {
    const at = Math.floor((x.t - lastT) / width);
    const p = priceOf(x, side), spread = x.ask - x.bid;
    const bar = out.at(-1);
    if (bar && bar.at === at) {
      bar.h = Math.max(bar.h, p); bar.l = Math.min(bar.l, p); bar.c = p; bar.spread = Math.max(bar.spread ?? 0, spread);
    } else if (at === 0) out.push({ at, o: last.o, h: Math.max(last.h, p), l: Math.min(last.l, p), c: p, forming: lastT + width > now, gap: false });
    else out.push({ at, o: p, h: p, l: p, c: p, forming: false, gap: false, spread });
  }
  for (const bar of out) bar.forming = lastT + (bar.at + 1) * width > now;
  return out;
}

/**
 * 形の候補: the state of the shapes read for one chart (the currency pair's, or a crypto symbol's: 2026-12-22), kept on this
 * device under `keys` (`<keys>`, `.k`, `.segments`, `.points`, `.score`, `.families`); `pathOf` is the path of the read.
 */
export function useShapes({ keys, id, pathOf, keptFrame, drawnFrame, span, end, kept, side, ready = true }: {
  keys: string; id: string; pathOf: (frame: FrameId, from: number, to: number, k: number, wideK?: number) => string;
  keptFrame: FrameId; drawnFrame: ChartFrameId; span: { from: number; to: number }; end: number; kept?: Kept; side: Side;
  /** False while the end of the bars may still move (a crypto symbol's trades written down not read yet): no read until it is settled. */
  ready?: boolean;
}) {
  // 形の候補: read on demand (each read is one QQL run in the history), drawn only for the candidate picked.
  const [shapesOn, setShapesOnState] = useState(() => read(keys) === "on");
  const setShapesOn = (on: boolean) => { setShapesOnState(on); write(keys, on ? "on" : "off"); };
  // k: by hand (a number kept on this device), or following the bars in view (「auto」, the default; the measure of 2026-11-27:
  // about 48÷k swing points per 100 bars, whatever the frame, so k ≒ bars × 0.04 keeps 10 to 15 points in view).
  const [shapeKHand, setShapeKHand] = useState<number | undefined>(() => { const v = Number(read(`${keys}.k`)); return v >= 1 && v <= 50 ? Math.round(v) : undefined; });
  const [shapes, setShapes] = useState<Shapes>();
  // The right end of the span those shapes were read for: the price "now" of their support and resistance is the close of the bar there.
  const [shapesTo, setShapesTo] = useState<number>();
  // A candidate picked from the list, none drawn ("none"), or by family ("top", where it starts): Dow's trend, support and resistance,
  // and the first listed of each family with its ways on.
  const [shapePick, setShapePick] = useState<number | "top" | "none">("top");
  const [shapeMinPoints, setShapeMinPoints] = useState(() => Math.min(6, Math.max(3, Number(read(`${keys}.points`)) || 4)));
  const [shapeMinScore, setShapeMinScore] = useState(() => { const v = Number(read(`${keys}.score`) ?? "0.2"); return v >= 0 && v <= 1 ? v : 0.2; });
  const [shapeFamilies, setShapeFamiliesState] = useState<ShapeFamily[]>(() => (read(`${keys}.families`) ?? "").split(",").filter((f): f is ShapeFamily => FAMILIES.some(x => x.id === f)));
  const setShapeFamilies = (f: ShapeFamily[]) => { setShapeFamiliesState(f); write(`${keys}.families`, f.join(",")); };
  // 区間: the moves cut into stretches by wider swing points, as a ribbon under the candles; on unless turned off.
  const [segmentsOn, setSegmentsOnState] = useState(() => read(`${keys}.segments`) !== "off");
  const setSegmentsOn = (on: boolean) => { setSegmentsOnState(on); write(`${keys}.segments`, on ? "on" : "off"); };
  const [shapeNote, setShapeNote] = useState("");
  const [shapeAsk, setShapeAsk] = useState(0);
  // While the last bar is in view, the shapes are read again as the bars go on (the live minutes joined; at most every 5 minutes), so they
  // stay at the right end. The screen's read is kept out of the QQL history.
  // Moved to the past (or back to the latest bar), the shapes are read again at the new right end once the moving stops (0.6 s), so
  // they are always those of the bars in view; while following the latest bar, the tick above reads them (2026-11-27, the user:
  // 表示切り替えのタイミングで判定し直し).
  const spanKey = span.to >= end ? `latest:${Math.round((span.to - span.from) / MINUTE)}` : `${span.from}-${span.to}`;
  const barsInView = Math.max(1, Math.round((Math.min(span.to, end) - span.from) / frameOf(drawnFrame).width));
  const [shapeSpan, setShapeSpan] = useState({ key: spanKey, bars: barsInView });
  useEffect(() => {
    if (spanKey === shapeSpan.key) return;
    if (!shapesOn) { setShapeSpan({ key: spanKey, bars: barsInView }); return; }
    const wait = setTimeout(() => setShapeSpan({ key: spanKey, bars: barsInView }), 600);
    return () => clearTimeout(wait);
  }, [shapesOn, spanKey, shapeSpan.key, barsInView]);
  const shapeK = shapeKHand ?? autoK(shapeSpan.bars);
  const wideK = segmentsOn ? wideKOf(shapeSpan.bars, shapeK) : undefined;
  // (The tick follows the settled span, so a move away from the latest bar reads once, when it stops.)
  const shapeTick = shapesOn && shapeSpan.key.startsWith("latest") ? Math.floor(end / Math.max(frameOf(keptFrame).width, 5 * MINUTE)) : -1;
  // The read asked last: an effect run again with the same path (and no 読み直す pressed) waits for it instead of asking the same
  // again (2026-12-22 本番 /crypto: two of the same 1分 read at once on opening, about 1 s and 160 MB each).
  const asked = useRef<{ path: string; ask: number; answer: Promise<Record<string, unknown>> }>(undefined);
  useEffect(() => {
    if (!shapesOn || !ready) return;
    let live = true;
    setShapeNote(t("fxh.reading"));
    const readTo = Math.min(span.to, end);
    const path = pathOf(keptFrame, span.from, readTo, shapeK, wideK);
    if (asked.current?.path !== path || asked.current.ask !== shapeAsk) {
      const answer = fxViewApi.shapes(path);
      const mine = { path, ask: shapeAsk, answer };
      asked.current = mine;
      // A refused or failed read is asked again the next time.
      answer.catch(() => { if (asked.current === mine) asked.current = undefined; });
    }
    asked.current.answer.then(r => {
      if (!live) return;
      // (An answer that could not be read changes nothing drawn.)
      if (!r) { setShapeNote(""); return; }
      setShapes(readShapes(r)); setShapesTo(readTo); setShapePick(p => typeof p === "number" ? "top" : p); setShapeNote("");
    }, e => { if (live) { setShapes(undefined); setShapesTo(undefined); setShapeNote(messageOf(e)); } });
    return () => { live = false; };
    // The span is read once a move has stopped (shapeSpan), not on every step of it.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [shapesOn, ready, keptFrame, shapeK, wideK, shapeAsk, shapeTick, shapeSpan.key, id]);
  // A new list only when its inputs change: the chart draws again on every new one.
  const shapeTop = useMemo(() => {
    if (!shapesOn || !shapes || shapePick !== "top") return undefined;
    const firsts = familyFirsts(shapes.candidates, splitCandidates(shapes.candidates, shapeMinPoints, shapeMinScore).shown)
      .map(f => ({ family: f.family, cand: shapes.candidates[f.index], tag: `${f.family.short}${wayGlyph(bookWay(shapes.candidates[f.index].shape))}` }));
    const drawn = firsts.filter(f => shapeFamilies.includes(f.family.id));
    // The close at the right end of the window the shapes were read for, not the last bar held (a move into the past leaves later bars kept).
    const close = shapesTo === undefined ? undefined : closeBefore(kept, side, shapesTo);
    return {
      ways: bundleOf(shapes.branches, drawn.map(f => f.cand.shape)), cands: drawn.map(f => f.cand), tags: drawn.map(f => f.tag), firsts,
      dow: dowOf(shapes.points), levels: close === undefined ? {} : levelsOf(shapes.points, close),
    };
  }, [shapesOn, shapes, shapesTo, shapePick, shapeMinPoints, shapeMinScore, shapeFamilies, kept, side]);
  const panel = {
    segmentsOn, setSegmentsOn, wideK, on: shapesOn, setOn: setShapesOn, k: shapeK, auto: shapeKHand === undefined,
    setK: (k: number | undefined) => { setShapeKHand(k); write(`${keys}.k`, k === undefined ? "auto" : String(k)); },
    shapes, top: shapeTop, families: shapeFamilies, setFamilies: setShapeFamilies, pick: shapePick, setPick: setShapePick,
    minPoints: shapeMinPoints, setMinPoints: (v: number) => { setShapeMinPoints(v); write(`${keys}.points`, String(v)); },
    minScore: shapeMinScore, setMinScore: (v: number) => { setShapeMinScore(v); write(`${keys}.score`, String(v)); },
    note: shapeNote, again: () => setShapeAsk(n => n + 1),
  };
  return { shapesOn, shapes, shapePick, shapeTop, panel };
}

/** A frame's name as the shapes' panel writes it (「15分足」). */
export const frameLabelOf = (f: ChartFrameId) => FX_FRAMES[f] ?? t("fxv.secFrame", { frame: frameOf(f).label });

/** k following the bars in view: bars × 0.04 to the nearest of these (2026-11-27: 120 bars 5, 180〜250 8, 300 13, 500 21). */
const AUTO_KS = [3, 5, 8, 13, 21];
export const autoK = (bars: number) => AUTO_KS.reduce((a, b) => Math.abs(b - bars * 0.04) < Math.abs(a - bars * 0.04) ? b : a);
const SHAPE_INK = "#3b4453";

/**
 * The swings and the candidates (docs/spec/ui-design.md: shapes in the ink grey, never the win/loss colours): the confirmed points
 * joined thin and the open tip dotted (always), a small ring at the bar each point became known, the bundle of the first listed
 * candidates' ways on (their next points' bands and their lines not crossed yet, numbered as in the list; while none is picked), and the candidate picked: its points thicker, its lines, and
 * its band from the tip to the right end (the room of RIGHT_BARS).
 */
/**
 * What is drawn by family while no shape is picked: the first listed of each family with their ways on (kept to them), each named by
 * its tag (the family's short name and the textbook way out), Dow's trend and the support and resistance near the price now.
 */
type ShapeTop = {
  ways: { branch: ShapeBranch; places: number[] }[]; cands: ShapeCandidate[]; tags: string[];
  firsts: { family: (typeof FAMILIES)[number]; cand: ShapeCandidate; tag: string }[]; dow?: Dow; levels: { resistance?: Level; support?: Level } };

/** The colour the chart is drawn on: the first background up the page from the canvas that is not transparent (the canvas itself is cleared, not painted). */
function groundOf(canvas: HTMLCanvasElement): string {
  for (let e: Element | null = canvas; e; e = e.parentElement) {
    const c = getComputedStyle(e).backgroundColor;
    if (c && c !== "transparent" && !/^rgba\(.*,\s*0\)$/.test(c)) return c;
  }
  return tone("#fff");
}

/**
 * A line of a shape across the chart, from its start to the right edge: a slope through its two points (drawn solid, as a line drawn
 * by hand through the tops or bottoms), a level dashed. `xAt` gives the x of a time even off the view, so a slope keeps its angle.
 */
export function shapeLine(g: CanvasRenderingContext2D, l: { price: number; through: ShapeLine["through"]; from: number }, complete: boolean, text: string,
  xAt: (t: number) => number | undefined, y: (v: number) => number, plot: number, top: number, bottom: number, width: number, room: LabelRoom, heavy = false) {
  const ends = l.through?.map(e => ({ x: xAt(e.t), v: e.price }));
  let x0: number, y0: number, y1: number, sloped = false, falling = false;
  if (ends && ends[0].x !== undefined && ends[1].x !== undefined && ends[1].x !== ends[0].x) {
    const slope = (y(ends[1].v) - y(ends[0].v)) / (ends[1].x - ends[0].x);
    x0 = Math.max(0, ends[0].x); y0 = y(ends[0].v) + slope * (x0 - ends[0].x); y1 = y0 + slope * (plot - x0); sloped = true; falling = slope > 0;
  } else {
    x0 = Math.max(0, xAt(l.from) ?? 0); y0 = y1 = y(l.price);
  }
  if (x0 >= plot || Math.max(y0, y1) < top || Math.min(y0, y1) > bottom) return;
  // The words stand on the side of the line that it leaves: above it for a line that rises to the edge, below it for one that falls (a falling line
  // comes from above the end, and would run through words set above it: the "↓" of the Dow's line was not to be read). Where that side has no room
  // (a line ending low on the chart, or high), the other side, set clear of the line over the words' whole width; and no place that touches it.
  const w = g.measureText(text).width, xl = plot - w - 3;
  const yAt = (x: number) => sloped ? y0 + (y1 - y0) * (x - x0) / (plot - x0) : y1;
  const ys = [yAt(Math.max(x0, xl)), y1], lo = Math.min(...ys), hi = Math.max(...ys), half = (heavy ? 2.5 : width) / 2;
  const fits = (b: number) => b >= top + 10 && b <= bottom - 2;
  const ways = falling ? [hi + 13, lo - 4] : [lo - 4, hi + 13];
  const want = ways.find(fits) ?? Math.max(top + 10, Math.min(bottom - 2, ways[0]));
  const at = room.place(xl, want, w, 8, (t, b) => b <= lo - half || t >= hi + half);
  // A plate of the chart's own ground under the words, so the bars behind them do not cut the letters (the right end is where the bars are).
  // Drawn before the line, so the line runs on over it to the edge and is not hidden by it.
  if (at !== undefined) { g.globalAlpha = .85; g.fillStyle = groundOf(g.canvas); g.fillRect(plot - w - 5, at - 10, w + 4, 13); }
  g.globalAlpha = complete ? (heavy ? 1 : .85) : .5; g.strokeStyle = tone(SHAPE_INK); g.lineWidth = heavy ? 2.5 : width; g.setLineDash(sloped ? [] : [6, 4]);
  g.beginPath(); g.moveTo(x0, y0); g.lineTo(plot, y1); g.stroke(); g.setLineDash([]);
  if (at !== undefined) { g.fillStyle = tone(SHAPE_INK); g.fillText(text, plot - w - 3, at); }
  g.globalAlpha = 1;
}

/**
 * The positions held (ユーザー 2026-12-08: 点とそこから右に線を引いてバッヂ): a dot at the bar the position was opened in and its price, a thin
 * line from there to the right, and a badge at the right with the side, the size, the price (and which side of the quote it was filled at:
 * a buy at the ASK, a sell at the BID) and the pips it stands at. Blue while it gains, orange while it loses (the win and loss colours).
 * The chart's bars are of one side of the quote (中値 by default), so the dot sits about half a spread off the bars; the badge says why.
 */
function drawHolding(g: CanvasRenderingContext2D, holding: FxPosition[], xOf: (t: number) => number | undefined, y: (v: number) => number,
  plot: number, top: number, bottom: number, digits: number, room: LabelRoom) {
  g.font = "11px system-ui, sans-serif";
  for (const p of holding) {
    const price = Number(p.avg_price), pips = Number(p.unrealized_pips);
    if (!Number.isFinite(price)) continue;
    const colour = tone(!Number.isFinite(pips) || pips === 0 ? "#4b5563" : pips > 0 ? "#1f6fb5" : "#d9731a");
    const size = Number(p.size);
    // A price above or below the prices shown: the badge stays at that edge, with the way to it.
    const beyond = y(price) < top ? "↑ " : y(price) > bottom ? "↓ " : "";
    // Short, so it covers few bars (about 230px, three of them hid the right half of the bars on a phone): the side
    // the price was filled at stays (ASK・BID); the size goes on a phone's width.
    const narrow = plot < 480;
    const signed = Number.isFinite(pips) ? `${pips > 0 ? "+" : ""}${pips.toFixed(1)}` : p.unrealized_pips;
    const text = `${beyond}${t(p.side === "BUY" ? keyOf("fxd.buy") : keyOf("fxd.sell"))}${narrow ? "" : ` ${Number.isFinite(size) ? size.toLocaleString() : p.size}`} ${price.toFixed(digits)} ${p.side === "BUY" ? "ASK" : "BID"} ${signed}${narrow ? "" : "pips"}`;
    const w = g.measureText(text).width + 8, py = y(price);
    const x0 = xOf(p.opened_at);
    // Opened after the last bar shown (a span scrolled back): nothing of it is on this part of the chart.
    if (x0 === undefined) continue;
    const from = x0 === -Infinity ? 0 : x0;
    // The badge sits just above the line, at the right; left of the dot when the dot is under that place, so the dot and the line stay seen.
    const right = Math.max(0, plot - w - 2);
    const bx = from > right - 6 && x0 !== -Infinity ? Math.max(0, from - w - 8) : right;
    const at = room.place(bx, py - 5, w, 3);
    g.strokeStyle = colour; g.globalAlpha = .75; g.lineWidth = 1.25; g.setLineDash([]);
    g.beginPath(); g.moveTo(from, Math.round(py) + .5); g.lineTo(plot, Math.round(py) + .5); g.stroke();
    g.globalAlpha = 1;
    if (x0 !== -Infinity) {
      g.fillStyle = colour; g.strokeStyle = tone("#fff"); g.lineWidth = 1.5;
      g.beginPath(); g.arc(from, py, 4, 0, Math.PI * 2); g.fill(); g.stroke();
    }
    if (at !== undefined) {
      // The badge is taller than the line of words the room holds: the rest of it is held too, so no word is drawn over it.
      room.hold(bx, at - 12, bx + w, at + 4);
      g.fillStyle = colour; g.fillRect(bx, at - 12, w, 16);
      // Pushed off the line by another badge: a short stroke back to it.
      if (at + 4 < py - 3 || at - 12 > py + 3) { g.strokeStyle = colour; g.lineWidth = 1; g.beginPath(); g.moveTo(bx + 3, Math.round(py) + .5); g.lineTo(bx + 3, at + 4 < py ? at + 4 : at - 12); g.stroke(); }
      g.fillStyle = tone("#fff"); g.fillText(text, bx + 4, at);
    }
  }
  g.lineWidth = 1;
}

/**
 * The manual trailing lines (a call to close, never an order): a dashed step line in the ink, from the bar after the fill on, at the
 * value each finished bar was judged against; where a close first went past it, a hollow diamond and 「決済の合図」. Drawn apart from
 * a Strategy's moving stop (which an exchange fills on a touch), so the two are not taken for one another (2026-11-28).
 */
function drawTrails(g: CanvasRenderingContext2D, trails: Trail[], xOf: (t: number) => number | undefined, step: number, y: (v: number) => number,
  plot: number, top: number, bottom: number, digits: number) {
  g.font = "10px system-ui, sans-serif";
  for (const tr of trails) {
    g.strokeStyle = tone("#111827"); g.globalAlpha = .7; g.lineWidth = 1.25; g.setLineDash([5, 3]);
    g.beginPath();
    let on = false, lastX = 0, lastV = 0;
    for (const p of tr.line) {
      const x = xOf(p.t);
      if (x === undefined) { on = false; continue; }
      const py = y(p.v);
      if (!on) { g.moveTo(x, py); on = true; } else { g.lineTo(x, y(lastV)); g.lineTo(x, py); }
      g.lineTo(x + step, py); lastX = x + step; lastV = p.v;
    }
    g.stroke(); g.setLineDash([]); g.globalAlpha = 1;
    if (on) {
      const text = t("fxd.trail", { v: lastV.toFixed(digits) });
      g.fillStyle = tone("#111827"); g.fillText(text, Math.min(plot - g.measureText(text).width - 3, lastX + 4), Math.max(top + 10, Math.min(bottom - 2, y(lastV) - 3)));
    }
    const c = tr.crossed, cx = c ? xOf(c.t) : undefined;
    if (c && cx !== undefined) {
      const px = cx + step / 2, py = y(c.close);
      g.strokeStyle = tone("#111827"); g.fillStyle = tone("#fff"); g.lineWidth = 1.5;
      g.beginPath(); g.moveTo(px, py - 6); g.lineTo(px + 6, py); g.lineTo(px, py + 6); g.lineTo(px - 6, py); g.closePath(); g.fill(); g.stroke();
      g.fillStyle = tone("#111827"); g.fillText(t("fxd.exitCall"), px + 8, Math.min(bottom - 2, py + 14));
    }
  }
}

/**
 * The stretches (区間): a thin ribbon along the bottom of the price frame (in the room kept under the bars), one box a stretch, darker
 * where the peaks and valleys run the same way, with its run's arrow (and words when they fit), and a pale dashed line up the frame
 * where each begins. Ink grey only (not the win and loss colours), and nothing over the candles but the thin line.
 */
function drawSegments(g: CanvasRenderingContext2D, segments: ShapeSegment[], xOf: (t: number) => number, plot: number, top: number, bottom: number) {
  const h = 12, y0 = bottom - h;
  g.font = "10px system-ui, sans-serif";
  for (const s of segments) {
    const x0 = Math.max(0, xOf(s.from)), x1 = s.open ? plot : Math.min(plot, xOf(s.to));
    if (x1 <= 0 || x0 >= plot || x1 - x0 < 1) continue;
    g.fillStyle = tone(s.run === "neither" ? "rgba(59,68,83,.08)" : "rgba(59,68,83,.22)");
    g.fillRect(x0, y0, x1 - x0, h);
    if (x0 > 0) {
      g.strokeStyle = tone("rgba(59,68,83,.3)"); g.lineWidth = 1; g.setLineDash([2, 4]);
      g.beginPath(); g.moveTo(Math.round(x0) + .5, top); g.lineTo(Math.round(x0) + .5, bottom); g.stroke(); g.setLineDash([]);
    }
    const words = `${runGlyph(s.run)} ${runName(s.run)}`, glyph = runGlyph(s.run);
    const text = g.measureText(words).width + 6 <= x1 - x0 ? words : g.measureText(glyph).width + 4 <= x1 - x0 ? glyph : "";
    if (text) { g.fillStyle = tone(SHAPE_INK); g.fillText(text, x0 + 3, bottom - 2); }
  }
}

function drawShapes(g: CanvasRenderingContext2D, s: Shapes, pick: ShapeCandidate | undefined, shown: ShapeTop | undefined, xOf: (t: number) => number | undefined,
  xAt: (t: number) => number | undefined, y: (v: number) => number, plot: number, top: number, bottom: number, digits: number, room: LabelRoom) {
  const bundle = shown?.ways ?? [];
  // Only the recent points: those the shapes drawn use and one before them (5 at least), not every swing back to the left edge.
  const drawn = pick ? [pick] : shown?.cands ?? [];
  const dowFrom = shown?.dow ? s.points.length - s.points.indexOf(shown.dow.peaks[0].t < shown.dow.valleys[0].t ? shown.dow.peaks[0] : shown.dow.valleys[0]) : 0;
  const recent = Math.max(5, dowFrom, 1 + Math.max(0, ...drawn.map(c => c.provisional ? c.points_used - 1 : c.points_used)));
  const seen = s.points.slice(-recent).map(p => ({ p, x: xOf(p.t) })).filter((v): v is { p: typeof v.p; x: number } => v.x !== undefined);
  g.strokeStyle = tone(SHAPE_INK); g.globalAlpha = .55; g.lineWidth = 1.25; g.setLineDash([]);
  g.beginPath(); seen.forEach(({ p, x }, i) => i === 0 ? g.moveTo(x, y(p.price)) : g.lineTo(x, y(p.price))); g.stroke();
  const lastSeen = seen.at(-1), openX = s.open ? xOf(s.open.t) : undefined;
  if (s.open && lastSeen && openX !== undefined) {
    g.setLineDash([2, 3]); g.beginPath(); g.moveTo(lastSeen.x, y(lastSeen.p.price)); g.lineTo(openX, y(s.open.price)); g.stroke(); g.setLineDash([]);
  }
  // Where each point became known (hidden when there are more than one per 12 px, as the other marks).
  const rings = seen.map(({ p }) => p.confirmed === null ? undefined : xOf(p.confirmed - 1)).filter((x): x is number => x !== undefined);
  if (rings.length <= markRoom(plot)) {
    g.fillStyle = tone("#fff");
    seen.forEach(({ p }) => { const x = p.confirmed === null ? undefined : xOf(p.confirmed - 1); if (x === undefined) return; g.beginPath(); g.arc(x, y(p.price), 2.5, 0, Math.PI * 2); g.fill(); g.stroke(); });
  }
  g.globalAlpha = 1;
  const tipFrom = openX ?? lastSeen?.x ?? 0;
  g.font = "10px system-ui, sans-serif";
  // Picked candidates draw the bands of their next point themselves; the first listed draw an arrow to each range instead (below).
  for (const { branch: b, places } of shown ? [] : bundle) {
    const text = places.join(t("fxv.join"));
    if (plot <= tipFrom) break;
    if (b.kind === "next") {
      const y0 = Math.max(top, Math.min(y(b.high), y(b.low))), y1 = Math.min(bottom, Math.max(y(b.high), y(b.low)));
      if (y1 <= y0) continue;
      g.fillStyle = tone("rgba(59,68,83,.07)"); g.fillRect(tipFrom, y0, plot - tipFrom, y1 - y0);
      g.strokeStyle = tone("rgba(59,68,83,.35)"); g.lineWidth = 1;
      g.strokeRect(Math.round(tipFrom) + .5, Math.round(y0) + .5, Math.round(plot - tipFrom) - 1, Math.round(y1 - y0) - 1);
      const w = g.measureText(text).width, at = room.place(plot - w - 3, Math.max(top + 9, Math.min(bottom - 1, (y0 + y1) / 2 + 3.5)), w, 2);
      if (at !== undefined) { g.fillStyle = tone(SHAPE_INK); g.fillText(text, plot - w - 3, at); }
    }
  }
  if (shown) {
    // The shapes' own lines, drawn as a hand would: through their tops or bottoms, from where the shape starts, on past the tip.
    const tagsOf = (places: number[]) => places.map(n => shown.tags[n - 1]).join(t("fxv.join"));
    // Dow first: the trend line through the last two valleys (up) or peaks (down), and the levels that end the trend; support and
    // resistance as levels from the point they were made. A level they share is drawn once, both names on it.
    const levels = new Map<number, { from: number; names: string[] }>();
    // Keyed by the price as written (直近の山 and 抵抗 at 160.601 were two keys a hair apart, two labels on one line).
    const level = (raw: number, from: number, name: string) => { const price = Number(raw.toFixed(digits)), had = levels.get(price); if (had) { if (!had.names.includes(name)) had.names.push(name); had.from = Math.min(had.from, from); } else levels.set(price, { from, names: [name] }); };
    const d = shown.dow;
    if (d?.line) shapeLine(g, { price: d.line[1].price, through: d.line, from: d.line[0].t }, true, t("fxd.dow", { arrow: d.trend === "up" ? "↑" : "↓" }), xAt, y, plot, top, bottom, 1.5, room, true);
    for (const e of d?.ends ?? []) level(e.price, e.t, d!.trend === "neither" ? t(e.side === "peak" ? keyOf("fxh.lvl.peak") : keyOf("fxh.lvl.valley")) : t(d!.trend === "up" ? keyOf("fxh.lvl.endUp") : keyOf("fxh.lvl.endDown")));
    if (shown.levels.resistance) level(shown.levels.resistance.price, shown.levels.resistance.t, t("fxh.lvl.resistance"));
    if (shown.levels.support) level(shown.levels.support.price, shown.levels.support.t, t("fxh.lvl.support"));
    for (const [price, { from, names }] of levels) shapeLine(g, { price, through: null, from }, true, `${names.join(t("fxv.join"))} ${price.toFixed(digits)}`, xAt, y, plot, top, bottom, 1, room);
    for (const l of shapeLinesOf(s, shown.cands)) shapeLine(g, l, l.complete, tagsOf(l.places), xAt, y, plot, top, bottom, 1.5, room);
    // The way the price would go for each: a dotted arrow from the tip into the room, ending on the range its next point falls in
    // (a bracket from low to high), named by the places in the list.
    const tipY = s.open ? y(s.open.price) : lastSeen ? y(lastSeen.p.price) : undefined;
    const lastX = xOf(s.open?.t ?? lastSeen?.p.t ?? 0) ?? tipFrom, space = plot - lastX;
    if (tipY !== undefined && space > 24) {
      const x1 = lastX + space * .6;
      g.strokeStyle = tone(SHAPE_INK); g.fillStyle = tone(SHAPE_INK); g.lineWidth = 1.5; g.globalAlpha = .8;
      for (const { next, places } of nextOf(shown.cands)) {
        const yl = y(next.low), yh = y(next.high), y1 = Math.max(top, Math.min(bottom, (yl + yh) / 2));
        g.setLineDash([2, 3]); g.beginPath(); g.moveTo(lastX, tipY); g.lineTo(x1 - 5, y1); g.stroke(); g.setLineDash([]);
        const ang = Math.atan2(y1 - tipY, x1 - 5 - lastX);
        g.beginPath(); g.moveTo(x1 - 5, y1); g.lineTo(x1 - 5 - 6 * Math.cos(ang - .45), y1 - 6 * Math.sin(ang - .45)); g.lineTo(x1 - 5 - 6 * Math.cos(ang + .45), y1 - 6 * Math.sin(ang + .45)); g.closePath(); g.fill();
        const b0 = Math.max(top, Math.min(yl, yh)), b1 = Math.min(bottom, Math.max(yl, yh));
        g.beginPath(); g.moveTo(x1 + 3, b0); g.lineTo(x1, b0); g.lineTo(x1, b1); g.lineTo(x1 + 3, b1); g.stroke();
        const tags = tagsOf(places), at = room.place(x1 + 5, Math.max(top + 9, Math.min(bottom - 2, y1 + 3.5)), g.measureText(tags).width, 2);
        if (at !== undefined) g.fillText(tags, x1 + 5, at);
      }
      g.globalAlpha = 1;
    }
  }
  if (!pick) return;
  const { solid, tip } = candidatePoints(s, pick);
  const at = solid.map(p => ({ p, x: xOf(p.t) }));
  g.lineWidth = 2.25; g.strokeStyle = tone(SHAPE_INK);
  g.beginPath(); at.forEach(({ p, x }, i) => { if (x === undefined) return; if (i === 0 || at[i - 1].x === undefined) g.moveTo(x, y(p.price)); else g.lineTo(x, y(p.price)); }); g.stroke();
  for (const { p, x } of at) if (x !== undefined) { g.fillStyle = tone(SHAPE_INK); g.beginPath(); g.arc(x, y(p.price), 3.5, 0, Math.PI * 2); g.fill(); }
  const last = at.at(-1);
  const tipX = tip ? xOf(tip.t) : undefined;
  if (tip && last?.x !== undefined && tipX !== undefined) {
    g.setLineDash([2, 3]); g.lineWidth = 1.75; g.strokeStyle = tone(SHAPE_INK);
    g.beginPath(); g.moveTo(last.x, y(last.p.price)); g.lineTo(tipX, y(tip.price)); g.stroke(); g.setLineDash([]);
  }
  const from = tipX ?? last?.x ?? 0;
  // The lines the close may cross, from the shape's first point: darker where the shape completes, paler where the candidate goes.
  g.font = "10px system-ui, sans-serif";
  const first = solid[0]?.t ?? tip?.t ?? 0;
  for (const l of pick.lines)
    shapeLine(g, { price: l.price, through: l.through, from: first }, l.role === "complete", `${t(l.role === "complete" ? keyOf("fxh.role.complete") : keyOf("fxh.role.drop"))}${l.crossed ? t("fxh.crossed") : ""}`, xAt, y, plot, top, bottom, 1.5, room);
  if (pick.next) {
    const y0 = Math.max(top, Math.min(y(pick.next.high), y(pick.next.low))), y1 = Math.min(bottom, Math.max(y(pick.next.high), y(pick.next.low)));
    if (y1 > y0 && plot > from) {
      g.fillStyle = tone("rgba(59,68,83,.10)"); g.fillRect(from, y0, plot - from, y1 - y0);
      g.strokeStyle = tone("rgba(59,68,83,.45)"); g.lineWidth = 1;
      g.strokeRect(Math.round(from) + .5, Math.round(y0) + .5, Math.round(plot - from) - 1, Math.round(y1 - y0) - 1);
    }
    g.font = "11px system-ui, sans-serif";
    const label = t("fxd.pick", { shape: shapeName(pick.shape), used: pick.points_used, total: pick.points_total, side: t(pick.next.side === "peak" ? keyOf("fxh.peak") : keyOf("fxh.valley")), low: pick.next.low.toFixed(digits), high: pick.next.high.toFixed(digits) });
    // The name goes in the plot's top-left corner on a pale backing, so it never sits on the candles where they are read.
    const w = g.measureText(label).width;
    g.fillStyle = tone("rgba(255,255,255,.88)"); g.fillRect(2, top + 2, w + 8, 16);
    g.fillStyle = tone(SHAPE_INK); g.fillText(label, 6, top + 14);
  }
}

/** The bundle in words, highest price first: each way on and the shapes left along it (their places in the list). */
function WaysOn({ bundle, names, digits }: { bundle: { branch: ShapeBranch; places: number[] }[]; names: string[]; digits: number }) {
  useLang();
  if (!bundle.length) return null;
  return <details className="fx-shapes-rest">
    <summary>{t("fxh.ways", { n: bundle.length })}</summary>
    <ul className="fx-shapes-ways">
      {bundle.map(({ branch: b, places }, n) => <li key={n} className="num">
        {t("fxh.way.item", { what: b.kind === "next" ? t("fxh.way.next", { side: t(b.side === "peak" ? keyOf("fxh.peak") : keyOf("fxh.valley")), low: b.low.toFixed(digits), high: b.high.toFixed(digits) }) : t("fxh.way.line", { role: t(b.role === "complete" ? keyOf("fxh.role.complete") : keyOf("fxh.role.drop")), price: b.price.toFixed(digits), dir: t(b.cross === "above" ? keyOf("fxh.dir.up") : keyOf("fxh.dir.down")) }), places: places.map(n => names[n - 1]).join(t("fxv.join")) })}
      </li>)}
    </ul>
  </details>;
}

/**
 * 系統ごとのまとめ: Dow's trend and the levels that end it, support and resistance, and the first listed of each family with its fit
 * (the answer's score) and the textbook way out. Facts and the screen's own conditions only, no verdict; the tags are those on the chart.
 */
function Families({ top, drawn, setDrawn, minPoints, minScore, digits }: { top: ShapeTop; drawn: ShapeFamily[]; setDrawn: (f: ShapeFamily[]) => void; minPoints: number; minScore: number; digits: number }) {
  useLang();
  const d = top.dow, r = top.levels.resistance, sp = top.levels.support;
  const when = (t: number) => jstText(t);
  return <dl className="fx-families" aria-label={t("fxh.fam.aria")}>
    <dt>{t("fxh.dow")}</dt>
    <dd>{d ? <>{trendName(d.trend)}{d.trend !== "neither"
      ? t("fxh.dow.ends", { price: d.ends[0].price.toFixed(digits), side: t(d.ends[0].side === "peak" ? keyOf("fxh.peak") : keyOf("fxh.valley")), dir: t(d.trend === "up" ? keyOf("fxh.below") : keyOf("fxh.above")), run: t(d.trend === "up" ? keyOf("fxh.run.up") : keyOf("fxh.run.down")) })
      : t("fxh.dow.neither", { peak: d.peaks[1].price.toFixed(digits), valley: d.valleys[1].price.toFixed(digits) })}</> : t("fxh.dow.none")}</dd>
    <dt>{t("fxh.sr")}</dt>
    <dd className="num">{r ? t("fxh.sr.resistance", { price: r.price.toFixed(digits), at: when(r.t) }) : t("fxh.sr.noPeak")}{t("fxh.sr.join")}{sp ? t("fxh.sr.support", { price: sp.price.toFixed(digits), at: when(sp.t) }) : t("fxh.sr.noValley")}</dd>
    {FAMILIES.map(f => {
      const first = top.firsts.find(x => x.family.id === f.id), c = first?.cand;
      return <Fragment key={f.id}><dt><label><input type="checkbox" checked={drawn.includes(f.id)}
        onChange={e => setDrawn(e.target.checked ? [...drawn, f.id] : drawn.filter(x => x !== f.id))} /> {f.name}</label></dt>
        <dd className="num">{c ? t("fxh.cand.line", { tag: first.tag, shape: shapeName(c.shape), used: c.points_used, total: c.points_total, prov: c.provisional ? t("fxh.cand.tip") : "", min: c.score_min.toFixed(2), mean: c.score_mean.toFixed(2), stage: c.stage ? t("fxh.cand.stage", { name: stageName(c.stage) }) : "" })
          : t("fxh.cand.none", { points: minPoints, min: minScore.toFixed(2) })}</dd></Fragment>;
    })}
  </dl>;
}

/**
 * The fold of 形の候補: closed, nothing is read or drawn; open, the candidates at the right end of the chart. The list shows those of
 * enough points and score (the conditions are this screen's, kept on this device) and folds the rest, counted; every one can be picked.
 */
/** The stretches in view, newest first, with what each measured (folded; no name, no judgement). */
function Segments({ segments, unit = "pips" }: { segments: ShapeSegment[]; unit?: string }) {
  useLang();
  if (segments.length === 0) return <p className="muted fx-view-note">{t("fxh.seg.none")}</p>;
  // Yen (a crypto symbol's) in whole yen with the thousands marked; pips to a tenth.
  const width = (v: number) => unit === "pips" ? v.toFixed(1) : num(Math.round(v));
  const pips = (v: number) => `${v > 0 ? "+" : ""}${width(v)}`;
  return <details className="fx-shapes-segments">
    <summary>{t("fxh.seg.summary", { n: segments.length })}</summary>
    <table className="fx-shapes-segment-table">
      <thead><tr><th>{t("fxh.seg.period")}</th><th>{t("fxh.seg.run")}</th><th className="num">{t("fxh.seg.bars")}</th><th className="num">{t("fxh.seg.net")}</th><th className="num">{t("fxh.seg.path")}</th><th className="num">{t("fxh.seg.ratio")}</th><th className="num">{t("fxh.seg.band")}</th></tr></thead>
      <tbody>{[...segments].reverse().map(g => <tr key={g.from}>
        <td>{jstText(g.from).slice(5)}〜{g.open ? t("fxh.seg.now") : jstText(g.to).slice(5)}</td>
        <td>{runGlyph(g.run)} {runName(g.run)}</td>
        <td className="num">{num(g.bars)}</td>
        <td className="num">{pips(g.net)} {unit}</td>
        <td className="num">{width(g.path)} {unit}</td>
        <td className="num">{g.ratio === null ? "—" : g.ratio.toFixed(2)}</td>
        <td className="num">{width(g.band)} {unit}</td>
      </tr>)}</tbody>
    </table>
    <p className="muted fx-view-note">{t("fxh.seg.note")}</p>
  </details>;
}

export function ShapesPanel({ segmentsOn, setSegmentsOn, wideK, frameLabel, latest, on, setOn, k, auto, setK, shapes, top, families, setFamilies, pick, setPick, minPoints, setMinPoints, minScore, setMinScore, note, again, digits, unit }: {
  top?: ShapeTop; families: ShapeFamily[]; setFamilies: (f: ShapeFamily[]) => void; on: boolean; setOn: (on: boolean) => void; k: number; auto: boolean; setK: (k: number | undefined) => void; shapes?: Shapes; pick: number | "top" | "none"; setPick: (p: number | "top" | "none") => void;
  minPoints: number; setMinPoints: (v: number) => void; minScore: number; setMinScore: (v: number) => void; note: string; again: () => void; digits: number; frameLabel: string; latest: number;
  segmentsOn: boolean; setSegmentsOn: (on: boolean) => void; wideK?: number;
  /** The unit of the stretches' widths: pips, or 円 for a crypto symbol (its widths are yen). */
  unit?: string;
}) {  useLang();

  const split = shapes ? splitCandidates(shapes.candidates, minPoints, minScore) : undefined;
  const row = (i: number) => {
    const c = shapes!.candidates[i];
    return <label key={`${c.shape}-${c.points_used}-${c.provisional}`}>
      <input type="radio" name="fx-shape" checked={pick === i} onChange={() => setPick(i)} />
      <span className="fx-shape-name">{shapeName(c.shape)}{wayGlyph(bookWay(c.shape)) && <span className="fx-shape-way" title={t("fxh.bookWay")}> {wayGlyph(bookWay(c.shape))}</span>}</span>
      <span className="num muted fx-shape-info">
        {t("fxh.info", { stage: c.stage ? t("fxh.info.stage", { name: stageName(c.stage) }) : "", used: c.points_used, total: c.points_total, prov: c.provisional ? t("fxh.cand.tip") : "", min: c.score_min.toFixed(2), mean: c.score_mean.toFixed(2) })}
        {c.next && t("fxh.info.next", { side: t(c.next.side === "peak" ? keyOf("fxh.peak") : keyOf("fxh.valley")), low: c.next.low.toFixed(digits), high: c.next.high.toFixed(digits) })}
      </span>
    </label>;
  };
  return <details className="fx-shapes" open={on} onToggle={e => setOn((e.currentTarget as HTMLDetailsElement).open)}>
    <summary>{t("fxh.title")}{on && split ? t("fxh.count", { n: split.shown.length, rest: split.rest.length ? t("fxh.count.rest", { n: split.rest.length }) : "" }) : ""}</summary>
    {on && <div className="fx-shapes-body">
      <div className="fx-shapes-tools">
        <label>{t("fxh.k")}<input type="number" min={1} max={50} value={k} onChange={e => { const v = Math.round(Number(e.target.value)); if (v >= 1 && v <= 50) setK(v); }} /></label>
        <label className="fx-shapes-auto"><input type="checkbox" checked={auto} onChange={e => setK(e.target.checked ? undefined : k)} />{t("fxh.auto")}</label>
        <label>{t("fxh.minPoints")}<input type="number" min={3} max={6} value={minPoints} onChange={e => { const v = Math.round(Number(e.target.value)); if (v >= 3 && v <= 6) setMinPoints(v); }} /></label>
        <label>{t("fxh.minScore")}<input type="number" min={0} max={1} step={0.05} value={minScore} onChange={e => { const v = Number(e.target.value); if (e.target.value !== "" && v >= 0 && v <= 1) setMinScore(v); }} /></label>
        <label className="fx-shapes-auto"><input type="checkbox" checked={segmentsOn} onChange={e => setSegmentsOn(e.target.checked)} />{t("fxh.cut")}{segmentsOn && wideK !== undefined ? t("fxh.cut.k", { k: wideK }) : ""}</label>
        <button type="button" className="secondary" onClick={again}>{t("fxh.again")}</button>
      </div>
      {note && <p role="status" className="muted">{note}</p>}
      {shapes && <p className="muted fx-view-note">
        {t("fxh.read", { at: shapes.at !== null ? t("fxh.read.at", { at: jstText(shapes.at) }) : "", frame: frameLabel, n: num(shapes.points.length), late: shapes.at !== null && latest - shapes.at > 2 * MINUTE ? t("fxh.read.late", { at: jstText(shapes.at) }) : "" })}
      </p>}
      {shapes?.segments && <Segments segments={shapes.segments} unit={unit} />}
      {shapes && top && pick === "top" && <Families top={top} drawn={families} setDrawn={setFamilies} minPoints={minPoints} minScore={minScore} digits={digits} />}
      {shapes && shapes.candidates.length === 0 && <p className="muted">{t("fxh.none")}</p>}
      {split && shapes!.candidates.length > 0 && <div className="fx-shapes-list" role="radiogroup" aria-label={t("fxh.title")}>
        <label><input type="radio" name="fx-shape" checked={pick === "top"} onChange={() => setPick("top")} /><span>{t("fxh.top")}</span></label>
        <label><input type="radio" name="fx-shape" checked={pick === "none"} onChange={() => setPick("none")} /><span>{t("fxh.off")}</span></label>
        {split.shown.map(i => row(i))}
        {split.rest.length > 0 && <details className="fx-shapes-rest" open={typeof pick === "number" && split.rest.includes(pick)}>
          <summary>{t("fxh.rest", { n: split.rest.length })}</summary>
          {split.rest.map(i => row(i))}
        </details>}
      </div>}
      {shapes && top && pick === "top" && <WaysOn bundle={top.ways} names={top.tags} digits={digits} />}
    </div>}
  </details>;
}
