import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { DataCheckNote, PlanRanges, dataCheckLine, lastDayLine, summarize } from "./DataCheck";
import type { DataCheck } from "./api";

afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

const plans = (covers: boolean[]) => ["Free", "Light", "Standard", "Premium"].map((plan, i) => ({
  plan, provided: true, reaches: { from: "2024-08-01", to: "2026-08-24" }, covers_period: covers[i],
}));
const check = (over: Partial<DataCheck> = {}): DataCheck => ({
  period: { from: "2021-01-04", to: "2026-10-30" }, today: "2026-11-19",
  needs: [
    { source: "equities/bars/daily", provider: "J-Quants", relation: "equity_bar", reads: ["close"], lake: { rows: 900, from: "2021-01-04", to: "2026-10-30" }, gaps: [], plans: plans([false, true, true, true]) },
    { source: "fins/summary", provider: "J-Quants", relation: "fins", reads: ["f_op"], lake: { rows: 50, from: "2024-08-01", to: "2026-08-24" },
      gaps: [{ kind: "before_first_row", from: "2021-01-04", to: "2024-07-31" }, { kind: "after_last_row", from: "2026-08-25", to: "2026-10-30" }], plans: plans([false, true, true, true]) },
    { source: "boj/FM08/FXERD04", provider: "日本銀行", relation: "fx_usdjpy", reads: [], lake: { rows: 0, from: null, to: null }, gaps: [{ kind: "no_rows", from: "2021-01-04", to: "2026-10-30" }], plans: null },
  ],
  plan_table: { source: "https://jpx-jquants.com/ja/spec/data-spec", checked_on: "2026-11-19", of: "" },
  unchecked_roles: 0,
  ...over,
});

it("tells the days the Lake lacks and the plans that reach the whole period, and no verdict", () => {
  const line = dataCheckLine(check())!;
  expect(line).toBe("期間 2021-01-04〜2026-10-30 のうち、Lakeにない日: 財務情報（決算短信） 2021-01-04〜2024-07-31（最初の行より前）ほか2件。この期間を取れるプラン: Light・Standard・Premium");
  expect(line).not.toMatch(/足りません|不足|問題|おすすめ/);
  expect(summarize(check()).covering).toEqual(["Light", "Standard", "Premium"]);
});

it("says nothing in the line when the Lake lacks no day, and says 'なし' when no plan reaches the period", () => {
  const whole = check({ needs: check().needs.map(n => ({ ...n, gaps: [] })) });
  expect(dataCheckLine(whole)).toBeUndefined();
  const none = check({ needs: check().needs.map(n => ({ ...n, plans: n.plans && plans([false, false, false, false]) })) });
  expect(dataCheckLine(none)).toMatch(/この期間を取れるプラン: なし$/);
});

it("asks for the period on the screen, shows the line, and folds the sources, the Lake and the plans", async () => {
  const bodies: Record<string, unknown>[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    expect(String(url)).toBe("/api/strategies/data-check");
    bodies.push(JSON.parse(init!.body as string));
    return new Response(JSON.stringify(check()), { status: 200, headers: { "content-type": "application/json" } });
  }));
  render(<DataCheckNote source={{ definition: { script: "x" } as never }} parameters={{}} from="2021-01-04" to="2026-10-30" />);
  const group = await screen.findByRole("group", { name: "読むデータ" });
  expect(bodies).toEqual([{ definition: { script: "x" }, parameters: {}, from: "2021-01-04", to: "2026-10-30" }]);
  expect(within(group).getByRole("note")).toHaveTextContent(/Lakeにない日: 財務情報（決算短信）/);
  const table = within(group).getByRole("table");
  const row = within(table).getByText("財務情報（決算短信）").closest("tr")!;
  expect(row).toHaveTextContent("f_op");
  expect(row).toHaveTextContent("50行・2024-08-01〜2026-08-24");
  expect(row).toHaveTextContent("期間を取れない");
  expect(row.querySelectorAll("td")[4]).toHaveAttribute("title", "今日（2026-11-19）に取れる日: 2024-08-01〜2026-08-24");
  // The Bank of Japan's source has no plan.
  expect(within(table).getByText("ドル円（日本銀行）").closest("tr")!).toHaveTextContent("—");
});

it("says nothing when the answer cannot be had", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ code: "NOT_FOUND", message: "no" }), { status: 404, headers: { "content-type": "application/json" } })));
  render(<DataCheckNote source={{ definition: { script: "x" } as never }} parameters={{}} from="2021-01-04" to="2026-10-30" />);
  // While asked, the answer's place is kept; once it cannot be had, nothing is said.
  expect(screen.getByRole("status", { name: "読むデータ" })).toHaveTextContent("データの最後の日を読んでいます…");
  await new Promise(r => setTimeout(r, 450));
  expect(screen.queryByRole("group", { name: "読むデータ" })).toBeNull();
  expect(screen.queryByRole("status", { name: "読むデータ" })).toBeNull();
});

it("shows each plan's days and the Lake's days beside the plan choice, from a check that reads nothing of a Strategy", async () => {
  const bodies: Record<string, unknown>[] = [];
  vi.stubGlobal("fetch", vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    bodies.push(JSON.parse(init!.body as string));
    return new Response(JSON.stringify(check()), { status: 200, headers: { "content-type": "application/json" } });
  }));
  render(<PlanRanges />);
  const note = await screen.findByRole("note");
  expect(note).toHaveTextContent("契約プランが今日（2026-11-19）取れる日: Free 2024-08-01〜2026-08-24・Light 2024-08-01〜2026-08-24");
  expect(note).toHaveTextContent("いまのLakeの日足は 2021-01-04〜2026-10-30。");
  expect(bodies[0].from).toBeUndefined();
});

it("asks without a last day when only the start is known (an operation runs to the latest day)", async () => {
  const bodies: Record<string, unknown>[] = [];
  vi.stubGlobal("fetch", vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    bodies.push(JSON.parse(init!.body as string));
    return new Response(JSON.stringify(check({ needs: check().needs.map(n => ({ ...n, gaps: [] })) })), { status: 200, headers: { "content-type": "application/json" } });
  }));
  render(<DataCheckNote source={{ strategy_id: "s1", version: 2 }} parameters={{}} from="2026-10-30" />);
  await screen.findByRole("group", { name: "読むデータ" });
  expect(bodies).toEqual([{ strategy_id: "s1", version: 2, parameters: {}, from: "2026-10-30" }]);
  expect(screen.queryByRole("note")).toBeNull();
});

it("tells the last day of the data and its distance from today, as a fact", () => {
  expect(lastDayLine(check({ data_last_day: "2026-08-24", days_before_today: 87 }))).toBe("データの最後の日 2026-08-24（今日の87日前）");
  expect(lastDayLine(check({ data_last_day: "2026-11-19", days_before_today: 0 }))).toBe("データの最後の日 2026-11-19（今日）");
  expect(lastDayLine(check())).toBeUndefined();
});

it("shows the last day above the Lake's gaps, and without a gap line when the Lake lacks nothing", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify(check({ data_last_day: "2026-08-24", days_before_today: 87, needs: check().needs.map(n => ({ ...n, gaps: [] })) })), { status: 200, headers: { "content-type": "application/json" } })));
  render(<DataCheckNote source={{ definition: { script: "x" } as never }} parameters={{}} from="2021-01-04" to="2026-10-30" />);
  const group = await screen.findByRole("group", { name: "読むデータ" });
  expect(group).toHaveTextContent("データの最後の日 2026-08-24（今日の87日前）");
  expect(within(group).queryByRole("note")).toBeNull();
});

it("asks nothing while the definition's next answer is awaited (the note shown stays), and asks once with the new body when it is in", async () => {
  const bodies: Record<string, unknown>[] = [];
  vi.stubGlobal("fetch", vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    bodies.push(JSON.parse(init!.body as string));
    return new Response(JSON.stringify(check()), { status: 200, headers: { "content-type": "application/json" } });
  }));
  const old = { definition: { script: "old" } as never }, next = { definition: { script: "new" } as never };
  const { rerender } = render(<DataCheckNote source={old} parameters={{ w: 5 }} from="2021-01-04" to="2026-10-30" />);
  await screen.findByRole("group", { name: "読むデータ" });
  expect(bodies).toHaveLength(1);
  // The answer is awaited (the last source stays, a parameter is typed on it): no question, and the note is still there.
  rerender(<DataCheckNote source={old} parameters={{ w: 7 }} from="2021-01-04" to="2026-10-30" hold />);
  await new Promise(r => setTimeout(r, 450));
  expect(bodies).toHaveLength(1);
  expect(screen.getByRole("group", { name: "読むデータ" })).toBeInTheDocument();
  // The answer is in: one question, with the new body and the number typed.
  rerender(<DataCheckNote source={next} parameters={{ w: 7 }} from="2021-01-04" to="2026-10-30" hold={false} />);
  await vi.waitFor(() => expect(bodies).toHaveLength(2));
  expect(bodies[1]).toEqual({ definition: { script: "new" }, parameters: { w: 7 }, from: "2021-01-04", to: "2026-10-30" });
});

it("asks nothing and says nothing in the public demo (it answers 403 to the question)", async () => {
  const { setPublicDemo } = await import("./publicDemo");
  setPublicDemo(true);
  try {
    const asked = vi.fn(async () => new Response(JSON.stringify(check()), { status: 200, headers: { "content-type": "application/json" } }));
    vi.stubGlobal("fetch", asked);
    const { container } = render(<DataCheckNote source={{ definition: { script: "x" } as never }} parameters={{}} from="2021-01-04" to="2026-10-30" />);
    await new Promise(r => setTimeout(r, 450));
    expect(asked).not.toHaveBeenCalled();
    expect(container.textContent).toBe("");
  } finally { setPublicDemo(false); }
});
