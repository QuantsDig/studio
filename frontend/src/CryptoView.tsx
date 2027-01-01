// 暗号資産の画面 (/crypto; the user 2026-12-13 on a card: 為替の横に別の入口). The currency screen's chart and its reading of bars,
// on the crypto symbols' 1-minute bars (GET /api/crypto/…): traded prices, so no BID/ASK and no spread to show, a volume pane,
// and a dashed line where the bars step over the weekly maintenance. Nothing here is mixed with the currency pairs' figures.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ApiError, cryptoApi, cryptoFollowApi, cryptoTicksApi, providerApi, qqlApi, strategyApi, type StrategyVersion, type CryptoClosedWindow, type CryptoSymbols, type CryptoSymbolRow, type CryptoRecentPlace, type CryptoTrade, type CryptoTickCapture, type FxCall, type FxFollow, type FxLiveBar, type FxQuote } from "./api";
import CryptoSignals from "./CryptoSignals";
import { AHEAD_DAYS, Candles, MINI_BARS, OverlayTools, ShapesPanel, UPPER_BARS, frameLabelOf, priceOnly, UPPER_WIDE, initialSpan, upperFrames, useBars, useNarrow, useShapes, useTicksHeldState, type BarsRead, type Quote } from "./FxView";
import { cryptoShapesPath } from "./fxShapes";
import { overlayOf, type Overlay } from "./indicators";
import {
  DAY, FIRST_SPAN, FRAMES, HOUR, MINUTE, RANGES, RANGE_NAMES, SECOND_FRAMES, ago, autoFrame, cryptoAssetOf, frameOf, fxMarket, isSecondFrame, jstText, lastBarsFrom, rightPad, secondsOf, summaryText,
  tradeMarks, tradeSummary, tradedFrame, tradedFrameWithSeconds, trialTotals, type ChartFrameId, type FrameId, type TradeMark,
} from "./fxViewLogic";
import { CRYPTO_AI } from "./cryptoViewAi";
import { RECENT_KEPT, TAPE, addTrades, applyPush, emptyHeld, liveOf, mergeBefore, type Held, type TradeWay } from "./cryptoStream";
import { keyOf, plural, t, useLang } from "./i18n";
import { num } from "./i18n/fmt";
import { tn } from "./i18n/nodes";
import { Link } from "./nav";
import { useScreenHandle } from "./screenBridge";
import { fxBarsView, jstMinute } from "./screenView";
import { priceDigits, priceText, useSymbolDigits } from "./cryptoDigits";
import "./qql.css";
import "./fx-view.css";

const PICK = "qrp.crypto-view.symbol";
/** The lines drawn over the bars, remembered on this device apart from the currency chart's (their scales differ). */
const OVERLAY_KEY = "qrp.crypto-view.overlay";
/** 上位足 on this device, apart from the currency chart's (on unless turned off; off by default on a narrow window, as there). */
const UPPER_KEY = "qrp.crypto-view.upper";
/** The Strategy laid over the chart and the costs it is tried with, per symbol on this device (`<key>.<symbol>`, as the currency chart keeps its Strategy per pair; nothing is saved on the Service). */
const TRIAL_KEY = "qrp.crypto-view.trial";
/** 1枚 or 並べる on this device, apart from the currency screen's. */
const LAYOUT_KEY = "qrp.crypto-view.layout";
/** What the large chart shows, followed by the small ones of 並べる. */
type CryptoShown = { frame: ChartFrameId; from: number; to: number; overlay: Overlay };
const read = (key: string) => { try { return localStorage.getItem(key) ?? undefined; } catch { return undefined; } };
const write = (key: string, value: string) => { try { localStorage.setItem(key, value); } catch { /* this page only */ } };
const messageOf = (e: unknown) => e instanceof Error ? e.message : String(e);
/** BTC_JPY → BTC/JPY, as the currency pairs are written. */
export const symbolText = (symbol: string) => symbol.replace("_", "/");
/** The expected closed windows (each repeating from `first` every `every_ms`) laid out over `from`..`to`, as the chart's dashed lines take them. */
export function closedWindows(windows: CryptoClosedWindow[], from: number, to: number): { from: number; to: number }[] {
  const out: { from: number; to: number }[] = [];
  for (const w of windows) {
    if (!(w.every_ms > 0) || !(w.length_ms > 0)) continue;
    let at = w.first + Math.ceil((from - w.length_ms - w.first) / w.every_ms) * w.every_ms;
    for (; at < to; at += w.every_ms) out.push({ from: at, to: at + w.length_ms });
  }
  return out.sort((a, b) => a.from - b.from);
}
/** How often the trades written down are looked at while bars of seconds are shown (ms). */
const SECONDS_EVERY = 2000;

/** How often the latest trades are read while they are being written down (ms). */
const RECENT_EVERY = 1000;
/** How often the trades are looked at again while they are not being written down (ms): written down again, they come back without a reload. */
const RECENT_NOT_WRITING_EVERY = 10_000;
/** A pushed stream that has sent nothing (its ping every 15 s too) for this long (ms) is taken as lost: the reads take over, and the screen says the trades have stopped coming. */
export const STREAM_QUIET_MS = 40_000;
/** How often that is looked at (ms). */
const STREAM_LOOK_MS = 5000;
/** The failed reads in a row after which the trades are told as lost. */
const READS_LOST = 2;

/**
 * The trades being written down at this machine: the newest trade is the price now, and the trades since the page opened make the bars
 * after the last one read (liveBars), as the currency rates do (the user 2026-12-16).
 * Pushed by the Service (`GET /api/crypto/stream`, SSE: cryptoStream.ts), so the price, the list and the bars being made come as the
 * trades do; read every second (GET /api/crypto/ticks/recent) where the push cannot be had (an older Service, refused). Redrawing follows
 * the screen's frames, not each event. None while they are not written down, or where they cannot be read (a LAN peer).
 */
export function useRecentTrades(symbol: string, on: boolean): { quote?: Quote; tape: CryptoTrade[]; writing?: boolean; way: TradeWay; lost?: boolean } {
  type State = { quote?: Quote; tape: CryptoTrade[]; writing?: boolean; way: TradeWay; lost?: boolean };
  const [state, setState] = useState<State>({ tape: [], way: "none" });
  useEffect(() => {
    setState({ tape: [], way: "none" });
    if (!on) return;
    const ask = new AbortController();
    let stop = false, polling = false, timer: ReturnType<typeof setTimeout> | undefined, frame = 0, source: EventSource | undefined, quiet: ReturnType<typeof setInterval> | undefined;
    // --- Pushed.
    let held: Held = emptyHeld;
    // The minutes before the trades this page has (made of the files' trades, read once): asked when a run of minutes begins (the first snapshot, a Service
    // started again, trades lost), not at each minute and not again for the same start. Where it cannot be had (an older Service, no answer) the minutes
    // are those of the trades seen, the first of them marked as possibly short of trades.
    let askedFor: number | undefined;
    const backfill = (origin: number | undefined, apply: (minutes: ReturnType<typeof addTrades>) => void) => {
      if (origin === undefined || askedFor === origin) return;
      askedFor = origin;
      cryptoApi.live(symbol, origin, ask.signal).then(r => { if (!stop && r && Array.isArray(r.bars) && r.bars.length > 0) apply(r.bars); }, () => {});
    };
    const show = () => {
      if (frame) return;
      const draw = () => {
        frame = 0;
        if (stop) return;
        const now = held.seen.at(-1);
        setState({ quote: now ? { now, seen: held.seen, live: liveOf(symbol, held.minutes, held.seen) } : undefined, tape: held.tape, writing: held.writing, way: "push", lost: false });
      };
      frame = typeof requestAnimationFrame === "function" ? requestAnimationFrame(draw) : (setTimeout(draw, 16) as unknown as number);
    };
    // --- Read: followed by the place in the files (not by time): a trade of the same millisecond, or one received after a later one, is not left out.
    let next: CryptoRecentPlace | null = null;
    // A read with no trade and the same place is the answer while no new trade has come (it is not an end): it is asked again every second.
    let writing = true;
    const seen: FxQuote[] = [];
    let tape: CryptoTrade[] = [], failed = 0;
    // The minutes of the trades read (the place followed makes none repeat): begun again with the first read after the writing was off.
    let minutes: FxLiveBar[] = [], origin: number | undefined;
    const wait = () => writing ? RECENT_EVERY : RECENT_NOT_WRITING_EVERY;
    const again = () => { if (!stop) timer = setTimeout(read, wait()); };
    const read = () => {
      if (stop) return;
      if (document.visibilityState === "hidden") { again(); return; }
      cryptoApi.recent(symbol, next, ask.signal).then(r => {
        failed = 0;
        // Not written down now: nothing shown, and looked at again slowly (the writing may be started again, and the trades come back).
        writing = r.writing;
        // The place is let go too: when the writing starts again, the first read gives the newest few trades, not only those after the old place
        // (which are none until a new trade comes QV).
        if (!r.writing) { next = null; seen.length = 0; tape = []; minutes = []; origin = undefined; askedFor = undefined; setState(was => was.writing === false && was.tape.length === 0 && was.quote === undefined && !was.lost ? was : { tape: [], writing: false, way: "poll" }); again(); return; }
        next = r.next;
        if (r.trades.length === 0) { setState(was => was.writing === false || was.lost ? { ...was, writing: true, lost: false } : was); again(); return; }
        for (const [t, , price] of r.trades) seen.push({ pair: symbol, bid: price, ask: price, t });
        if (origin === undefined) { origin = Math.min(...r.trades.map(x => x[0])); minutes = addTrades([], r.trades); minutes[0] = { ...minutes[0], gap: true }; }
        else minutes = addTrades(minutes, r.trades);
        const began = origin;
        backfill(began, before => { if (origin === began) { minutes = mergeBefore(minutes, before); setState(was => was.quote ? { ...was, quote: { ...was.quote, live: liveOf(symbol, minutes, seen) } } : was); } });
        // In the order received; the times put in order for the bars (a trade may come a little after a later one).
        seen.sort((a, b) => a.t - b.t);
        if (seen.length > RECENT_KEPT) seen.splice(0, seen.length - RECENT_KEPT);
        tape = [...r.trades].reverse().concat(tape).slice(0, TAPE);
        setState({ quote: { now: seen.at(-1)!, seen: [...seen], live: liveOf(symbol, minutes, seen) }, tape, writing: true, way: "poll", lost: false });
        again();
      }, e => {
        // Refused to a LAN peer: there it is not asked again (a failure of a moment is, at the next second).
        if (e instanceof ApiError && e.status === 403) { stop = true; return; }
        // The Service not answering: what is shown is of the last read, and says so after a second failure (a failure of a moment is not told).
        if (!ask.signal.aborted && ++failed >= READS_LOST) setState(was => was.lost ? was : { ...was, lost: true });
        if (!ask.signal.aborted) again();
      });
    };
    if (typeof EventSource === "function") {
      let opened = false;
      source = new EventSource(`/api/crypto/stream?symbols=${encodeURIComponent(symbol)}`);
      let heard = performance.now();
      const handler = (type: string) => (e: MessageEvent) => {
        heard = performance.now();
        try { held = applyPush(held, symbol, type, JSON.parse(e.data)); } catch { return; }
        const origin = held.origin;
        if (origin === undefined) askedFor = undefined;
        backfill(origin, before => { if (held.origin === origin) { held = { ...held, minutes: mergeBefore(held.minutes ?? [], before) }; show(); } });
        show();
      };
      for (const type of ["snapshot", "trades", "writing"]) source.addEventListener(type, handler(type) as EventListener);
      // The Service's ping (every 15 s): the stream is alive when few trades come, which is not the same as lost.
      source.addEventListener("ping", () => { heard = performance.now(); });
      source.onopen = () => { opened = true; heard = performance.now(); };
      // Opened once and then nothing, not even the ping (the Service is down, or an older one now answers no stream, or the network is cut): the browser keeps
      // trying again and the last trades stay on the screen as if they were the latest. Read instead, and say they have stopped until a read answers.
      quiet = setInterval(() => {
        if (stop || !source || performance.now() - heard < STREAM_QUIET_MS) return;
        source.close(); source = undefined;
        if (frame) { if (typeof cancelAnimationFrame === "function") cancelAnimationFrame(frame); else clearTimeout(frame); frame = 0; }
        setState(was => ({ ...was, way: "poll", lost: true }));
        if (!polling) { polling = true; read(); }
      }, STREAM_LOOK_MS);
      // Never opened (an older Service without the stream, or refused: not to a LAN peer, which the reads are not either): read instead. A stream
      // that drops reconnects by itself and is given the newest trades again (what is held is replaced, so none is repeated).
      source.onerror = () => {
        if (opened && source?.readyState !== 2) return;
        source?.close(); source = undefined;
        if (!stop && !polling) { polling = true; read(); }
      };
    } else { polling = true; read(); }
    return () => { stop = true; ask.abort(); source?.close(); clearTimeout(timer); clearInterval(quiet); if (frame) (typeof cancelAnimationFrame === "function" ? cancelAnimationFrame(frame) : clearTimeout(frame)); };
  }, [symbol, on]);
  return state;
}

const sideText = (side: CryptoTrade[1]) => t(side === "BUY" ? keyOf("cry.buy") : keyOf("cry.sell"));

/** The newest trades written down, newest first (the taker's side: who took the price, no judgement of the market). */
function Tape({ trades, digits }: { trades: CryptoTrade[]; digits: number }) {
  useLang();
  return <details className="crypto-tape">
    <summary>{t("cry.tape.summary", { n: num(trades.length), time: jstText(trades[0][0], true, true), side: sideText(trades[0][1]), price: priceText(trades[0][2], digits) })}</summary>
    <table className="asset-table">
      <thead><tr><th>{t("cry.tape.time")}</th><th title={t("cry.tape.takerTitle")}>{t("cry.tape.taker")}</th><th className="num">{t("cry.tape.price")}</th><th className="num">{t("cry.tape.size")}</th></tr></thead>
      <tbody>{trades.map(([t, side, price, size], i) => <tr key={`${t}-${i}`}>
        <td>{jstText(t, true, true)}</td><td>{sideText(side)}</td><td className="num">{priceText(price, digits)}</td><td className="num">{size}</td>
      </tr>)}</tbody>
    </table>
  </details>;
}

const readBars: BarsRead = (symbol, frame, from, to, signal) => isSecondFrame(frame)
  ? cryptoApi.secondBars(symbol, secondsOf(frame), from, to, signal) : cryptoApi.bars(symbol, frame, from, to, signal);
/** What the bars of seconds are, said where they are drawn (the user 2026-12-15: 分足以下の足になったらどこかに警告は出す). */
export const secondBarsNote = (): string => t("cry.secondBarsNote");

/**
 * What the person does first while no crypto bars are held, by where their providers stand (配る版のペルソナ, 2026-12-22:
 * before the approval the data settings have no 「暗号資産の対象銘柄」 to choose in, and after it 「先に gmo-coin を承認」 stayed).
 * gmo-coin up to 0.3.x is for a person with a GMOコイン account, as gmo-fx (the user 2026-12-22): its API key and
 * secret go in before the approval, and without them (or refused) it stands at AUTH_REQUIRED. gmo-coin 0.4.0 declares no `params`
 * (public market data only): no key is told, only its approval (`free` below).
 * - none: no provider of crypto bars is installed: no approval of a provider that is not there is told.
 * - waiting: one is installed and not approved: the key, the approval, then the symbols (they show in the data settings once approved).
 * - waitingFree: one is installed and not approved, and it has no key to enter: the approval, then the symbols.
 * - changedFree: as waitingFree, after a version that took a key: the declaration changed, so it is to be approved again.
 * - missing: approved, its key not entered (`missing_params`, or a secret not saved): it does not connect, so its declaration is not read
 *   and the data settings have no 「暗号資産の対象銘柄」 yet (2026-12-22, provider_hub start_if_ready): the key to enter.
 * - refused: its key entered and GMOコイン refused it (AUTH_REQUIRED, needs_human: a wrong key, its rights, no account): the key again.
 * - approved: the symbols to choose.
 * Unread (a failed read): the steps, without a name. Read again at each `tick` (an approval made in another tab shows).
 */
type CryptoProvider = { name: string; approval: string; spec?: { markets: string[] } | null; params?: { name: string; kind: string }[];
  secrets?: Record<string, boolean>; missing_params?: string[]; connection?: { reason?: { code: string } | null } | null };
export function cryptoStart(providers: CryptoProvider[] | undefined): "none" | "waiting" | "waitingFree" | "changedFree" | "missing" | "refused" | "approved" | "unread" {
  if (!providers) return "unread";
  const crypto = providers.filter(p => p.name === "gmo-coin" || (p.spec?.markets ?? []).includes("CRYPTO"));
  if (crypto.length === 0) return "none";
  const approved = crypto.filter(p => p.approval === "APPROVED");
  // A provider whose declaration has no settings at all (the public market data of gmo-coin) has no key to enter: only its approval is waited for.
  const free = (p: CryptoProvider) => p.params !== undefined && p.params.length === 0;
  // The declaration changed under an approval (a version that took a key, now none): it stands at CHANGED until approved again.
  if (approved.length === 0) return crypto.some(p => free(p) && p.approval === "CHANGED") ? "changedFree" : crypto.some(free) ? "waitingFree" : "waiting";
  if (approved.some(free)) return "approved";
  const entered = (p: CryptoProvider) => (p.missing_params ?? []).length === 0
    && (p.params ?? []).filter(q => q.kind === "secret").every(q => p.secrets?.[q.name] === true);
  const taken = (p: CryptoProvider) => entered(p) && p.connection?.reason?.code !== "AUTH_REQUIRED";
  return approved.some(taken) ? "approved" : approved.some(entered) ? "refused" : "missing";
}

const refusedText = (): string => t("cry.refused");
const keyNote = (): string => t("cry.keyNote");

function Start({ tick }: { tick: number }) {
  useLang();
  const [stand, setStand] = useState<ReturnType<typeof cryptoStart>>();
  useEffect(() => {
    let live = true;
    providerApi.list().then(v => { if (live) setStand(cryptoStart(v.providers)); }, () => { if (live) setStand(s => s ?? "unread"); });
    return () => { live = false; };
  }, [tick]);
  if (!stand) return <p role="status">{t("cry.start.none0")}</p>;
  const symbols = <Link href="/setup#setup-crypto-follow">{t("cry.link.follow")}</Link>;
  const providers = <Link href="/setup#setup-providers">{t("cry.link.providers")}</Link>;
  const note = keyNote();
  return <p role="status">{t("cry.start.none0")}{
    stand === "none" ? t("cry.start.none")
    : stand === "waiting" ? tn("cry.start.waiting", { providers, note })
    : stand === "waitingFree" ? tn("cry.start.waitingFree", { providers })
    : stand === "changedFree" ? tn("cry.start.changedFree", { providers })
    : stand === "missing" ? tn("cry.start.missing", { providers, note })
    : stand === "refused" ? tn("cry.start.refused", { refused: refusedText(), providers, note })
    : stand === "approved" ? tn("cry.start.approved", { symbols })
    : tn("cry.start.unread", { providers })
  }</p>;
}

/**
 * Where the taking in of the symbols stands, said on the screen (配る版で初めて開く人, 2026-12-22): a symbol taken in from GMOコイン's first
 * bar catches up oldest first, so for a while its last bar is years back (behind: a followed symbol whose last bar is over a day old).
 * Read again at each `tick` of the screen (every READ_AGAIN_MS while no symbol has bars or one is behind, with the symbols).
 * Nothing on another device (403: this machine's screen only) or where the Service does not take symbols in (404).
 */
function TakingIn({ held, tick, onBehind }: { held: { symbol: string; last: number }[]; tick: number; onBehind: (behind: boolean) => void }) {
  useLang();
  const [follow, setFollow] = useState<Awaited<ReturnType<typeof cryptoFollowApi.read>>>();
  const [keyless, setKeyless] = useState<string[]>([]);
  const lastOf = (symbol: string) => held.find(h => h.symbol === symbol)?.last;
  // A symbol whose taking in was refused for the key (AUTH_REQUIRED) is not on its way: it is told apart, with the key to enter again.
  // Not for a provider that has no key to enter (its record may still hold an AUTH_REQUIRED from the version that took one): that one is
  // told like any other symbol that is catching up. The record itself is not rewritten.
  const forKey = (p: { provider: string; last?: { code?: string | null } | null }) => p.last?.code === "AUTH_REQUIRED" && !keyless.includes(p.provider);
  const refused_ = (follow?.pairs ?? []).filter(forKey);
  const behind = (follow?.pairs ?? []).filter(p => { const last = lastOf(p.pair); return !forKey(p) && (p.last?.going || last === undefined || Date.now() - last > DAY); });
  const isBehind = behind.length > 0;
  useEffect(() => { onBehind(isBehind); }, [isBehind]);
  useEffect(() => {
    const ask = new AbortController();
    cryptoFollowApi.read(ask.signal).then(f => { if (Array.isArray(f?.pairs)) setFollow(f); }, () => {});
    providerApi.list().then(v => setKeyless(v.providers.filter(q => q.params !== undefined && q.params.length === 0).map(q => q.name)), () => {});
    return () => ask.abort();
  }, [tick]);
  if (!follow || (behind.length === 0 && refused_.length === 0)) return null;
  if (behind.length === 0) return <p role="status" className="crypto-taking-in">{tn("cry.taking.stopped", { list: refused_.map(p => symbolText(p.pair)).join(t("cry.taking.listSep")), refused: refusedText(), providers: <Link href="/setup#setup-providers">{t("cry.link.providers")}</Link> })}</p>;
  return <p role="status" className="muted crypto-taking-in">{behind.map(p => {
    const last = lastOf(p.pair);
    return t("cry.taking.one", { symbol: symbolText(p.pair), state: last === undefined ? t("cry.taking.noBars") : t("cry.taking.lastBar", { time: jstText(last) }) });
  }).join("")}{tn("cry.taking.tail", { link: <Link href="/setup#setup-crypto-follow">{t("cry.link.follow")}</Link> })}</p>;
}

/** How often the symbols and their taking in are read again while no symbol has bars or one is catching up (ms). */
export const READ_AGAIN_MS = 30_000;

export default function CryptoView() {
  useLang();
  const [list, setList] = useState<CryptoSymbols>();
  const [error, setError] = useState("");
  useEffect(() => {
    const ask = new AbortController();
    cryptoApi.symbols(ask.signal).then(setList, e => { if (!ask.signal.aborted) setError(messageOf(e)); });
    return () => ask.abort();
  }, []);
  const held = (list?.pairs ?? []).flatMap(s => s.held && s.held.minutes > 0 ? [{ symbol: s.pair, first: s.held.first, last: s.held.last, close: s.last?.bid, follow: s.follow }] : []);
  // While no symbol has bars or one is catching up, the symbols (their bars' first and last minute) and the taking in are read again
  // every READ_AGAIN_MS, so bars that come in show without a reload (dot 2026-12-22: read once on opening, a screen left open
  // through the first taking in stayed empty, or its last bar stayed old). The chart follows its last bar as it moves.
  const [behind, setBehind] = useState(false);
  const [tick, setTick] = useState(0);
  const waiting = list !== undefined && (held.length === 0 || behind || held.some(s => barsBehind(s.last, Date.now())));
  useEffect(() => {
    if (!waiting) return;
    const again = setInterval(() => { if (document.visibilityState !== "hidden") setTick(n => n + 1); }, READ_AGAIN_MS);
    return () => clearInterval(again);
  }, [waiting]);
  useEffect(() => {
    if (tick === 0) return;
    const ask = new AbortController();
    cryptoApi.symbols(ask.signal).then(setList, () => {});
    return () => ask.abort();
  }, [tick]);
  const [picked, setPicked] = useState(() => read(PICK));
  // The decimals of each symbol from the prices of the list, before its charts are drawn (so the first drawing has them).
  useMemo(() => { for (const s of list?.pairs ?? []) priceDigits(s.pair, [s.last?.bid, s.last?.ask, s.previous_close?.bid, s.previous_close?.ask]); }, [list]);
  const row = held.find(s => s.symbol === picked) ?? held[0];
  const choose = (symbol: string) => { setPicked(symbol); write(PICK, symbol); };
  const [layout, setLayoutState] = useState<"one" | "grid">(() => read(LAYOUT_KEY) === "grid" ? "grid" : "one");
  const setLayout = (l: "one" | "grid") => { setLayoutState(l); write(LAYOUT_KEY, l); };
  const [shown, setShown] = useState<CryptoShown>();
  const others = layout === "grid" && row ? held.filter(s => s.symbol !== row.symbol) : [];
  return <section className="fx-view" aria-labelledby="crypto-h">
    <h1 id="crypto-h">{t("cry.title")}</h1>
    <p className="muted">{t("cry.intro")}</p>
    <p className="muted crypto-trial-link">{tn("cry.trialLink", { link: <Link href="/strategies/new">{t("cry.newStrategy")}</Link> })}</p>
    {error && <p role="alert">{error}</p>}
    {!list && !error && <p role="status">{t("cry.loading")}</p>}
    {list && held.length === 0 && <Start tick={tick} />}
    {list && <TakingIn held={held} tick={tick} onBehind={setBehind} />}
    {held.length > 0 && <div className="fx-view-tools">
      <div role="group" aria-label={t("cry.symbols.aria")} className="fx-view-segment crypto-symbols">
        {held.map(s => <button key={s.symbol} type="button" aria-pressed={s.symbol === row?.symbol} onClick={() => choose(s.symbol)}>{symbolText(s.symbol)}</button>)}
      </div>
      {held.length > 1 && <div role="group" aria-label={t("cry.layout.aria")} className="fx-view-segment">
        <button type="button" aria-pressed={layout === "one"} onClick={() => setLayout("one")}>{t("cry.layout.one")}</button>
        <button type="button" aria-pressed={layout === "grid"} onClick={() => setLayout("grid")}>{t("fxv.layout.grid")}</button>
      </div>}
    </div>}
    {row && list && <SymbolChart key={row.symbol} symbol={row.symbol} first={row.first} last={row.last} follow={row.follow} closed={closedWindows(list.closed_windows, row.first, row.last + MINUTE)} onShown={setShown} />}
    {/* Side by side: the other symbols small under the large one, on its frame and span (as the currency screen's); pressing one makes it the large one. */}
    {list && shown && others.length > 0 && <div className="fx-grid-small" aria-label={t("cry.others.aria")}>
      {others.map(s => <CryptoMini key={s.symbol} symbol={s.symbol} first={s.first} last={s.last} close={s.close} shown={shown} closed={closedWindows(list.closed_windows, s.first, s.last + MINUTE)} pick={() => choose(s.symbol)} />)}
    </div>}
  </section>;
}

/** The minute bars are told as behind where their last one is this far before now (ms). */
export const BARS_STALE_MS = HOUR;
/** Whether the last minute bar (its start) is behind: before the minute it would be, by more than BARS_STALE_MS. */
export const barsBehind = (last: number, now: number) => now - (last + MINUTE) > BARS_STALE_MS;
/** The bars of seconds for a span lying after the last minute bar, where only they can be drawn: the shortest whose bars number no more than 600 (the longest where none do). */
export function secondsFor(length: number): ChartFrameId {
  return (SECOND_FRAMES.find(f => length / f.width <= 600) ?? SECOND_FRAMES[SECOND_FRAMES.length - 1]).id;
}

/** What stands behind a last minute bar that is old, as the Service says it (nothing where it cannot be read: another device, an older start). */
function useBehindFacts(on: boolean, writing?: boolean, readFollow = true) {
  const [facts, setFacts] = useState<{ follow?: FxFollow; capture?: CryptoTickCapture }>({});
  useEffect(() => {
    if (!on) return;
    const ask = new AbortController();
    const look = () => {
      if (readFollow) cryptoFollowApi.read(ask.signal).then(f => { if (f && Array.isArray(f.pairs)) setFacts(was => ({ ...was, follow: f })); }, () => {});
      cryptoTicksApi.read(ask.signal).then(c => { if (c && typeof c.capturing === "boolean") setFacts(was => ({ ...was, capture: c })); }, () => {});
    };
    look();
    const again = setInterval(() => { if (document.visibilityState !== "hidden") look(); }, READ_AGAIN_MS);
    return () => { ask.abort(); clearInterval(again); };
  }, [on, writing, readFollow]);
  return facts;
}

/**
 * Said above the chart while the last minute bar is old (the chart was empty, and nothing said why): the last bar's time,
 * where the bars after it come from (the trades written down, as bars of seconds, not the venue's), what the Service says of the taking in
 * and of the writing down, and where each is set. Facts only; nothing is started from here.
 */
function BehindNote({ symbol, last, ticks, now, viewingTrades, tradesWritten, follow: ofSymbol, toBars, toTrades }: {
  symbol: string; tradesWritten?: boolean; follow?: CryptoSymbolRow["follow"]; last: number; ticks?: { first: number; last: number }; now: number; viewingTrades: boolean; toBars: () => void; toTrades: () => void;
}) {
  useLang();
  // The taking in as the symbols' answer tells it (read from a LAN device too); the screen's own read of it only where the answer has none.
  const { follow, capture } = useBehindFacts(true, tradesWritten, ofSymbol === undefined);
  const mine = ofSymbol ? { last: ofSymbol.last } : follow?.pairs.find(p => p.pair === symbol);
  const trades = ticks !== undefined && ticks.last > last + MINUTE;
  const takingOn = ofSymbol ? ofSymbol.on : follow?.on;
  const taking = takingOn === undefined ? undefined : !takingOn ? t("cry.behind.off")
    : !mine ? t("cry.behind.notIn")
    : mine.last?.going ? undefined // said by the "being taken in" line (TakingIn) at the top
    : t("cry.behind.on", { result: mine.last ? (mine.last.code ? t("cry.behind.result", { status: mine.last.status, code: mine.last.code }) : mine.last.status) : t("cry.behind.none") });
  // The state of the writing down: from its own place (this machine's requests), else what the newest trades' answer says of it (a LAN device).
  const writing = capture === undefined ? (tradesWritten === undefined ? undefined : t(tradesWritten ? keyOf("cry.writing.on") : keyOf("cry.writing.off"))) : capture.capturing ? t("cry.writing.on")
    : capture.stopped ? t("cry.writing.offWhy", { why: `${capture.stopped}${capture.stopped_at ? ` ${jstText(capture.stopped_at, true, true)}` : ""}` }) : t("cry.writing.off");
  return <div className="crypto-behind" role="status">
    <p>{t("cry.behind.head", { at: jstText(last), ago: ago(now - (last + MINUTE)) })}{taking}{writing}
      {trades ? t("cry.behind.fromTrades", { to: jstText(ticks!.last, true, true) }) : ticks === undefined ? t("cry.behind.noTrades") : null}</p>
    <p className="crypto-behind-actions">
      {trades && <button type="button" className="secondary" aria-pressed={viewingTrades} onClick={toTrades}>{t("cry.behind.toTrades")}</button>}
      <button type="button" className="secondary" aria-pressed={!viewingTrades} onClick={toBars}>{t("cry.behind.toBars")}</button>
      <Link href="/setup#setup-crypto-follow">{t("cry.behind.followLink")}</Link>
      <Link href="/setup#setup-crypto-ticks">{t("cry.behind.ticksLink")}</Link>
    </p>
  </div>;
}

function SymbolChart({ symbol, first, last, follow, closed, onShown }: { symbol: string; first: number; last: number; follow?: CryptoSymbolRow["follow"]; closed: { from: number; to: number }[]; onShown?: (v: CryptoShown) => void }) {
  useLang();
  // Read every 2 s while bars of seconds are picked (the end follows the last trade written down, and the bars after the last one read
  // are read as it moves: the user 2026-12-16, a minute before); every minute otherwise.
  const [picked, setMode] = useState<"auto" | ChartFrameId>("auto");
  const [overlay, setOverlayState] = useState<Overlay>(() => overlayOf(read(OVERLAY_KEY)));
  const setOverlay = useCallback((o: Overlay) => { setOverlayState(o); write(OVERLAY_KEY, JSON.stringify(o)); }, []);
  const [secondsShown, setSecondsShown] = useState(false);
  const [upper, setUpperState] = useState(() => { const v = read(UPPER_KEY); return v === undefined ? typeof window === "undefined" || window.innerWidth >= UPPER_WIDE : v !== "off"; });
  const setUpper = (on: boolean) => { setUpperState(on); write(UPPER_KEY, on ? "on" : "off"); };
  const narrow = useNarrow();
  const { held: ticks, answered: ticksAnswered } = useTicksHeldState(symbol, cryptoApi.ticksHeld, secondsShown ? SECONDS_EVERY : undefined);
  // The end of the bars: the start of the newest minute taken in, and that minute; or the second after the last trade written down, when later.
  const recent = useRecentTrades(symbol, ticks !== undefined);
  // Pushed trades come ahead of the files (the end follows the newest of them too, as the currency chart's follows its live rates). It moves
  // once a width of the bars shown (a minute at most), not each second: each move shifts the span and has the bars read again (about 5 reads
  // a second with 5 charts, review), and the bars being made are drawn from the trades seen meanwhile (liveBars).
  const stepOf = useRef(1000);
  const pushedTo = recent.way === "push" && recent.writing && recent.quote ? Math.floor(recent.quote.now.t / stepOf.current) * stepOf.current + stepOf.current : -Infinity;
  const end = Math.max(last + MINUTE, ticks ? Math.floor(ticks.last / 1000) * 1000 + 1000 : -Infinity, pushedTo);
  // A second frame picked while the trades written down could be read, and no longer can: 自動.
  const mode = !ticks && picked !== "auto" && isSecondFrame(picked) ? "auto" : picked;
  const [span, setSpanState] = useState(() => initialSpan(first, end, FIRST_SPAN, autoFrame));
  const motion = useRef<"pan" | "zoom" | undefined>(undefined);
  type Span = { from: number; to: number };
  const setSpan = useCallback((s: Span | ((was: Span) => Span), how?: "pan" | "zoom") => { motion.current = how; setSpanState(s); }, []);
  // While the newest bar is in view, the span moves on with the trades written down (as the currency chart's with the live minutes);
  // moved back to the past, it stays where it was put.
  const lastEnd = useRef(end);
  // The end the span has followed (set with the span's move, so what reads the span after a move of the end waits for both).
  const [followedEnd, setFollowedEnd] = useState(end);
  useEffect(() => {
    const was = lastEnd.current, d = end - was;
    setFollowedEnd(end);
    if (d <= 0) return;
    lastEnd.current = end;
    // Trades written down far past the last minute bar come in view for the first time (the taking in of the minute bars is off or behind): the
    // span goes to them, as bars of seconds, in place of following into the empty time after the last minute bar.
    if (ticks && was <= last + MINUTE && ticks.last - (last + MINUTE) > BARS_STALE_MS) {
      const from = Math.min(Math.max(ticks.first, end - FIRST_SPAN), end - MINUTE);
      setSpan(s => s.to >= was ? { from, to: end + rightPad(secondsFor(end - from)) } : s);
      return;
    }
    setSpan(s => s.to >= was ? { from: s.from + d, to: s.to + d } : s);
  }, [end]);
  // 自動 follows the bars in the span (as the currency chart: a pan keeps the frame, a zoom scales it). The market is open every day,
  // so the traded time is the span itself.
  const autoKept = useRef<{ length: number; traded: number }>(undefined);
  const length = span.to - span.from;
  if (!autoKept.current || autoKept.current.length !== length) {
    const was = autoKept.current, how = motion.current;
    autoKept.current = { length, traded: !was || !how ? length : how === "pan" ? was.traded : was.traded * length / was.length };
    motion.current = undefined;
  }
  // 自動 goes to bars of seconds only over the trades written down (the whole span after the first of them).
  const inTicks = ticks !== undefined && span.from >= ticks.first;
  // A span wholly after the last minute bar has none to draw as minutes: 自動 draws the trades written down as bars of seconds there.
  const afterBars = inTicks && span.from >= last + MINUTE;
  const frame: ChartFrameId = mode === "auto" ? afterBars ? secondsFor(autoKept.current.traded) : inTicks ? tradedFrameWithSeconds(autoKept.current.traded) : tradedFrame(autoKept.current.traded) : mode;
  const frameFor = (l: number): ChartFrameId => mode === "auto" ? autoFrame(l) : mode;
  // The step the end moves by from the next draw on (a frame of seconds: its width; longer: a minute).
  stepOf.current = Math.min(Math.max(frameOf(frame).width, 1000), MINUTE);
  // The bars of seconds begin where the trades written down do: none are read before.
  const barsFirst = isSecondFrame(frame) && ticks ? ticks.first : first;
  const { kept, keptFrame, version, error, loading, cut, pending } = useBars(symbol, frame, span, barsFirst, end, readBars, recent.way === "push" && recent.writing === true);
  // Whether the bars of the frame asked for are read and drawn (an action of the AI is answered then, as on the currency chart).
  const barsNow = useRef({ frame, keptFrame, error });
  barsNow.current = { frame, keptFrame, error };
  const barsSettled = () => barsNow.current.error !== "" || (!pending.current && barsNow.current.keptFrame === barsNow.current.frame);
  const seconds = isSecondFrame(keptFrame);
  useEffect(() => setSecondsShown(isSecondFrame(frame)), [frame]);
  const pickFrame = (f: ChartFrameId) => {
    const w = frameOf(f).width, to = Math.min(span.to, end);
    setMode(f);
    // Bars of seconds exist only over the trades written down: a span outside them (the minute bars are taken in once a day, so
    // their last one is usually before the trades being written down now) moves to the newest trades, 120 bars of the width
    // (「5秒」 changed nothing).
    if (isSecondFrame(f) && ticks && (span.to <= ticks.first || span.from >= end)) { setSpan({ from: Math.max(ticks.first, end - 120 * w), to: end + rightPad(f) }); return; }
    // The same from the trades' seconds as from the 4時間: a frame of minutes picked over the time after the last minute bar (nothing there) goes
    // to where its bars are, 60 of them up to the last (QV: 1分 pressed at once was empty, through the 4時間 it was not).
    if (!isSecondFrame(f) && barsBehind(last, Date.now()) && span.from >= last + MINUTE) { setSpan({ from: last + MINUTE - 60 * w, to: last + MINUTE + 3 * w }); return; }
    if (span.to - span.from < 20 * w) setSpan({ from: to - 60 * w, to: to >= end ? end + rightPad(f) : to + 3 * w });
  };
  const zoomTo = (range: number | null) => setSpan(initialSpan(first, end, range, frameFor));
  // The decimals of the symbol's prices (the chart's pip is 1 yen for every symbol; XRP/JPY trades to three decimals): the bars, the quote and the trades seen.
  const digits = useSymbolDigits(symbol, kept, version, [recent.quote?.now.bid, recent.quote?.now.ask, ...recent.tape.map(x => x[2])]);
  const tried = useCryptoTrial(symbol, first, end, span);
  // The calls written down for the Strategies bound to the symbol (read by the signals part below), laid on the chart as the currency chart lays its own.
  const [calls, setCalls] = useState<FxCall[]>([]);
  // The last minute bar is old (the taking in is off or behind): said above the chart, with the two places to look at (the last of the bars, the newest trades).
  const now = Date.now();
  const behind = barsBehind(last, now);
  const toBars = () => { setMode("auto"); setSpan(initialSpan(first, last + MINUTE, FIRST_SPAN, autoFrame)); };
  const toTrades = () => {
    if (!ticks) return;
    const from = Math.min(Math.max(ticks.first, end - FIRST_SPAN), end - MINUTE);
    setMode("auto");
    setSpan({ from, to: end + rightPad(secondsFor(end - from)) });
  };
  useScreenHandle({
    kind: "crypto",
    view: () => ({
      symbol, frame, bars_frame: keptFrame, price: CRYPTO_AI.price,
      ...(seconds ? { bars_made_from: CRYPTO_AI.barsMadeFrom } : {}),
      ...(ticks ? { trades_written_down: { from: jstText(ticks.first, true, true), to: jstText(ticks.last, true, true) } } : {}),
      span: { from: jstMinute(span.from), to: jstMinute(Math.min(span.to, end)) },
      bars_in_view: fxBarsView(kept, span.from, span.to, digits),
      strategy: tried.chosen ? { id: tried.chosen.strategy_id, version: tried.chosen.version, name: tried.chosen.name, spread_bps: tried.costs.spread ?? null, carry_bps_per_day: tried.costs.carry ?? null } : null,
      trial: tried.trial && tried.sums ? { trades_last_year: tried.sums.all, label: tried.sums.lastN === undefined ? CRYPTO_AI.lastYear : CRYPTO_AI.newest(tried.sums.lastN), trades_in_view: tried.sums.shown ?? null, unit: CRYPTO_AI.unit } : null,
      calls: calls.slice(-20),
    }),
    // What the AI may change here (runtime.md 1.4 段2), as on the currency chart: the frame, the span and the Strategy laid over with its
    // two costs. Nothing is saved but what the buttons keep on this device; binding a Strategy (the signals) stays the reader's button.
    actions: [
      { name: "set_frame", about: ticks ? CRYPTO_AI.setFrameSeconds : CRYPTO_AI.setFrame,
        args: { frame: { type: "string", required: true, enum: ["auto", ...(ticks ? SECOND_FRAMES.map(f => f.id) : []), ...FRAMES.map(f => f.id)] } },
        run: a => {
          const f = String(a.frame);
          if (f === "auto") { setMode("auto"); return; }
          const known = [...(ticks ? SECOND_FRAMES : []), ...FRAMES].find(x => x.id === f);
          if (!known) return CRYPTO_AI.frameError;
          pickFrame(known.id as ChartFrameId);
        },
        settled: barsSettled },
      { name: "set_range", about: CRYPTO_AI.setRange, args: { range: { type: "string", required: true, enum: RANGE_NAMES.map(r => r.name) } },
        run: a => { const r = RANGE_NAMES.find(x => x.name === a.range); if (!r) return CRYPTO_AI.rangeError(RANGE_NAMES.map(x => x.name)); zoomTo(r.span); },
        settled: barsSettled },
      ...(tried.choices.length ? [{
        name: "overlay_trial" as const,
        about: CRYPTO_AI.overlayTrial,
        args: {
          strategy: { type: "string" as const, required: true, enum: ["", ...tried.choices.slice(0, 40).map(c => c.strategy_id)], about: CRYPTO_AI.strategyId },
          spread_bps: { type: "number" as const, min: 0, about: CRYPTO_AI.spread },
          carry_bps_per_day: { type: "number" as const, min: 0, about: CRYPTO_AI.carry },
        },
        run: (a: Record<string, unknown>) => tried.overlay(String(a.strategy ?? ""), a.spread_bps, a.carry_bps_per_day),
        settled: tried.settled,
      }] : []),
    ],
  });
  const label = frameOf(frame).label;
  // The minute frames only are followed by the small charts: bars of seconds exist only where the trades of each are written down.
  const followed = isSecondFrame(keptFrame) ? "m1" : keptFrame;
  useEffect(() => { onShown?.({ frame: followed, from: span.from, to: span.to, overlay: priceOnly(overlay) }); }, [followed, span.from, span.to, overlay]);
  // 形の候補: the currency chart's, read on the trade prices (the minute bars while seconds are drawn; kept apart from the currency's).
  const sh = useShapes({ keys: "qrp.crypto-view.shapes", id: symbol, pathOf: (f, from, to, k, wide) => cryptoShapesPath(symbol, f, from, to, k, wide),
    keptFrame: followed as FrameId, drawnFrame: keptFrame, span, end, kept, side: "mid",
    // The end moves to the last trade written down once those are read, and the span with it: the shapes are read after both, once
    // (not before and again: 2026-12-22 本番, two of the same 1分 read on opening).
    ready: ticksAnswered && followedEnd === end });
  // 上位足: the longer frames of the same symbol up to where the main chart ends, the main chart's span shaded (the currency chart's).
  const uppers = upperFrames(keptFrame as FrameId);
  const upperOverlay = priceOnly(overlay);
  const upperRow = <div className="fx-upper" aria-label={t("fxv.upper")} style={{ "--n": uppers.length } as React.CSSProperties}>
    {uppers.map(f => <CryptoUpper key={f} symbol={symbol} frame={f} upTo={Math.min(span.to, end, behind ? last + MINUTE : Infinity)} lastBar={behind && span.to > last + MINUTE ? last : undefined} band={span} first={first} end={end} closed={closed} overlay={upperOverlay} pick={() => pickFrame(f)} />)}
  </div>;
  return <section className="fx-view-pair" aria-label={t("cry.chart.aria", { symbol: symbolText(symbol) })}>
    <h2>{symbolText(symbol)}</h2>
    <div className="fx-view-tools">
      <div role="group" aria-label={t("fxv.frame.aria")} className="fx-view-segment">
        <button type="button" aria-pressed={mode === "auto"} onClick={() => setMode("auto")}>{mode === "auto" ? t("fxv.autoWith", { frame: label }) : t("fxv.auto")}</button>
        {ticks && SECOND_FRAMES.map(f => <button key={f.id} type="button" aria-pressed={mode === f.id} onClick={() => pickFrame(f.id)}
          aria-label={t("cry.sec.aria", { frame: f.label })} title={t("cry.sec.title")}>{f.label}</button>)}
        {FRAMES.map(f => <button key={f.id} type="button" aria-pressed={mode === f.id} onClick={() => pickFrame(f.id)}>{f.label}</button>)}
      </div>
      <div role="group" aria-label={t("fxv.range.aria")} className="fx-view-segment">
        {RANGES.map(r => <button key={r.label} type="button" onClick={() => zoomTo(r.span)}>{r.label}</button>)}
      </div>
      <button type="button" className="secondary" aria-pressed={upper} onClick={() => setUpper(!upper)} title={t("fxv.upper.title")}>{t("fxv.upper")}</button>
    </div>
    {error && <p role="alert">{error}</p>}
    {upper && !narrow && uppers.length > 0 && upperRow}
    {behind && <BehindNote symbol={symbol} last={last} ticks={ticks} now={now} viewingTrades={span.from >= last + MINUTE} tradesWritten={recent.writing} follow={follow} toBars={toBars} toTrades={toTrades} />}
    {seconds && <p className="second-bars-note" role="note">{secondBarsNote()}</p>}
    <Candles kept={kept} trial={tried.trial} calls={calls} shapes={sh.shapesOn ? sh.shapes : undefined} shapeTop={sh.shapeTop}
      shapePick={sh.shapesOn && sh.shapes && typeof sh.shapePick === "number" ? sh.shapes.candidates[sh.shapePick] : undefined} closed={closed} version={version} side="mid" span={span} setSpan={setSpan} pip={1} digits={digits} frame={keptFrame} first={barsFirst} end={end}
      quote={recent.quote} takenTo={isSecondFrame(keptFrame) ? undefined : last} madeFrom="trades" overlay={overlay} onDraw={() => {}} minSpan={ticks ? MINUTE : 30 * MINUTE}
      emptyAction={!isSecondFrame(keptFrame) && last < span.from ? <button type="button" className="secondary" onClick={toBars}>{t("cry.behind.toBars")}</button> : undefined} />
    {/* On a phone, under the main chart (as the currency chart's). */}
    {upper && narrow && uppers.length > 0 && upperRow}
    {recent.lost && <p role="status" className="muted fx-view-note">{t("cry.lost")}</p>}
    {recent.tape.length > 0 && <Tape trades={recent.tape} digits={digits} />}
    <OverlayTools overlay={overlay} setOverlay={setOverlay} note={t("cry.linesNote")} />
    <ShapesPanel {...sh.panel} latest={end} frameLabel={frameLabelOf(followed as FrameId)} digits={digits} unit={t("cry.unit.yen")} />
    {tried.panel}
    <p className="muted fx-view-note">
      {loading ? t("fxv.note.loading") : ""}{cut ? t("cry.note.cut") : ""}
      {t("cry.note.lastFetched", { at: jstText(last), ago: ago(Date.now() - (last + MINUTE)) })}{t("cry.note.rest")}
      {!ticks && ticksAnswered && !behind && tn("cry.note.noTicks", { link: <Link href="/setup#setup-crypto-ticks">{t("cry.link.ticks")}</Link> })}
      {ticks && t("cry.note.ticks", { from: jstText(ticks.first), to: jstText(ticks.last, true, true) })}
    </p>
    {/* Below the chart's own note (the last bar, the dotted lines, the volume), which is about the chart above. */}
    <CryptoSignals symbol={symbol} onCalls={setCalls} />
  </section>;
}

/** The bars of a longer frame of the symbol: the last 60 up to where the main chart ends (as the currency chart's UpperChart, on the
 * symbol's traded prices); a click shows that frame large. */
function CryptoUpper({ symbol, frame, upTo, lastBar, band, first, end, closed, overlay, pick }: {
  symbol: string; lastBar?: number; frame: FrameId; upTo: number; band: { from: number; to: number }; first: number; end: number; closed: { from: number; to: number }[]; overlay: Overlay; pick: () => void;
}) {
  useLang();
  const w = frameOf(frame).width;
  const byTime = upTo - UPPER_BARS * w;
  const span0 = { from: byTime - AHEAD_DAYS * DAY, to: upTo + 3 * w };
  const { kept, keptFrame, version, error, loading, waiting } = useBars(symbol, frame, span0, first, end, readBars, true, { priority: 1 });
  const from = keptFrame === frame ? lastBarsFrom(kept, upTo, UPPER_BARS, first) : undefined;
  const span = { from: from ?? byTime, to: span0.to };
  const digits = useSymbolDigits(symbol, kept, version);
  return <section className="fx-upper-card" aria-label={t("fxv.upperCard.aria", { pair: symbolText(symbol), frame: frameOf(frame).label })}>
    <button type="button" className="link-button fx-grid-name" onClick={pick} title={t("fxv.upperCard.title", { frame: frameOf(frame).label })}><strong>{frameOf(frame).label}</strong></button>
    {lastBar !== undefined && <span className="fx-upper-cut muted">{t("cry.upper.until", { at: jstText(lastBar) })}</span>}
    {error ? <p role="alert" className="fx-view-note">{error}</p>
      : <Candles waiting={waiting || loading} kept={kept} band={band} closed={closed} version={version} side="mid" span={span} pip={1} digits={digits} frame={keptFrame} first={first} end={end} overlay={overlay} compact short label={`${symbolText(symbol)} ${frameOf(frame).label}`} onDraw={() => {}} />}
  </section>;
}

type CryptoTried = { marks: TradeMark[]; frame: FrameId; name: string; id: string; version: number; total: number; truncated: boolean; summary?: unknown };
const costOf = (text: string): number | undefined => { const v = Number(text); return text.trim() !== "" && Number.isFinite(v) && v >= 0 ? v : undefined; };

/**
 * One saved Strategy of no pair laid over the symbol's chart (as the currency chart's 段2): its trades of the last year tried on the
 * symbol with the spread and the carry typed (both assumed, no defaults: qql.md 2.9a), as marks, with their totals in yen per unit.
 * Nothing is saved: the trial is not bound and orders nothing.
 */
type TrialNote = "need" | "running" | { error: string };

function useCryptoTrial(symbol: string, first: number, end: number, span: { from: number; to: number }) {
  const [kept0] = useState(() => { try { return JSON.parse(read(`${TRIAL_KEY}.${symbol}`) ?? "{}") as { id?: string; spread?: string; carry?: string }; } catch { return {}; } });
  const [choices, setChoices] = useState<StrategyVersion[]>([]);
  const [id, setId] = useState(kept0.id ?? "");
  const [spread, setSpread] = useState(kept0.spread ?? "");
  const [carry, setCarry] = useState(kept0.carry ?? "");
  const [trial, setTrial] = useState<CryptoTried>();
  const [note, setNote] = useState<TrialNote>();
  useEffect(() => { write(`${TRIAL_KEY}.${symbol}`, JSON.stringify({ id, spread, carry })); }, [symbol, id, spread, carry]);
  useEffect(() => {
    let live = true;
    strategyApi.list().then(r => {
      if (!live) return;
      setChoices(r.strategies.flatMap(x => {
        const latest = x.versions.filter(v => !v.hidden).at(-1) ?? x.versions.at(-1);
        return latest && fxMarket(latest)?.pair === null ? [latest] : [];
      }));
    }, () => {});
    return () => { live = false; };
  }, []);
  const chosen = choices.find(c => c.strategy_id === id);
  const s = costOf(spread), c = costOf(carry);
  // Asked again when the costs stop changing (typed digit by digit): 0.4 s.
  useEffect(() => {
    setTrial(undefined);
    if (!chosen) { setNote(undefined); return; }
    if (s === undefined || c === undefined) { setNote("need"); return; }
    let live = true;
    const wait = setTimeout(() => {
      setNote("running");
      const from = Math.max(first, end - 365 * DAY);
      qqlApi.runQuery({ kind: "fx_trial", strategy: { id: chosen.strategy_id, version: chosen.version }, asset: cryptoAssetOf(symbol), spread_bps: s, carry_bps_per_day: c,
        from: jstText(from).slice(0, 10), to: jstText(end + DAY).slice(0, 10), slippage_bps: 0, limit: 5000, order: "desc" })
        .then(r => {
          if (!live) return;
          const result = r as unknown as { columns: string[]; rows: unknown[][]; total_rows: number; truncated: boolean; summary?: unknown };
          setTrial({ marks: tradeMarks(result.columns, result.rows), frame: (fxMarket(chosen)?.frame ?? "m1") as FrameId, name: chosen.name, id: chosen.strategy_id, version: chosen.version,
            total: result.total_rows, truncated: result.truncated, summary: result.summary });
          setNote(undefined);
        }, e => { if (live) setNote({ error: messageOf(e) }); });
    }, 400);
    return () => { live = false; clearTimeout(wait); };
  }, [chosen?.strategy_id, chosen?.version, s, c, symbol]);
  const sums = trial ? (() => {
    const year = trialTotals(trial.summary);
    const oldest = trial.marks[0]?.entry;
    const cut = trial.truncated && oldest !== undefined && span.from < oldest;
    const lastN = year || !trial.truncated ? undefined : trial.marks.length;
    return { all: year ?? tradeSummary(trial.marks, 1), lastN, allLabel: lastN === undefined ? t("cry.sums.year") : t("cry.sums.newest", { n: num(lastN) }),
      shown: cut ? undefined : tradeSummary(trial.marks.filter(m => m.entry >= span.from && m.entry < span.to), 1), cut: cut ? oldest : undefined };
  })() : undefined;
  // The AI's overlay_trial (as the currency chart's): the Strategy and both costs at once; answered once the trial is back or refused.
  const asked = useRef<string | undefined>(undefined);
  const now = useRef({ trial, note });
  now.current = { trial, note };
  const overlay = (strategy: string, spreadBps: unknown, carryBps: unknown): string | void => {
    if (strategy === "") { asked.current = ""; setId(""); return; }
    if (!choices.some(x => x.strategy_id === strategy)) return CRYPTO_AI.notChoice;
    const ok = (v: unknown) => typeof v === "number" && Number.isFinite(v) && v >= 0;
    if (!ok(spreadBps) || !ok(carryBps)) return CRYPTO_AI.costsError;
    asked.current = strategy; setId(strategy); setSpread(String(spreadBps)); setCarry(String(carryBps));
  };
  const settled = () => {
    const want = asked.current, { trial: tr, note: n } = now.current;
    return want === "" || tr?.id === want || (n !== undefined && n !== "running");
  };
  // The totals are in yen per unit of the symbol (the trial's pips columns of a crypto asset: qql.md 2.9a).
  const unit = t("cry.unit.perUnit");
  const panel = <div className="crypto-trial" aria-label={t("cry.trial.aria")}>
    <div className="fx-view-tools fx-view-tools-below">
      <label className="fx-view-side">{t("cry.trial.pick")}<select value={chosen?.strategy_id ?? ""} onChange={e => setId(e.target.value)}>
        <option value="">{t("cry.trial.none")}</option>
        {choices.map(v => <option key={v.strategy_id} value={v.strategy_id}>{t("cry.trial.option", { name: v.name, frame: frameOf(fxMarket(v)?.frame ?? "m1").label })}</option>)}
      </select></label>
      {chosen && <>
        <label className="fx-view-side">{t("cry.trial.spread")}<input inputMode="decimal" size={6} value={spread} onChange={e => setSpread(e.target.value)} /></label>
        <label className="fx-view-side">{t("cry.trial.carry")}<input inputMode="decimal" size={6} value={carry} onChange={e => setCarry(e.target.value)} /></label>
      </>}
    </div>
    {choices.length === 0 && <p className="muted fx-view-note">{t("cry.trial.noChoices", { code: "market(fx, frame = …)" })}</p>}
    {note && <p role="status" className="muted fx-view-note">{note === "need" ? t("cry.trial.need") : note === "running" ? t("fxv.trial.running") : note.error}</p>}
    {trial && <p className="muted fx-view-note">{t("cry.trial.line", { name: trial.name, frame: frameOf(trial.frame).label, version: trial.version, count: plural(trial.total, { one: t("fxv.trial.count.one"), other: t("fxv.trial.count") }, { n: num(trial.total) }), trunc: trial.truncated ? t("fxv.trial.trunc", { n: num(trial.marks.length) }) : "", s: String(s), c: String(c) })}</p>}
    {trial && sums && <p className="fx-trial-sums" aria-label={t("cry.sums.aria")}>
      <span>{t("cry.sums.row", { label: sums.allLabel, value: sums.all ? summaryText(sums.all, unit) : t("cry.sums.none") })}</span>
      <span>{t("cry.sums.row", { label: t("cry.sums.shown"), value: sums.cut !== undefined ? t("cry.sums.cut", { n: num(trial.marks.length), at: jstText(sums.cut) }) : sums.shown ? summaryText(sums.shown, unit) : t("cry.sums.none") })}</span>
    </p>}
  </div>;
  return { trial, panel, chosen, choices, sums, costs: { spread: s, carry: c }, overlay, settled };
}

/** A small chart of 並べる: the symbol's name and last price, and its candles over the large chart's frame and span. */
function CryptoMini({ symbol, first, last, close, shown, closed, pick }: {
  symbol: string; first: number; last: number; close?: number; shown: CryptoShown; closed: { from: number; to: number }[]; pick: () => void;
}) {
  useLang();
  const end = last + MINUTE;
  const span = { from: shown.from, to: shown.to };
  const { kept, keptFrame, version, error, loading, waiting } = useBars(symbol, shown.frame, span, first, end, readBars, true, MINI_BARS);
  const digits = useSymbolDigits(symbol, kept, version, [close]);
  // The close of the symbol's last minute (as the currency cards show the list's latest middle), not of the span in view: the same
  // number whether the large chart looks at the past or not.
  return <section className="fx-grid-card" aria-label={t("cry.mini.aria", { symbol: symbolText(symbol) })}>
    <button type="button" className="link-button fx-grid-name" onClick={pick} title={t("cry.mini.title", { symbol: symbolText(symbol) })}>
      <strong>{symbolText(symbol)}</strong>
      <span className="num" title={t("cry.mini.close")}>{close === undefined ? "—" : priceText(close, digits)}</span>
    </button>
    {error ? <p role="alert" className="fx-view-note">{error}</p>
      : <Candles waiting={waiting || loading} kept={kept} closed={closed} version={version} side="mid" span={span} pip={1} digits={digits} frame={keptFrame} first={first} end={end} overlay={shown.overlay} compact label={symbolText(symbol)} onDraw={() => {}} />}
  </section>;
}
