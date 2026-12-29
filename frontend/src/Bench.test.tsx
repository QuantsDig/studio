import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import Bench, { readResults } from "./Bench";

const machine = { os: "linux", arch: "x86_64", cpu: "Test CPU", threads: 8 };
const report = (perSecond: number) => ({
  bench: "fx-sma-1", build: "b1", ...machine, years: 1, bars: 375_840, trades: 2_500, digest: "abcd", runs_ms: [70, 66, 68],
  best_ms: 66, bars_per_second: perSecond, floor_ms: 1, over_floor: 66, generate_ms: 150,
});
const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

beforeEach(() => { localStorage.clear(); });
afterEach(() => { vi.unstubAllGlobals(); vi.useRealTimers(); });

test("a run started on the page shows its steps, then its result, and is kept in the list beside the earlier ones", async () => {
  // An earlier 2-year run and a 1-year one: only runs of the chosen years are listed.
  localStorage.setItem("qrp.bench.results", JSON.stringify([{ ...report(9_000_000), years: 2, at: 1 }, { ...report(20_000_000), at: 0 }]));
  let looks = 0;
  const fetch = vi.fn(async (_: string, init?: RequestInit) => {
    if (init?.method === "POST") {
      expect(JSON.parse(String(init.body))).toEqual({ years: 2 });
      return json({ running: { years: 2, since: Date.now(), step: null }, last: null, error: null, ended: null, machine, max_years: 3 }, 202);
    }
    looks += 1;
    if (looks === 1) return json({ running: null, last: null, error: null, ended: null, machine, max_years: 3 });
    if (looks === 2) return json({ running: { years: 2, since: Date.now(), step: { step: "run", n: 1, of: 3, ms: 70 } }, last: null, error: null, ended: null, machine, max_years: 3 });
    return json({ running: null, last: { ...report(5_000_000), years: 2 }, error: null, ended: 2_000, machine, max_years: 3 });
  });
  vi.stubGlobal("fetch", fetch);
  render(<Bench />);
  expect(await screen.findByText(/Test CPU・論理 CPU 8/)).toBeInTheDocument();
  fireEvent.change(screen.getByLabelText("期間"), { target: { value: "2" } });
  fireEvent.click(screen.getByRole("button", { name: "測る" }));
  expect(await screen.findByText(/1回目 70 ms。2回目を測っています/)).toBeInTheDocument();
  const result = await screen.findByLabelText("最新の結果", {}, { timeout: 3000 });
  expect(within(result).getByText("500万")).toBeInTheDocument();
  // Listed fastest first, the new one marked, nothing judged.
  const rows = within(screen.getByRole("region", { name: "このブラウザの結果" })).getAllByRole("listitem");
  expect(rows.map(r => r.querySelector("strong")?.textContent)).toEqual(["900万 本/秒", "500万 本/秒"]);
  expect(rows[1]).toHaveTextContent("最新");
  expect(readResults().map(r => r.at)).toEqual([1, 0, 2_000]);
});

test("a run that ended while the page was closed is kept once, and the list can be cleared", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => json({ running: null, last: report(4_000_000), error: null, ended: 7, machine, max_years: 3 })));
  const { unmount } = render(<Bench />);
  fireEvent.change(await screen.findByLabelText("期間"), { target: { value: "1" } });
  await waitFor(() => expect(readResults()).toHaveLength(1));
  unmount();
  render(<Bench />);
  await screen.findByLabelText("最新の結果");
  fireEvent.change(screen.getByLabelText("期間"), { target: { value: "1" } });
  expect(readResults()).toHaveLength(1);
  await act(async () => { fireEvent.click(screen.getByRole("button", { name: "一覧を消す" })); });
  expect(readResults()).toEqual([]);
  expect(screen.getByText(/まだありません/)).toBeInTheDocument();
});

test("a refusal is told in words", async () => {
  vi.stubGlobal("fetch", vi.fn(async (_: string, init?: RequestInit) => init?.method === "POST"
    ? json({ error: { code: "LAN_LOCAL_ONLY", message: "自宅LANの端末からは測れません" } }, 403)
    : json({ running: null, last: null, error: null, ended: null, machine, max_years: 3 })));
  render(<Bench />);
  await screen.findByText(/Test CPU・論理 CPU 8/);
  fireEvent.click(screen.getByRole("button", { name: "測る" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("自宅LANの端末からは測れません");
});

test("the fastest run's time by step is folded under the one score, in words, adding up to the run", async () => {
  const steps = [{ name: "read", ms: 6.6 }, { name: "eval", ms: 33 }, { name: "trade", ms: 19.8 }, { name: "result", ms: 6.6 }];
  vi.stubGlobal("fetch", vi.fn(async () => json({ running: null, last: { ...report(4_000_000), steps }, error: null, ended: 7, machine, max_years: 3 })));
  render(<Bench />);
  fireEvent.change(await screen.findByLabelText("期間"), { target: { value: "1" } });
  const result = await screen.findByLabelText("最新の結果");
  // One number stays the score; the steps are opened.
  expect(within(result).getByText("最も速い回の内訳", { selector: "summary" })).toBeInTheDocument();
  const rows = within(result).getAllByRole("row").map(r => r.textContent);
  expect(rows).toEqual(["足を読む6.6 ms10%", "式の計算33 ms50%", "売買の追いかけ20 ms30%", "結果づくり6.6 ms10%"]);
});

test("a result of a build before the steps shows no breakdown", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => json({ running: null, last: report(4_000_000), error: null, ended: 7, machine, max_years: 3 })));
  render(<Bench />);
  fireEvent.change(await screen.findByLabelText("期間"), { target: { value: "1" } });
  await screen.findByLabelText("最新の結果");
  expect(screen.queryByText("最も速い回の内訳")).toBeNull();
});

test("one press measures every bench one after another, fx-sma-1 last, and lists each bench apart", async () => {
  // The user 2026-12-19: no choice of bench, all measured on one press, shown by bench (「全部送りましょう。表示は種目別で」).
  const tick = { bench: "fx-tick-1", build: "b1", ...machine, years: 3, bars: 1_127_520, digest: "t", median_ms: 2.5, steps: [{ name: "bar", ms: 1 }] };
  const multi = { ...report(900_000_000), bench: "fx-sma-mt-1", points: 64, trades: 160_000 };
  const single = { ...report(20_000_000), years: 3 };
  const of: Record<string, unknown> = { "fx-tick-1": tick, "fx-sma-mt-1": multi, "fx-sma-1": single };
  const base = { error: null, machine, max_years: 3, benches: ["fx-sma-1", "fx-sma-mt-1", "fx-tick-1"], sendable: ["fx-sma-1"],
    bench_years: { "fx-sma-1": { min: 3, max: 3, default: 3 }, "fx-sma-mt-1": { min: 1, max: 1, default: 1 }, "fx-tick-1": { min: 3, max: 3, default: 3 } } };
  const posts: unknown[] = [];
  let current: string | undefined, looked = 0, ended = 1_000;
  const fetch = vi.fn(async (url: string, init?: RequestInit) => {
    if (url !== "/api/bench") return json({ error: { code: "X", message: "x" } }, 404);
    if (init?.method === "POST") {
      const body = JSON.parse(String(init.body)) as { bench: string; years: number };
      posts.push(body);
      current = body.bench; looked = 0;
      return json({ ...base, running: { bench: body.bench, years: body.years, since: Date.now(), step: null }, last: null, ended: null }, 202);
    }
    if (!current) return json({ ...base, running: null, last: null, ended: null });
    looked += 1;
    if (looked === 1) return json({ ...base, running: { bench: current, years: 3, since: Date.now(), step: null }, last: null, ended: null });
    if (looked === 2) ended += 1_000;
    return json({ ...base, running: null, last: of[current], ended });
  });
  vi.stubGlobal("fetch", fetch);
  render(<Bench />);
  expect(await screen.findByText("期間 3年分")).toBeInTheDocument();
  expect(screen.queryByLabelText("種目")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "測る" }));
  await screen.findByLabelText("最新の結果", {}, { timeout: 6000 });
  expect(posts).toEqual([{ years: 3, bench: "fx-tick-1" }, { years: 1, bench: "fx-sma-mt-1" }, { years: 3, bench: "fx-sma-1" }]);
  const first = (name: string) => within(screen.getByRole("list", { name })).getAllByRole("listitem")[0].querySelector("strong")?.textContent;
  expect(first("1秒あたりの本数")).toBe("2,000万 本/秒");
  expect(first("多くの通りを同時に（マルチ）")).toBe("9.00億 本/秒");
  expect(first("ティックから合図まで")).toBe("2.5 ms");
  expect(screen.getByLabelText("多くの通りを同時に（マルチ）の最新の結果")).toHaveTextContent("64 通り");
  expect(screen.getByLabelText("ティックから合図までの最新の結果")).toHaveTextContent("2.5");
  expect(screen.getByRole("button", { name: "測る" })).toBeEnabled();
});

test("a build without the choice shows no bench to pick and sends only the years", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => json({ running: null, last: null, error: null, ended: null, machine, max_years: 3 })));
  render(<Bench />);
  await screen.findByLabelText("期間");
  expect(screen.queryByLabelText("種目")).toBeNull();
});

test("a fixed period has no choice, sends it, and keeps runs of other periods off the list", async () => {
  // Kept from an earlier build: a 1-year run, a multi run and a 3-year one. The 3-year single run is listed, the multi run under its own bench.
  localStorage.setItem("qrp.bench.results", JSON.stringify([
    { ...report(20_000_000), at: 0 },
    { ...report(900_000_000), bench: "fx-sma-mt-1", points: 64, at: 1 },
    { ...report(7_000_000), years: 3, at: 2 },
  ]));
  const base = { error: null, machine, max_years: 3, benches: ["fx-sma-1"], bench_years: { "fx-sma-1": { min: 3, max: 3, default: 3 } } };
  const fetch = vi.fn(async (_: string, init?: RequestInit) => {
    if (init?.method === "POST") {
      expect(JSON.parse(String(init.body))).toEqual({ years: 3, bench: "fx-sma-1" });
      return json({ ...base, running: { bench: "fx-sma-1", years: 3, since: Date.now(), step: null }, last: null, ended: null }, 202);
    }
    return json({ ...base, running: null, last: null, ended: null });
  });
  vi.stubGlobal("fetch", fetch);
  render(<Bench />);
  expect(await screen.findByText("期間 3年分")).toBeInTheDocument();
  expect(screen.queryByLabelText("期間")).toBeNull();
  expect(screen.queryByLabelText("種目")).toBeNull();
  const list = screen.getByRole("region", { name: "このブラウザの結果" });
  expect(within(within(list).getByRole("list", { name: "1秒あたりの本数" })).getAllByRole("listitem")).toHaveLength(1);
  expect(within(within(list).getByRole("list", { name: "多くの通りを同時に（マルチ）" })).getAllByRole("listitem")).toHaveLength(1);
  expect(within(list).getByText(/ほかの期間や種目で測った回が 1 件あります/)).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "測る" }));
  await waitFor(() => expect(fetch).toHaveBeenCalledWith("/api/bench", expect.objectContaining({ method: "POST" })));
});

test("a build named by its commit hash is shown in its first 8 characters (旧番号 1419)", async () => {
  const build = "48a449fae005483dba9ff31e59443a3cd99abdc6";
  vi.stubGlobal("fetch", vi.fn(async () => json({ running: null, last: { ...report(4_000_000), build }, error: null, ended: 7, machine, max_years: 3 })));
  render(<Bench />);
  fireEvent.change(await screen.findByLabelText("期間"), { target: { value: "1" } });
  const result = await screen.findByLabelText("最新の結果");
  expect(result).toHaveTextContent("版 48a449fa・");
  expect(result).not.toHaveTextContent(build);
});


test("the power a run began on is told beside it, and the power now beside the machine (2026-12-20)", async () => {
  const power = { source: "battery", low_power: true };
  localStorage.setItem("qrp.bench.results", JSON.stringify([{ ...report(20_000_000), at: 0, power: { source: "ac", low_power: false } }]));
  vi.stubGlobal("fetch", vi.fn(async () => json({ running: null, last: { ...report(4_000_000), power }, error: null, ended: 7, machine: { ...machine, power: { source: "ac", low_power: null } }, max_years: 3 })));
  render(<Bench />);
  const latest = await screen.findByLabelText("最新の結果");
  expect(within(latest).getByText("電池で動いている状態・低電力モード オン")).toBeInTheDocument();
  expect(screen.getByText(/今は電源につないだ状態・低電力モードは取れませんでした/)).toBeInTheDocument();
  fireEvent.change(screen.getByLabelText("期間"), { target: { value: "1" } });
  const rows = within(screen.getByRole("list", { name: "1秒あたりの本数" })).getAllByRole("listitem");
  expect(rows.map(r => r.textContent)).toEqual([expect.stringContaining("電源につないだ状態・低電力モード オフ"), expect.stringContaining("電池で動いている状態・低電力モード オン")]);
});

test("a run from a build before the power was told shows none", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => json({ running: null, last: report(4_000_000), error: null, ended: 7, machine, max_years: 3 })));
  render(<Bench />);
  const latest = await screen.findByLabelText("最新の結果");
  expect(within(latest).queryByText("電源")).toBeNull();
  expect(screen.queryByText(/今は/)).toBeNull();
});
