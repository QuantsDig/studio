import { render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { shortValue, VaryPicked } from "./FxVaryPicked";
import { varyRuns } from "./fxVaryLogic";

it("reads a scattered point's value to 4 significant figures, whole numbers as they are", () => {
  expect(shortValue(2.9194618292013486)).toBe("2.919");
  expect(shortValue(0.0015771252409379148)).toBe("0.001577");
  expect(shortValue(1.0063351817335735)).toBe("1.006");
  expect(shortValue(37)).toBe("37");
  expect(shortValue(1440)).toBe("1440");
  expect(shortValue(123456.789)).toBe("123500");
});

it("links the page of the picked run's trial only when it has one (none on the made-up pair, kept nowhere)", async () => {
  let page: string | undefined = undefined;
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const body = String(url).startsWith("/api/qql/run") ? { columns: [], rows: [], total_rows: 0, ...(page ? { run_page: page } : {}) }
      : { t: [], bid: [[], [], [], []], ask: [[], [], [], []], pair: "XTS_JPY", frame: "m5", total: 0, truncated: false };
    return new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } });
  }));
  const data = varyRuns({ columns: ["n", "trades", "sum_pips"], rows: [[5, 3, 1.5]] });
  const query = { kind: "fx_trial", asset: "synth.fx.xtsjpy.m1", frame: "m5", from: "2026-11-26", to: "2026-12-17", let: { fast: "ema(m.close, n)" } };
  const view = render(<VaryPicked data={data} query={query} pair="XTS_JPY" setPicked={() => undefined} />);
  expect(await screen.findByText(/1番目に試算した通り/, {}, { timeout: 2000 })).toBeInTheDocument();
  await new Promise(r => setTimeout(r, 400));
  expect(screen.queryByText("この値の試算のページを開く")).toBeNull();
  view.unmount();
  page = "/qql/r1";
  render(<VaryPicked data={data} query={query} pair="USD_JPY" setPicked={() => undefined} />);
  expect(await screen.findByRole("link", { name: "この値の試算のページを開く" }, { timeout: 2000 })).toHaveAttribute("href", "/qql/r1");
  vi.unstubAllGlobals();
});

it("says which period the numbers beside the chart are of and which the chart is of, when a period was kept back (旧番号 1853)", async () => {
  const trades = [["2026-11-27T09:05+09:00", "2026-11-27T12:00+09:00", "long", 10], ["2026-12-01T09:05+09:00", "2026-12-01T12:00+09:00", "short", -4],
    ["2026-12-17T09:05+09:00", "2026-12-17T12:00+09:00", "long", 7]];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const body = String(url).startsWith("/api/qql/run") ? { columns: ["entry_time", "exit_time", "side", "pips"], rows: trades, total_rows: trades.length }
      : { t: [], bid: [[], [], [], []], ask: [[], [], [], []], pair: "USD_JPY", frame: "h1", total: 0, truncated: false };
    return new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } });
  }));
  const data = varyRuns({ columns: ["n", "trades", "sum_pips"], rows: [[5, 2, 6]] });
  const query = { kind: "fx_trial", asset: "gmo.fx.usdjpy.m1", frame: "m5", from: "2026-11-26", to: "2026-12-26", let: { fast: "ema(m.close, n)" } };
  render(<VaryPicked data={data} query={query} pair="USD_JPY" held="2026-12-17T00:00+09:00" setPicked={() => undefined} />);
  expect(screen.getByText("探した期間（2026年11月26日〜2026年12月17日 の前まで）の数です。")).toBeInTheDocument();
  expect(await screen.findByText(/全期間（2026年11月26日〜2026年12月26日 の前まで）の売買と損益で、3回（建てた日が探した期間 2回・残した期間 1回）。図の右端の損益 \+13 も全期間です。/, {}, { timeout: 2000 })).toBeInTheDocument();
  vi.unstubAllGlobals();
});

it("adds no words about periods when nothing was kept back", async () => {
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const body = String(url).startsWith("/api/qql/run") ? { columns: ["entry_time", "exit_time", "side", "pips"], rows: [], total_rows: 0 }
      : { t: [], bid: [[], [], [], []], ask: [[], [], [], []], pair: "USD_JPY", frame: "h1", total: 0, truncated: false };
    return new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } });
  }));
  const data = varyRuns({ columns: ["n", "trades", "sum_pips"], rows: [[5, 2, 6]] });
  const query = { kind: "fx_trial", asset: "gmo.fx.usdjpy.m1", frame: "m5", from: "2026-11-26", to: "2026-12-26", let: { fast: "ema(m.close, n)" } };
  render(<VaryPicked data={data} query={query} pair="USD_JPY" setPicked={() => undefined} />);
  expect(await screen.findByText(/0回。/, {}, { timeout: 2000 })).toBeInTheDocument();
  expect(screen.queryByText(/探した期間/)).toBeNull();
  vi.unstubAllGlobals();
});

it("says where the bars held end when they end more than three days before the period, in the caption of the picked run (旧番号 1858)", async () => {
  let fxData: unknown = { pair: "USD_JPY", last_stored_bar: "2026-12-16T10:39:00Z", period_end: "2026-12-25T15:00:00Z" };
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const body = String(url).startsWith("/api/qql/run") ? { columns: ["entry_time", "exit_time", "side", "pips"], rows: [], total_rows: 0, fx_data: fxData }
      : { t: [], bid: [[], [], [], []], ask: [[], [], [], []], pair: "USD_JPY", frame: "h1", total: 0, truncated: false };
    return new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } });
  }));
  const data = varyRuns({ columns: ["n", "trades", "sum_pips"], rows: [[5, 2, 6]] });
  const query = { kind: "fx_trial", asset: "gmo.fx.usdjpy.m1", frame: "m5", from: "2026-11-26", to: "2026-12-26", let: { fast: "ema(m.close, n)" } };
  const first = render(<VaryPicked data={data} query={query} pair="USD_JPY" setPicked={() => undefined} />);
  expect(await screen.findByText(/保存されている足は 2026-12-16 19:39 までです（期間の終わりは 2026-12-26 00:00）。/, {}, { timeout: 2000 })).toBeInTheDocument();
  first.unmount();
  fxData = { pair: "USD_JPY", last_stored_bar: "2026-12-25T14:59:00Z", period_end: "2026-12-25T15:00:00Z" };
  render(<VaryPicked data={data} query={query} pair="USD_JPY" setPicked={() => undefined} />);
  expect(await screen.findByText(/0回。/, {}, { timeout: 2000 })).toBeInTheDocument();
  expect(screen.queryByText(/保存されている足/)).toBeNull();
  vi.unstubAllGlobals();
});
