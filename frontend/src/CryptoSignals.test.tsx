import { fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import CryptoSignals from "./CryptoSignals";

afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); });

const json = (value: unknown, status = 200) => new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });
const T = Date.UTC(2026, 11, 17, 0, 0);
const strategies = { strategies: [
  { strategy_id: "s52", versions: [{ strategy_id: "s52", version: 1, name: "形の売買", description: "", saved_at: "t", market: "fx", fx: { asset: null, frame: "h1" }, script: "market(fx, frame = h1)" }] },
  { strategy_id: "s50", versions: [{ strategy_id: "s50", version: 1, name: "ドル円だけ", description: "", saved_at: "t", market: "fx", fx: { asset: "gmo.fx.usdjpy.m1", frame: "m15" }, script: "market(fx, asset = gmo.fx.usdjpy.m1, frame = m15)" }] },
] };
const row = (signal: boolean, calls: unknown[] = []) => ({ strategy: { id: "s52", version: 1 }, signal, since: signal ? T : null, changed: T, spread_bps: 10, carry_bps_per_day: 4,
  checked: signal ? T + 60_000 : null, last_bar: signal ? T : null, error: null, calls, total_calls: calls.length });

function serve(first: unknown[], refuse?: { status: number; code: string; message: string }) {
  const puts: unknown[] = [];
  let bindings = first;
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const u = String(url);
    if (u === "/api/strategies") return json(strategies);
    if (u === "/api/crypto/watch") return json({ pairs: { BTC_JPY: { bindings } } });
    if (u.startsWith("/api/crypto/watch/BTC_JPY/") && init?.method === "PUT") {
      const body = JSON.parse(String(init.body));
      puts.push(body);
      if (refuse) return json({ error: refuse }, refuse.status);
      bindings = body.version === null ? [] : [{ ...row(body.signal), spread_bps: body.spread_bps, carry_bps_per_day: body.carry_bps_per_day }];
      return json({ pairs: { BTC_JPY: { bindings } } });
    }
    return json({ error: { code: "NOT_FOUND", message: "no such API" } }, 404);
  }));
  return puts;
}

it("binds a Strategy of no pair with the spread and carry typed, and turns its signals on; nothing is ordered", async () => {
  const puts = serve([]);
  render(<CryptoSignals symbol="BTC_JPY" />);
  const select = await screen.findByRole("combobox", { name: "Strategy" });
  // Only the Strategy that decides no pair is offered.
  await vi.waitFor(() => expect(within(select).getAllByRole("option").map(o => o.textContent)).toEqual(["選ぶ", "形の売買（s52 版1）"]));
  const bind = screen.getByRole("button", { name: "この銘柄に結び付ける" });
  fireEvent.change(select, { target: { value: "s52" } });
  // Both assumed values are needed: no value is put in for the person.
  fireEvent.change(screen.getByRole("textbox", { name: "スプレッド（bps、仮定）" }), { target: { value: "10" } });
  expect(bind).toBeDisabled();
  fireEvent.change(screen.getByRole("textbox", { name: "持ち越しの費用（bps/日、仮定）" }), { target: { value: "4" } });
  fireEvent.click(bind);
  const on = await screen.findByRole("button", { name: "形の売買 のシグナル" });
  expect(screen.getByRole("table", { name: "この銘柄に結び付けているStrategy" })).toHaveTextContent("スプレッド 10 bps・持ち越し 4 bps/日");
  fireEvent.click(on);
  await vi.waitFor(() => expect(screen.getByRole("button", { name: "形の売買 のシグナル" })).toHaveAttribute("aria-pressed", "true"));
  expect(puts).toEqual([
    { human_confirmed: true, version: 1, signal: false, spread_bps: 10, carry_bps_per_day: 4 },
    { human_confirmed: true, version: 1, signal: true, spread_bps: 10, carry_bps_per_day: 4 },
  ]);
  expect(screen.getByText(/注文は出しません。足を取り込んだ時と、オンにした時に判断します。/)).toBeInTheDocument();
  expect(screen.queryByText(/自動|数量|口座/)).toBeNull();
});

it("lists the calls written down with the price the spread was assumed in, and says the Service's refusal", async () => {
  const calls = [{ strategy: { id: "s52", version: 1 }, entry: true, side: "long", decided: T + 3_600_000, filled: T + 3_660_000, price: 15_001_500, reason: null, recorded: T + 3_600_500 }];
  serve([row(true, calls)], { status: 400, code: "CRYPTO_WATCH_FULL", message: "1つの銘柄に結び付けられるのは4本までです" });
  const reported = vi.fn();
  render(<CryptoSignals symbol="BTC_JPY" onCalls={reported} />);
  const fold = await screen.findByText(/形の売買 の記録した合図/);
  // The calls go to the chart too (laid on it as the currency chart's).
  // (told from an effect, after the rows are drawn: awaited, or a busy machine finds the empty list still the last)
  await vi.waitFor(() => expect(reported).toHaveBeenLastCalledWith(calls));
  expect(fold.closest("details")).toHaveTextContent("買いで建て（版1・約定 ");
  expect(fold.closest("details")).toHaveTextContent("仮定のスプレッド込みの値 15,001,500");
  fireEvent.click(screen.getByRole("button", { name: "形の売買 を外す" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("1つの銘柄に結び付けられるのは4本までです");
});

it("is not shown where the signals cannot be read (a LAN peer)", async () => {
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => String(url) === "/api/strategies" ? json(strategies)
    : json({ error: { code: "LAN_LOCAL_ONLY", message: "自宅LANの端末からはできません" } }, 403)));
  const { container } = render(<CryptoSignals symbol="BTC_JPY" />);
  await vi.waitFor(() => expect(container).toBeEmptyDOMElement());
});

it("says that every Strategy of no pair is bound once they all are, not that there is none to bind", async () => {
  serve([row(false)]);
  render(<CryptoSignals symbol="BTC_JPY" />);
  expect(await screen.findByText("ペアを決めない Strategy は、全部この銘柄に結び付けています。")).toBeTruthy();
  expect(screen.queryByText(/結び付けられる Strategy がありません/)).toBeNull();
});
