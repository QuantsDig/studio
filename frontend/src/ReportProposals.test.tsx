import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { ReportProposals } from "./ReportProposals";

afterEach(() => vi.unstubAllGlobals());

const json = (value: unknown, status = 200) => new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });
const account = { account_id: "a1", version: 2, name: "IBKRペーパー", provider: "ibkr", account: "DU1", currency: "JPY", env: "PAPER", stage: 3, budget: "1900000", consent_at: "t", saved_at: "t" };
const buy = (choice: string, days = 0) => ({
  instrument_id: "JP_7203", side: "BUY", quantity: choice === "SEND" ? 200 : 0, choice, held_over_days: days,
  orders: [
    { operation_id: "o20", client_id: "q.o20.2026-11-24.JP_7203.B", quantity: 100, computed_quantity: 100, reference_price: 3000, rank: 1, note: "AS_COMPUTED", state: choice === "SEND" ? "PROPOSED" : "SKIPPED", reason: choice === "HOLD_OVER" ? "HELD_OVER" : null },
    { operation_id: "o21", client_id: "q.o21.2026-11-24.JP_7203.B", quantity: 100, computed_quantity: 100, reference_price: 3000, rank: 3, note: "AS_COMPUTED", state: choice === "SEND" ? "PROPOSED" : "SKIPPED", reason: choice === "HOLD_OVER" ? "HELD_OVER" : null },
  ],
});
const sell = { instrument_id: "JP_6758", side: "SELL", quantity: 100, choice: null, held_over_days: 0,
  orders: [{ operation_id: "o20", client_id: "q.o20.2026-11-24.JP_6758.S", quantity: 100, computed_quantity: 100, reference_price: 3300, rank: null, note: "AS_COMPUTED", state: "PROPOSED", reason: null }] };
const proposals = (b: unknown) => ({ account_id: "a1", decision_day: "2026-11-24",
  operations: [{ operation_id: "o20", strategy_id: "s29", name: "s29 10万", decision_day: "2026-11-24", current: true }, { operation_id: "o21", strategy_id: "s29", name: "s29 30万", decision_day: "2026-11-21", current: false }],
  instruments: [sell, b] });

it("bundles the account's proposals by instrument, holds a buy over for every operation and takes it back, and offers nothing on a sale", async () => {
  const posts: unknown[] = [];
  let now = proposals(buy("SEND", 1));
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const u = String(url);
    if (u === "/api/accounts") return json({ accounts: [account, { ...account, account_id: "a2", stage: 1 }] });
    if (u === "/api/accounts/a1/proposals") return json(now);
    if (u === "/api/accounts/a1/proposals/choice") {
      const body = JSON.parse(init!.body as string);
      posts.push(body);
      now = proposals(buy(body.choice, 1));
      return json(now);
    }
    return json({ error: { code: "NOT_FOUND", message: "x" } }, 404);
  }));
  render(<ReportProposals names={new Map([["JP_7203", "トヨタ"]])} />);
  const section = await screen.findByRole("region", { name: /IBKRペーパー（a\d+・ペーパー）の注文案/ });
  await within(section).findByText("s29 10万 1位・s29 30万 3位");
  expect(within(section).getByText(/夜の計算がまだの運用があります（s29 30万）/)).toBeInTheDocument();
  expect(within(section).getByText("売りは選べません")).toBeInTheDocument();
  expect(within(section).getByText("何もしない＝買う")).toBeInTheDocument();
  // No operation's past changed: no word of it.
  expect(within(section).queryByText(/過去の計算が変わりました/)).toBeNull();
  expect(within(section).getByText("（前の日まで1日保留）")).toBeInTheDocument();
  fireEvent.click(within(section).getByRole("button", { name: "保留" }));
  await within(section).findByText("保留（明日も候補）");
  expect(posts[0]).toEqual({ decision_day: "2026-11-24", instrument_id: "JP_7203", choice: "HOLD_OVER", human_confirmed: true });
  expect(within(section).getByText("（保留2日目）")).toBeInTheDocument();
  expect(within(section).getByRole("button", { name: "保留" })).toHaveAttribute("aria-pressed", "true");
  expect(within(section).getByText("7203を保留にしました。")).toBeInTheDocument();
  // Pressing it again goes back to buying.
  fireEvent.click(within(section).getByRole("button", { name: "保留" }));
  await waitFor(() => expect(posts[1]).toMatchObject({ choice: "SEND" }));
  await within(section).findByText("何もしない＝買う");
  // Only the account at stage 3 or more is shown.
  expect(screen.getAllByRole("region")).toHaveLength(1);
});

it("sends the orders still to go at a second press and says what the provider answered, order by order", async () => {
  const sent: unknown[] = [];
  let now: ReturnType<typeof proposals> = proposals(buy("SEND"));
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const u = String(url);
    if (u === "/api/accounts") return json({ accounts: [account] });
    if (u === "/api/accounts/a1/proposals") return json(now);
    if (u === "/api/accounts/a1/proposals/send") {
      sent.push(JSON.parse(init!.body as string));
      const b = buy("SEND");
      b.choice = null as unknown as string;
      b.orders[0] = { ...b.orders[0], state: "SENT", reason: "Submitted" };
      b.orders[1] = { ...b.orders[1], state: "SKIPPED", reason: "ACCOUNT_POWER_SHORT" };
      now = { ...proposals(b), instruments: [{ ...sell, orders: [{ ...sell.orders[0], state: "SENT", reason: "Submitted" }] }, b] };
      return json({ account_id: "a1", decision_day: "2026-11-24", orders: [
        { operation_id: "o20", client_id: "s", instrument_id: "JP_6758", side: "SELL", quantity: 100, state: "SENT", reason: "Submitted" },
        { operation_id: "o20", client_id: "b1", instrument_id: "JP_7203", side: "BUY", quantity: 100, state: "SENT", reason: "Submitted" },
        { operation_id: "o21", client_id: "b2", instrument_id: "JP_7203", side: "BUY", quantity: 100, state: "SKIPPED", reason: "ACCOUNT_POWER_SHORT" },
      ] });
    }
    return json({ error: { code: "NOT_FOUND", message: "x" } }, 404);
  }));
  render(<ReportProposals names={new Map()} />);
  const section = await screen.findByRole("region", { name: /IBKRペーパー（a\d+・ペーパー）の注文案/ });
  fireEvent.click(await within(section).findByRole("button", { name: "寄付きの成行で送る（3件）" }));
  // Nothing goes out at the first press.
  expect(sent).toHaveLength(0);
  expect(within(section).getByRole("group", { name: "送る確認" })).toHaveTextContent("IBKRペーパーへ、3件（売り1・買い2）を寄付きの成行で送ります。");
  fireEvent.click(within(section).getByRole("button", { name: "送る" }));
  await within(section).findByText("送信済み2・断られた0・確かめ中0・出さなかった1。");
  expect(sent).toEqual([{ human_confirmed: true }]);
  expect(within(section).getByText("7203 買い 100株: 出さなかった（口座の買付余力が足りない）")).toBeInTheDocument();
  // The table, read again, shows each order's state; nothing is left to send.
  await within(section).findByText("送信済み・出さなかった（口座の買付余力が足りない）");
  expect(within(section).queryByRole("button", { name: /寄付きの成行で送る/ })).toBeNull();
});

it("says a SELL over the account's holding was left out whole, and SELLs the account's holdings did not let go are not called busy", async () => {
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const u = String(url);
    if (u === "/api/accounts") return json({ accounts: [account] });
    if (u === "/api/accounts/a1/proposals") return json(proposals(buy("SEND")));
    if (u === "/api/accounts/a1/proposals/send") return json({ account_id: "a1", decision_day: "2026-11-24", orders: [
      { operation_id: "o20", client_id: "s1", instrument_id: "JP_6758", side: "SELL", quantity: 200, state: "SKIPPED", reason: "SELL_OVER_HOLDING" },
      { operation_id: "o20", client_id: "s2", instrument_id: "JP_6501", side: "SELL", quantity: 100, state: "PROPOSED", reason: "POSITIONS_UNREADABLE" },
      { operation_id: "o20", client_id: "s3", instrument_id: "JP_6502", side: "SELL", quantity: 100, state: "PROPOSED", reason: "POSITIONS_NOT_SEEN" },
      { operation_id: "o21", client_id: "b2", instrument_id: "JP_7203", side: "BUY", quantity: 100, state: "PROPOSED", reason: null },
      { operation_id: "o21", client_id: "b3", instrument_id: "JP_7204", side: "BUY", quantity: 100, state: "SENT", reason: "PENDING" },
    ] });
    return json({ error: { code: "NOT_FOUND", message: "x" } }, 404);
  }));
  render(<ReportProposals names={new Map()} />);
  const section = await screen.findByRole("region", { name: /IBKRペーパー（a\d+・ペーパー）の注文案/ });
  fireEvent.click(await within(section).findByRole("button", { name: /寄付きの成行で送る/ }));
  fireEvent.click(within(section).getByRole("button", { name: "送る" }));
  await within(section).findByText(/送信済み1・断られた0・確かめ中0・出さなかった1・混んでいて出せなかった1（もう一度押すと出します）・口座の保有が確かめられず出せなかった売り2。/);
  expect(within(section).getByRole("alert")).toHaveTextContent("売りは出していません。買いは出ています。口座の保有が確かめられた時だけ売りを出します。寄付きの締め切り（日本時間8:59）までにもう一度押して売りが出なければ、その日の売りは出せません。");
  expect(within(section).getByText("6758 売り 200株: 出さなかった（口座の保有を超える売り。株数は変えず出さない）")).toBeInTheDocument();
  expect(within(section).getByText("6501 売り 100株: 出せなかった（口座の保有を読めなかった）")).toBeInTheDocument();
  expect(within(section).getByText("6502 売り 100株: 出せなかった（口座の保有にこの銘柄が見えない）")).toBeInTheDocument();
  expect(within(section).getByText("7203 買い 100株: 混んでいて出せなかった")).toBeInTheDocument();
});

it("says why nothing was sent when the Service refuses the time", async () => {
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const u = String(url);
    if (u === "/api/accounts") return json({ accounts: [account, { ...account, account_id: "a3", name: "実口座", env: "LIVE" }] });
    if (u === "/api/accounts/a1/proposals" || u === "/api/accounts/a3/proposals") return json(proposals(buy("SEND")));
    if (u === "/api/accounts/a1/proposals/send") return json({ error: { code: "SEND_WINDOW_CLOSED", message: "寄付きの成行を出せるのは、日本時間の8:00から締め切りの前までです", details: { from: "08:00", before: "08:59" } } }, 409);
    return json({ error: { code: "NOT_FOUND", message: "x" } }, 404);
  }));
  render(<ReportProposals names={new Map()} />);
  const section = await screen.findByRole("region", { name: /IBKRペーパー（a\d+・ペーパー）の注文案/ });
  fireEvent.click(await within(section).findByRole("button", { name: /寄付きの成行で送る/ }));
  fireEvent.click(within(section).getByRole("button", { name: "送る" }));
  expect(await within(section).findByRole("alert")).toHaveTextContent("送れませんでした: 寄付きの成行を出せるのは、日本時間の8:00から締め切りの前までです");
  // An account that is not a paper one has no button.
  const real = await screen.findByRole("region", { name: /実口座（a\d+.*）の注文案/ });
  expect(within(real).queryByRole("button", { name: /寄付きの成行で送る/ })).toBeNull();
});

it("takes in the fills of the sent orders at a press and lists only the instruments the ledger and the account hold differently", async () => {
  const sentBuy = buy("SEND");
  sentBuy.choice = null as unknown as string;
  sentBuy.orders[0] = { ...sentBuy.orders[0], state: "SENT", reason: "Submitted" };
  sentBuy.orders[1] = { ...sentBuy.orders[1], state: "UNKNOWN", reason: null };
  let now = { ...proposals(sentBuy), instruments: [sentBuy] };
  const asked: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const u = String(url);
    if (u === "/api/accounts") return json({ accounts: [account] });
    if (u === "/api/accounts/a1/proposals") return json(now);
    if (u === "/api/accounts/a1/proposals/settle") {
      asked.push(`${init!.method} ${u}`);
      const b = { ...sentBuy, orders: [{ ...sentBuy.orders[0], state: "FILLED", reason: null }, { ...sentBuy.orders[1], state: "UNFILLED", reason: "NOT_AT_PROVIDER" }] };
      now = { ...proposals(b), instruments: [b] };
      return json({ account_id: "a1", orders: [
        { operation_id: "o20", client_id: "b1", instrument_id: "JP_7203", side: "BUY", quantity: 100, state: "FILLED", reason: null, filled: { quantity: 100, price: "3012.5", fee: "80" } },
        { operation_id: "o21", client_id: "b2", instrument_id: "JP_7203", side: "BUY", quantity: 100, state: "UNFILLED", reason: "NOT_AT_PROVIDER" },
      ], holdings: { as_of: "2026-11-25T06:40:00Z", unreadable_positions: 0, differences: [{ instrument_id: "JP_9999", ledger: 0, account: 300 }, { instrument_id: "JP_6758", ledger: 0, account: -100 }] } });
    }
    return json({ error: { code: "NOT_FOUND", message: "x" } }, 404);
  }));
  render(<ReportProposals names={new Map()} />);
  const section = await screen.findByRole("region", { name: /IBKRペーパー（a\d+・ペーパー）の注文案/ });
  // Nothing is left to send: only the taking-in is offered.
  expect(within(section).queryByRole("button", { name: /寄付きの成行で送る/ })).toBeNull();
  fireEvent.click(await within(section).findByRole("button", { name: "約定を取り込む" }));
  await within(section).findByText("確かめた注文 2件。");
  expect(asked).toEqual(["POST /api/accounts/a1/proposals/settle"]);
  expect(within(section).getByText("7203 買い 100株: 約定・100株を3012.5円（手数料80円）")).toBeInTheDocument();
  expect(within(section).getByText("7203 買い 100株: 約定せず（プロバイダーに記録がない）")).toBeInTheDocument();
  const differences = within(section).getByRole("table", { name: "台帳と口座で株数が違う銘柄" });
  expect(within(differences).getAllByRole("row")[1].textContent).toBe("99990株300株");
  // A short position (the account sold more than it held) is negative.
  expect(within(differences).getAllByRole("row")[2].textContent).toBe("67580株−100株（空売り）");
  // The table read again shows the orders' new states.
  await within(section).findByText("約定・約定せず（プロバイダーに記録がない）");
});

it("says which operation's past changed, from which day, and why its ledger holding is sold, on the screen that sends the orders", async () => {
  const restated = { day: "2026-11-10", recorded_equity: 1_000_000, recorded_cash: 500_000, equity: 990_000, cash: 500_000, holdings_differ: true };
  const sellAll = { ...sell, orders: [{ ...sell.orders[0], computed_quantity: 0, note: "SELL_NOT_IN_COMPUTATION" }] };
  const now = { ...proposals(buy("SEND")), instruments: [sellAll, buy("SEND")] };
  now.operations = [{ ...now.operations[0], restated } as typeof now.operations[0], now.operations[1]];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const u = String(url);
    if (u === "/api/accounts") return json({ accounts: [account] });
    if (u === "/api/accounts/a1/proposals") return json(now);
    return json({ error: { code: "NOT_FOUND", message: "x" } }, 404);
  }));
  render(<ReportProposals names={new Map()} />);
  const section = await screen.findByRole("region", { name: /IBKRペーパー/ });
  const note = await within(section).findByText(/過去の計算が変わりました/);
  expect(note.textContent).toBe("s29 10万: 版の更新かデータの変更で過去の計算が変わりました（変わった最初の日 2026-11-10）。この注文案は、新しい計算に保有を合わせた物です。");
  expect(within(note).getByRole("link", { name: "2026-11-10" })).toHaveAttribute("href", "/operations/o20#day-2026-11-10");
  // Only the operation that says so.
  expect(within(section).getAllByText(/過去の計算が変わりました/)).toHaveLength(1);
  const row = within(section).getByRole("button", { name: "6758" }).closest("tr")!;
  expect(row.textContent).toContain("新しい計算では持っていない銘柄（台帳にあるので売る）");
  fireEvent.click(within(row).getByRole("button", { name: "6758" }));
  expect(section.querySelector(".report-order-lines")!.textContent).toContain("・新しい計算では持っていない銘柄（台帳にあるので売る）");
  // The send box counts the same orders: the notice changes nothing of what goes out.
  expect(within(section).getByRole("button", { name: /寄付きの成行で送る（3件）/ })).toBeInTheDocument();
});

it("says the ledger and the account were not compared when the data to convert the shares by could not be read", async () => {
  const sentBuy = { ...buy("SEND"), choice: null, orders: buy("SEND").orders.map(o => ({ ...o, state: "SENT" })) };
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const u = String(url);
    if (u === "/api/accounts") return json({ accounts: [account] });
    if (u === "/api/accounts/a1/proposals") return json({ ...proposals(sentBuy), instruments: [sentBuy] });
    if (u === "/api/accounts/a1/proposals/settle") return json({ account_id: "a1", orders: [],
      holdings_unavailable: { code: "CONVERSIONS_UNREADABLE", message: "データを開けず、分割・併合を換算できなかったので、台帳と口座の保有は比べていません" } });
    return json({ error: { code: "NOT_FOUND", message: "x" } }, 404);
  }));
  render(<ReportProposals names={new Map()} />);
  const section = await screen.findByRole("region", { name: /IBKRペーパー/ });
  fireEvent.click(await within(section).findByRole("button", { name: "約定を取り込む" }));
  expect(await within(section).findByText("台帳と口座の保有: 分割・併合の換算に使うデータを読めなかったため、比べていません（CONVERSIONS_UNREADABLE）。約定は台帳に書きました。")).toBeInTheDocument();
  expect(within(section).queryByRole("table", { name: "台帳と口座で株数が違う銘柄" })).toBeNull();
});

it("tells the instruments the ledger holds more of than the night computed, with both numbers, on a night with no proposal of them too", async () => {
  const over = [{ instrument_id: "JP_1301", held_quantity: 2000, computed_quantity: 1000 }, { instrument_id: "JP_6758", held_quantity: 100, computed_quantity: 0 }];
  const now = proposals(buy("SEND"));
  now.operations = [{ ...now.operations[0], ledger_over: over } as typeof now.operations[0], { ...now.operations[1], ledger_over: [] } as typeof now.operations[1]];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const u = String(url);
    if (u === "/api/accounts") return json({ accounts: [account] });
    if (u === "/api/accounts/a1/proposals") return json(now);
    return json({ error: { code: "NOT_FOUND", message: "x" } }, 404);
  }));
  render(<ReportProposals names={new Map([["JP_1301", "合成A"]])} />);
  const section = await screen.findByRole("region", { name: /IBKRペーパー/ });
  const note = await within(section).findByText("s29 10万: 口座の台帳の保有が、夜の計算の保有より多い銘柄です。");
  const items = within(note.parentElement!).getAllByRole("listitem").map(li => li.textContent);
  expect(items).toEqual([
    "1301 合成A: 台帳 2,000株・計算 1,000株（多い分 1,000株）・この注文案に売りはありません",
    "6758: 台帳 100株・計算 0株（多い分 100株）・この注文案に売りがあります",
  ]);
  // Only the operation that has some.
  expect(within(section).queryByText(/s29 30万: 口座の台帳の保有/)).toBeNull();
  // The orders are what they were.
  expect(within(section).getByRole("button", { name: /寄付きの成行で送る（3件）/ })).toBeInTheDocument();
});

it("says nothing of the ledger's holdings when it holds no more than the night computed", async () => {
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const u = String(url);
    if (u === "/api/accounts") return json({ accounts: [account] });
    if (u === "/api/accounts/a1/proposals") return json({ ...proposals(buy("SEND")), instruments: [] });
    return json({ error: { code: "NOT_FOUND", message: "x" } }, 404);
  }));
  render(<ReportProposals names={new Map()} />);
  const section = await screen.findByRole("region", { name: /IBKRペーパー/ });
  await within(section).findByText("この判断日の注文案はありません。");
  expect(section.querySelector(".report-ledger-over")).toBeNull();
});

it("tells the ledger's larger holding on a night that proposes nothing at all", async () => {
  const now = { ...proposals(buy("SEND")), instruments: [] };
  now.operations = [{ ...now.operations[0], ledger_over: [{ instrument_id: "JP_1301", held_quantity: 2000, computed_quantity: 1000 }] } as typeof now.operations[0]];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const u = String(url);
    if (u === "/api/accounts") return json({ accounts: [account] });
    if (u === "/api/accounts/a1/proposals") return json(now);
    return json({ error: { code: "NOT_FOUND", message: "x" } }, 404);
  }));
  render(<ReportProposals names={new Map()} />);
  const section = await screen.findByRole("region", { name: /IBKRペーパー/ });
  await within(section).findByText("この判断日の注文案はありません。");
  expect(within(section).getByRole("listitem").textContent).toBe("1301: 台帳 2,000株・計算 1,000株（多い分 1,000株）・この注文案に売りはありません");
});

it("says the ledger was not compared when the data to convert its shares by could not be read", async () => {
  const now = proposals(buy("SEND"));
  now.operations = [{ ...now.operations[0], ledger_over: null } as typeof now.operations[0], { ...now.operations[1], ledger_over: [] } as typeof now.operations[1]];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const u = String(url);
    if (u === "/api/accounts") return json({ accounts: [account] });
    if (u === "/api/accounts/a1/proposals") return json(now);
    return json({ error: { code: "NOT_FOUND", message: "x" } }, 404);
  }));
  render(<ReportProposals names={new Map()} />);
  const section = await screen.findByRole("region", { name: /IBKRペーパー/ });
  expect(await within(section).findByText("s29 10万: 分割・併合の換算に使うデータを読めなかったため、口座の台帳と夜の計算の保有を比べていません。")).toBeInTheDocument();
  // Nothing is told as held over, and only that operation says so.
  expect(within(section).queryByText(/多い銘柄です/)).toBeNull();
  expect(within(section).queryByText(/s29 30万: 分割・併合/)).toBeNull();
});

it("puts a BUY's shares beside the decision day's traded volume, and says so when the data have none", async () => {
  const now = { ...proposals(buy("SEND")), instruments: [sell, { ...buy("SEND"), session_volume: 80_000 }, { ...buy("SEND"), instrument_id: "JP_1301", session_volume: null }] };
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const u = String(url);
    if (u === "/api/accounts") return json({ accounts: [account] });
    if (u === "/api/accounts/a1/proposals") return json(now);
    return json({ error: { code: "NOT_FOUND", message: "x" } }, 404);
  }));
  render(<ReportProposals names={new Map()} />);
  const section = await screen.findByRole("region", { name: /IBKRペーパー/ });
  const row = (code: string) => within(section).getByRole("button", { name: code }).closest("tr")!;
  await within(section).findByRole("button", { name: "7203" });
  expect(row("7203").textContent).toContain("判断日の出来高 80,000株の0.25%");
  expect(row("1301").textContent).toContain("判断日の出来高を読めませんでした");
  // A sell says nothing of it.
  expect(row("6758").textContent).not.toContain("出来高");
});
