// 旧番号 1990: the minute bars of a symbol end days back (the taking in is off), and the trades are written down up to now.
import { act, fireEvent, render, renderHook, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import CryptoView, { BARS_STALE_MS, barsBehind, secondsFor, useRecentTrades } from "./CryptoView";

beforeEach(() => localStorage.clear());
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });
const json = (value: unknown, status = 200) => new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });
const DAY = 86_400_000, HOUR = 3_600_000, MINUTE = 60_000;

type Setup = { symbolFollow?: unknown; captureRefused?: boolean; followOn?: boolean; capturing?: boolean; ticks?: { first: number; last: number } | null; recent?: (place: string) => unknown };
function serve(now: number, lastBar: number, o: Setup = {}) {
  const asked: string[] = [];
  const ticks = o.ticks === undefined ? { first: now - 2 * HOUR, last: now } : o.ticks;
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const u = String(url); asked.push(u);
    if (u === "/api/crypto/symbols") return json({ pairs: [{ pair: "BTC_JPY", pip_size: 1, held: { first: now - 400 * DAY, last: lastBar, minutes: 1000, first_day: now - 400 * DAY, last_day: lastBar }, last: null, previous_close: null, live_to: null, ...(o.symbolFollow !== undefined ? { follow: o.symbolFollow } : {}) }], max_bars: 20000, closed_windows: [], elapsed_ms: 1 });
    if (u === "/api/crypto/follow") return json({ on: o.followOn ?? false, every: 15, pairs: [], every_choices: [15], pair_choices: ["BTC_JPY"] });
    if (u === "/api/crypto/ticks/capture" && o.captureRefused) return json({ error: { code: "LAN_LOCAL_ONLY", message: "no" } }, 403);
    if (u === "/api/crypto/ticks/capture") return json({ capturing: o.capturing ?? true, pairs: null, started: now - DAY, stopped: null, stopped_at: null, bytes: 1, max_bytes: 10, max_days: 183, max_pairs: 3, pruned: null, since_start: { symbols: {}, unreadable: 0, epochs_changed: 0 } });
    if (u.startsWith("/api/crypto/ticks/held/")) return ticks ? json({ pair: "BTC_JPY", held: { ...ticks, days: 1 }, widths: [1, 5, 15, 30] }) : json({ error: { code: "LAN_LOCAL_ONLY", message: "no" } }, 403);
    if (u.startsWith("/api/crypto/ticks/recent/")) return o.recent ? json(o.recent(u.split("/").slice(5).join("/")))
      : json({ pair: "BTC_JPY", writing: true, trades: [[now - 1000, "BUY", 15_000_000, 0.01]], next: { day: "2026-12-27", at: 10 }, cut: false, elapsed_ms: 1 });
    if (u.startsWith("/api/crypto/ticks/bars/")) return json({ pair: "BTC_JPY", frame: "s30", pip_size: 1, t: [now - 30_000, now], bid: [[1, 2], [3, 4], [0, 1], [1, 2]], ask: [[1, 2], [3, 4], [0, 1], [1, 2]], volume: [1, 1], trades: [3, 4], untraded: [false, false], total: 2, truncated: false, from: 0, elapsed_ms: 1 });
    if (u.startsWith("/api/crypto/bars/")) {
      const [from, to] = u.split("/").slice(-2).map(Number);
      const t: number[] = []; for (let x = Math.max(from, lastBar - 120 * MINUTE); x <= Math.min(to, lastBar); x += MINUTE) t.push(x);
      const c = t.map(() => 100);
      return json({ pair: "BTC_JPY", frame: "m1", pip_size: 1, t, bid: [c, c, c, c], ask: [c, c, c, c], minutes: t.map(() => 1), volume: t.map(() => 1), untraded: t.map(() => false), total: t.length, truncated: false, elapsed_ms: 1 });
    }
    return json({ error: { code: "NOT_FOUND", message: "no such API" } }, 404);
  }));
  return asked;
}

it("tells the minute bars as behind only past an hour", () => {
  expect(barsBehind(1_000_000, 1_000_000 + MINUTE + BARS_STALE_MS)).toBe(false);
  expect(barsBehind(1_000_000, 1_000_000 + MINUTE + BARS_STALE_MS + 1)).toBe(true);
  expect(secondsFor(3 * HOUR)).toBe("s30");
  expect(secondsFor(2 * HOUR)).toBe("s15");
  expect(secondsFor(10 * 60_000)).toBe("s1");
});

it("opens on the trades written down, as bars of seconds, when the minute bars end days back; says why and where each is set; the last bars are one press away", async () => {
  const now = Date.now(), lastBar = now - 3 * DAY - 5 * MINUTE;
  const asked = serve(now, lastBar);
  render(<CryptoView />);
  // The first look is the seconds over the trades: bars of seconds read from the first of them, not minute bars of the empty time after the last.
  await vi.waitFor(() => expect(asked.some(u => u.startsWith("/api/crypto/ticks/bars/BTC_JPY/15/"))).toBe(true), { timeout: 3000 });
  const from = Number(asked.find(u => u.startsWith("/api/crypto/ticks/bars/BTC_JPY/15/"))!.split("/").at(-2));
  expect(from).toBeGreaterThanOrEqual(now - 2 * HOUR - 3 * HOUR);
  expect(asked.filter(u => u.startsWith("/api/crypto/bars/BTC_JPY/m1/") && Number(u.split("/").at(-2)) > lastBar + HOUR)).toEqual([]);
  expect(screen.getByRole("button", { name: /^自動（15秒）/ })).toBeInTheDocument();
  // The note: the last minute bar's time and how long ago, what the Service says of the taking in and the writing down, and the settings.
  const behind = await screen.findByText(/取引所の分足は .* までで、いまから3日前です。/);
  const box = behind.closest(".crypto-behind") as HTMLElement;
  await vi.waitFor(() => expect(box).toHaveTextContent("分足の定期の取り込みは OFF です。市場の取引履歴の記録は動いています。"));
  expect(box).toHaveTextContent("それより後は、この機械が書き留めた市場の取引履歴");
  expect(box).toHaveTextContent("取引所の足ではありません");
  expect(within(box).getByRole("link", { name: "分足の取り込みの設定" })).toHaveAttribute("href", "/setup#setup-crypto-follow");
  expect(within(box).getByRole("link", { name: "市場の取引履歴の記録の設定" })).toHaveAttribute("href", "/setup#setup-crypto-ticks");
  // The trades are listed, the newest one told on the closed fold.
  expect(await screen.findByText(/市場の最新の取引（この機械が受け取った 1 件）・.* 買い 15,000,000/, { selector: "summary" })).toBeInTheDocument();
  // 分足の最後の所を見る: the minute bars of the last of them are read and the seconds are left.
  fireEvent.click(within(box).getByRole("button", { name: "分足の最後の所を見る" }));
  await vi.waitFor(() => expect(asked.some(u => u.startsWith("/api/crypto/bars/BTC_JPY/m1/") && Number(u.split("/").at(-1)) <= lastBar + 2 * MINUTE + 3 * HOUR && Number(u.split("/").at(-1)) > lastBar - 3 * HOUR)).toBe(true), { timeout: 3000 });
  expect(screen.getByRole("button", { name: "分足の最後の所を見る" })).toHaveAttribute("aria-pressed", "true");
  // And back to the trades.
  fireEvent.click(screen.getByRole("button", { name: "市場の最新の取引から作る秒の足を見る" }));
  expect(screen.getByRole("button", { name: "市場の最新の取引から作る秒の足を見る" })).toHaveAttribute("aria-pressed", "true");
}, 15_000);

it("shows the last of the minute bars, and says there are no trades to make more from, when none are written down", async () => {
  const now = Date.now(), lastBar = now - 3 * DAY - 5 * MINUTE;
  const asked = serve(now, lastBar, { ticks: null, followOn: true });
  render(<CryptoView />);
  const behind = await screen.findByText(/取引所の分足は .* までで、いまから3日前です。/);
  const box = behind.closest(".crypto-behind") as HTMLElement;
  expect(box).toHaveTextContent("この機械に書き留めた市場の取引履歴は、ない（または、この端末からは読めない）ので、それより後の足は出せません。");
  expect(within(box).queryByRole("button", { name: "市場の最新の取引から作る秒の足を見る" })).toBeNull();
  await vi.waitFor(() => expect(box).toHaveTextContent("この銘柄は、分足の定期の取り込みの対象に入っていません。"));
  // The minute bars read end at the last one (nothing is asked of the time after it).
  await vi.waitFor(() => expect(asked.some(u => u.startsWith("/api/crypto/bars/BTC_JPY/m1/"))).toBe(true), { timeout: 3000 });
  expect(asked.filter(u => u.startsWith("/api/crypto/bars/BTC_JPY/m1/") && Number(u.split("/").at(-2)) > lastBar + HOUR)).toEqual([]);
});

it("says nothing of old bars when the last minute bar is recent", async () => {
  const now = Date.now();
  serve(now, now - 5 * MINUTE);
  render(<CryptoView />);
  expect(await screen.findByRole("heading", { name: "BTC/JPY" })).toBeInTheDocument();
  await new Promise(r => setTimeout(r, 300));
  expect(document.querySelector(".crypto-behind")).toBeNull();
});

it("looks again, slowly, while the trades are not written down, and brings them back once they are", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  let writing = false, n = 0;
  serve(Date.now(), Date.now(), { recent: () => { n++; return { pair: "BTC_JPY", writing, trades: writing ? [[1_000, "BUY", 15_000_000, 0.01]] : [], next: { day: "2026-12-27", at: 1 }, cut: false, elapsed_ms: 1 }; } });
  const { result } = renderHook(() => useRecentTrades("BTC_JPY", true));
  await vi.advanceTimersByTimeAsync(100);
  expect(n).toBe(1);
  await vi.advanceTimersByTimeAsync(5_000);
  expect(n).toBe(1);
  writing = true;
  await act(async () => { await vi.advanceTimersByTimeAsync(6_000); });
  expect(result.current.tape.length).toBeGreaterThan(0);
});

it("keeps asking every second while no new trade comes (the same place and no trade is the answer of a quiet time, not an end)", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  let n = 0;
  serve(Date.now(), Date.now(), { recent: () => { n++; return { pair: "BTC_JPY", writing: true, trades: [], next: { day: "2026-12-27", at: 5 }, cut: false, elapsed_ms: 1 }; } });
  renderHook(() => useRecentTrades("BTC_JPY", true));
  await vi.advanceTimersByTimeAsync(30_000);
  expect(n).toBeGreaterThanOrEqual(30);
});

it("draws the picked frame as read when it has no bars in the span, not the seconds seen before it (QV)", async () => {
  const now = Date.now(), lastBar = now - 3 * DAY - 5 * MINUTE;
  const asked = serve(now, lastBar);
  render(<CryptoView />);
  await vi.waitFor(() => expect(asked.some(u => u.startsWith("/api/crypto/ticks/bars/BTC_JPY/15/"))).toBe(true), { timeout: 3000 });
  await screen.findByRole("button", { name: /^自動（15秒）/ });
  await screen.findByRole("img", { name: /^15秒のローソク足 \d+本/ });
  fireEvent.click(within(screen.getByRole("group", { name: "足の長さ" })).getByRole("button", { name: "1分" }));
  await vi.waitFor(() => expect(asked.some(u => u.startsWith("/api/crypto/bars/BTC_JPY/m1/") && Number(u.split("/").at(-1)) > lastBar + HOUR)).toBe(true), { timeout: 3000 });
  await act(async () => { await new Promise(r => setTimeout(r, 500)); });
  // The bars of the 15秒 are not left on the chart under the picked 1分: no bars are told, as read.
  expect(screen.queryByRole("img", { name: /15秒のローソク足/ })).toBeNull();
}, 15_000);

it("lets go of the place when the writing stops, so that the trades come back at once when it starts again, and says so (旧番号 1992 QV)", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  let writing = true;
  const places: string[] = [];
  serve(Date.now(), Date.now(), { recent: place => {
    places.push(place);
    return { pair: "BTC_JPY", writing, trades: writing && place === "BTC_JPY" ? [[1_000, "BUY", 15_000_000, 0.01]] : [], next: { day: "2026-12-27", at: 7 }, cut: false, elapsed_ms: 1 };
  } });
  const { result } = renderHook(() => useRecentTrades("BTC_JPY", true));
  await act(async () => { await vi.advanceTimersByTimeAsync(100); });
  expect(result.current.writing).toBe(true);
  expect(result.current.tape.length).toBe(1);
  writing = false;
  await act(async () => { await vi.advanceTimersByTimeAsync(1_100); });
  expect(result.current.writing).toBe(false);
  expect(result.current.tape).toEqual([]);
  writing = true;
  await act(async () => { await vi.advanceTimersByTimeAsync(10_500); });
  // The first read after it is asked with no place, and its trades are shown without waiting for a new one.
  expect(places.at(-1)).toBe("BTC_JPY");
  expect(result.current.writing).toBe(true);
  expect(result.current.tape.length).toBe(1);
});

it("reads the state of the writing again as soon as the Service says it is not written down, so the note and the list agree (旧番号 1992 QV)", async () => {
  const now = Date.now(), lastBar = now - 3 * DAY - 5 * MINUTE;
  let writing = true;
  const o: Setup = { capturing: true, recent: () => ({ pair: "BTC_JPY", writing, trades: writing ? [[now - 1000, "BUY", 15_000_000, 0.01]] : [], next: { day: "2026-12-27", at: 10 }, cut: false, elapsed_ms: 1 }) };
  serve(now, lastBar, o);
  render(<CryptoView />);
  const behind = await screen.findByText(/取引所の分足は .* までで、いまから3日前です。/);
  const box = behind.closest(".crypto-behind") as HTMLElement;
  await vi.waitFor(() => expect(box).toHaveTextContent("市場の取引履歴の記録は動いています。"), { timeout: 3000 });
  o.capturing = false; writing = false;
  // Well before the note's own look again (READ_AGAIN_MS): it is read when the Service says the writing has stopped.
  await vi.waitFor(() => expect(box).toHaveTextContent("市場の取引履歴の記録は止まっています"), { timeout: 4000 });
}, 15_000);

it("tells the taking in from the symbols' own answer, and the writing from the trades' answer, where this machine's settings cannot be read (a LAN device, 旧番号 1992)", async () => {
  const now = Date.now(), lastBar = now - 3 * DAY - 5 * MINUTE;
  serve(now, lastBar, { symbolFollow: { on: false, provider: null, every: null, last: null }, captureRefused: true });
  render(<CryptoView />);
  const behind = await screen.findByText(/取引所の分足は .* までで、いまから3日前です。/);
  const box = behind.closest(".crypto-behind") as HTMLElement;
  await vi.waitFor(() => expect(box).toHaveTextContent("分足の定期の取り込みは OFF です。市場の取引履歴の記録は動いています。"), { timeout: 3000 });
});

it("shows the upper frames up to the last minute bar, with where it is, when the minute bars are old (旧番号 1992 QV)", async () => {
  const now = Date.now(), lastBar = now - 3 * DAY - 5 * MINUTE;
  localStorage.setItem("qrp.crypto-view.upper", "on");
  const asked = serve(now, lastBar);
  render(<CryptoView />);
  await vi.waitFor(() => expect(asked.some(u => /\/api\/crypto\/bars\/BTC_JPY\/(h1|h4|d1|m15|m30|h2|h3)\//.test(u))).toBe(true), { timeout: 3000 });
  const upper = asked.filter(u => /\/api\/crypto\/bars\/BTC_JPY\/(h1|h4|d1|m15|m30|h2|h3)\//.test(u));
  // None is asked for the time after the last minute bar (nothing is there): they end where the bars do.
  expect(upper.every(u => Number(u.split("/").at(-1)) <= lastBar + 2 * DAY)).toBe(true);
  expect((await screen.findAllByText(/^〜\d{4}-\d\d-\d\d \d\d:\d\d$/)).length).toBeGreaterThan(0);
});

it("picks a frame of minutes over the trades' time at the last of its bars, as through the 4時間, (旧番号 1992 QV)", async () => {
  const now = Date.now(), lastBar = now - 3 * DAY - 5 * MINUTE;
  serve(now, lastBar);
  render(<CryptoView />);
  await screen.findByRole("button", { name: /^自動（15秒）/ });
  const pick = () => fireEvent.click(within(screen.getByRole("group", { name: "足の長さ" })).getByRole("button", { name: "1分" }));
  pick();
  // The span is at the last of the minute bars (the note's 「分足の最後の所を見る」 is the one pressed), and the chart has the 1分 bars of it.
  await vi.waitFor(() => expect(screen.getByRole("button", { name: "分足の最後の所を見る" })).toHaveAttribute("aria-pressed", "true"), { timeout: 3000 });
  expect(await screen.findByRole("img", { name: /^1分のローソク足 \d+本/ })).toBeInTheDocument();
});

it("says an empty span once, in the chart, with the button to the last bars, after a frame and then a range are picked (旧番号 2001 QV)", async () => {
  const now = Date.now(), lastBar = now - 3 * DAY - 5 * MINUTE;
  serve(now, lastBar);
  const { container } = render(<CryptoView />);
  await screen.findByRole("button", { name: /^自動（15秒）/ });
  fireEvent.click(within(screen.getByRole("group", { name: "足の長さ" })).getByRole("button", { name: "1分" }));
  await vi.waitFor(() => expect(screen.getByRole("img", { name: /^1分のローソク足 \d+本/ })).toBeInTheDocument(), { timeout: 3000 });
  fireEvent.click(screen.getAllByRole("button", { name: "1日" })[0]);
  // In the chart: the words, where the last bar is, and the button; the line above it does not say it again.
  const inChart = await vi.waitFor(() => { const e = container.querySelector(".fx-view-empty"); expect(e).not.toBeNull(); return e as HTMLElement; }, { timeout: 3000 });
  expect(inChart).toHaveTextContent("この範囲に足がありません");
  expect(within(inChart).getByRole("button", { name: "分足の最後の所を見る" })).toBeInTheDocument();
  expect(screen.queryByText("この範囲に足はありません")).toBeNull();
});
