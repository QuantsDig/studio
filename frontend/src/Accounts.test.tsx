import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import Accounts from "./Accounts";
import { provider, serveProviders } from "./providerFixtures";

afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks(); });

const bound = { account_id: "a1", version: 1, name: "本口座", provider: "ibkr", account: "DU1", currency: "JPY", label: "IBKR ペーパー", env: "PAPER",
  stage: 1, budget: "1000000", consent_at: "2026-11-21T00:00:00Z", saved_at: "2026-11-21T00:00:00Z" };
const real = { currency: "JPY", as_of: "2026-11-21T01:00:05Z", method: "push", balance: { cash: "1300000", buying_power: "1250000" }, positions: [] };

it("keeps the QRP budget and the real account's figures apart and says what the difference is measured from", async () => {
  const { fetch, calls } = serveProviders([provider()], {
    "GET /api/accounts": () => [200, { accounts: [bound] }],
    "POST /api/accounts/a1/real": () => [200, real],
    "GET /api/operations": () => [200, { operations: [
      { operation_id: "o1", name: "運用1", stopped_at: null, account: { kind: "virtual", account_id: null, label: "仮想口座" }, book: { cash: "300000" } },
      { operation_id: "o2", name: "止めた運用", stopped_at: "2026-11-01T00:00:00Z", account: { kind: "virtual", account_id: null, label: "仮想口座" }, book: null },
    ] }],
  });
  vi.stubGlobal("fetch", fetch);
  render(<Accounts />);
  const card = await screen.findByRole("article", { name: "本口座" });
  expect(within(card).getByText(/紐づけ先: ibkr・IBKR ペーパー/)).toBeInTheDocument();
  expect(within(card).getByText("[ペーパー]")).toBeInTheDocument();
  expect(within(card).getByText(/1,000,000 JPY/)).toBeInTheDocument();
  expect(await within(card).findByText(/買付余力 1,250,000 JPY/)).toBeInTheDocument();
  expect(within(card).getByText(/に受信（更新が届く方式）。保存していません。/)).toBeInTheDocument();
  expect(within(card).getByText(/差（実口座の買付余力 − QuantsDigの予算）\s+\+250,000 JPY/)).toBeInTheDocument();
  // The figures are read with no confirmation, once on opening and again when asked.
  expect(calls.filter(c => c.url === "/api/accounts/a1/real")).toHaveLength(1);
  fireEvent.click(within(card).getByRole("button", { name: "読み取り直す" }));
  await waitFor(() => expect(calls.filter(c => c.url === "/api/accounts/a1/real")).toHaveLength(2));
  // Virtual accounts sit in the same screen: the running one with its ledger cash.
  expect(await screen.findByText("台帳の現金 300,000円")).toBeInTheDocument();
  expect(screen.queryByText("止めた運用")).toBeNull();
});

it("changes the name, the budget and the stage, never the binding, and does not read a stage-0 account", async () => {
  let current = bound;
  const { fetch, calls } = serveProviders([provider()], {
    "GET /api/accounts": () => [200, { accounts: [current] }],
    "POST /api/accounts/a1/real": () => [200, real],
    "GET /api/operations": () => [200, { operations: [] }],
    "POST /api/accounts/a1": body => {
      const { budget, human_confirmed: _ok, ...rest } = body;
      current = { ...current, ...rest, ...(budget === null ? { budget: undefined } : {}), version: 2 } as typeof bound;
      return [200, { account: current }]; },
  });
  vi.stubGlobal("fetch", fetch);
  render(<Accounts />);
  const card = await screen.findByRole("article", { name: "本口座" });
  fireEvent.click(within(card).getByRole("button", { name: "名前・予算・段階を変える" }));
  expect(within(card).getByText(/紐づけ先（プロバイダー・実口座・通貨）は変えられません/)).toBeInTheDocument();
  fireEvent.change(within(card).getByLabelText(/QuantsDigの予算/), { target: { value: "" } });
  fireEvent.change(within(card).getByLabelText("段階"), { target: { value: "0" } });
  fireEvent.click(within(card).getByRole("button", { name: "保存する" }));
  await waitFor(() => expect(screen.getByText("段階0のため、実口座は読みません。")).toBeInTheDocument());
  expect(calls.find(c => c.method === "POST" && c.url === "/api/accounts/a1")!.body).toEqual({ name: "本口座", stage: 0, budget: null, human_confirmed: true });
  expect(screen.getByText(/割り付けなし/)).toBeInTheDocument();
  expect(screen.queryByText(/^差/)).toBeNull();
  expect(calls.filter(c => c.url === "/api/accounts/a1/real")).toHaveLength(1);
});

it("says a read that failed and keeps the budget; an account saved before providers can still be checked after a confirmation", async () => {
  const direct = { account_id: "a2", version: 1, name: "moomoo 特定", broker: "MOOMOO", host: "127.0.0.1", port: 11111, account_type: "JP_TOKUTEI", mode: "READ_ONLY", saved_at: "t" };
  const { fetch, calls } = serveProviders([provider()], {
    "GET /api/accounts": () => [200, { accounts: [bound, direct] }],
    "POST /api/accounts/a1/real": () => [502, { error: { code: "NOT_READY", message: "gateway", retryable: true } }],
    "GET /api/operations": () => [200, { operations: [] }],
    "POST /api/accounts/a2/check": () => [200, { account_id: "a2", buying_power: "1234567", cash: null, holdings: [{ instrument: "9432", shares: 100 }] }],
  });
  vi.stubGlobal("fetch", fetch);
  const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
  render(<Accounts />);
  const card = await screen.findByRole("article", { name: "本口座" });
  expect(await within(card).findByRole("alert")).toHaveTextContent("読めませんでした: gateway");
  expect(within(card).getByText(/1,000,000 JPY/)).toBeInTheDocument();
  expect(within(card).getByText("差: 実口座の数を読めていません。")).toBeInTheDocument();
  fireEvent.click(await screen.findByRole("button", { name: /接続を確かめる/ }));
  expect(calls.some(c => c.url.endsWith("/check"))).toBe(false);
  confirm.mockReturnValue(true);
  fireEvent.click(screen.getByRole("button", { name: /接続を確かめる/ }));
  await waitFor(() => expect(screen.getByText(/1,234,567円/)).toBeInTheDocument());
});

it("offers the ordering stages only on a paper account, and lists the operations bound to it with what each is allotted", async () => {
  const { fetch } = serveProviders([provider()], {
    "GET /api/accounts": () => [200, { accounts: [{ ...bound, stage: 3 }, { ...bound, account_id: "a2", name: "実口座", env: "REAL" }] }],
    "POST /api/accounts/a1/real": () => [200, real],
    "POST /api/accounts/a2/real": () => [200, real],
    "GET /api/operations": () => [200, { operations: [
      { operation_id: "o9", name: "s29 10万", stopped_at: null, account: { kind: "bound", account_id: "a1", label: "本口座", initial_cash: "100000" } },
      { operation_id: "o10", name: "s29 30万", stopped_at: null, account: { kind: "bound", account_id: "a1", label: "本口座", initial_cash: "300000" } },
    ] }],
  });
  vi.stubGlobal("fetch", fetch);
  render(<Accounts />);
  const paper = await screen.findByRole("article", { name: "本口座" });
  expect(within(paper).getByText(/段階3（毎日の注文案を確認して発注）/)).toBeInTheDocument();
  expect(await within(paper).findByText("結び付けた運用（2本）: 割り付けの合計 400,000 JPY")).toBeInTheDocument();
  fireEvent.click(within(paper).getByRole("button", { name: "名前・予算・段階を変える" }));
  expect(within(within(paper).getByLabelText("段階")).getAllByRole("option").map(o => o.getAttribute("value"))).toEqual(["1", "0", "2", "3", "4"]);
  const realCard = screen.getByRole("article", { name: "実口座" });
  fireEvent.click(within(realCard).getByRole("button", { name: "名前・予算・段階を変える" }));
  expect(within(within(realCard).getByLabelText("段階")).getAllByRole("option").map(o => o.getAttribute("value"))).toEqual(["1", "0", "2"]);
  expect(within(realCard).getByText(/実際のお金の口座は段階2までです/)).toBeInTheDocument();
  expect(within(realCard).queryByLabelText(/両建てをする/)).toBeNull();
});

it("sets whether a GMO currency account hedges, sending it only when changed", async () => {
  const gmo = { ...bound, account_id: "a3", name: "GMO", provider: "gmo-fx", account: "", env: "REAL", stage: 2 };
  const { fetch, calls } = serveProviders([provider()], {
    "GET /api/accounts": () => [200, { accounts: [gmo] }],
    "POST /api/accounts/a3/real": () => [200, real],
    "GET /api/operations": () => [200, { operations: [] }],
    "POST /api/accounts/a3": body => [200, { account: { ...gmo, hedging: body.hedging, version: 2 } }],
  });
  vi.stubGlobal("fetch", fetch);
  render(<Accounts />);
  const card = await screen.findByRole("article", { name: "GMO" });
  fireEvent.click(within(card).getByRole("button", { name: "名前・予算・段階を変える" }));
  const box = within(card).getByLabelText(/両建てをする/) as HTMLInputElement;
  expect(box.checked).toBe(false);
  fireEvent.click(box);
  fireEvent.click(within(card).getByRole("button", { name: "保存する" }));
  await waitFor(() => expect(calls.some(c => c.method === "POST" && c.url === "/api/accounts/a3")).toBe(true));
  expect(calls.find(c => c.method === "POST" && c.url === "/api/accounts/a3")!.body).toMatchObject({ stage: 2, hedging: true, human_confirmed: true });
});

it("lets an AI in the browser send a GMO currency account's orders only when the person ticks it, sent only when changed", async () => {
  const gmo = { ...bound, account_id: "a3", name: "GMO", provider: "gmo-fx", account: "", env: "REAL", stage: 2 };
  const { fetch, calls } = serveProviders([provider()], {
    "GET /api/accounts": () => [200, { accounts: [gmo] }],
    "POST /api/accounts/a3/real": () => [200, real],
    "GET /api/operations": () => [200, { operations: [] }],
    "POST /api/accounts/a3": body => [200, { account: { ...gmo, ai_trading: body.ai_trading, version: 2 } }],
  });
  vi.stubGlobal("fetch", fetch);
  render(<Accounts />);
  const card = await screen.findByRole("article", { name: "GMO" });
  expect(within(card).queryByText(/ブラウザの AI の売買を許す/)).toBeNull();
  fireEvent.click(within(card).getByRole("button", { name: "名前・予算・段階を変える" }));
  fireEvent.click(within(card).getByRole("button", { name: "保存する" }));
  await waitFor(() => expect(calls.some(c => c.method === "POST" && c.url === "/api/accounts/a3")).toBe(true));
  expect(calls.find(c => c.method === "POST" && c.url === "/api/accounts/a3")!.body).not.toHaveProperty("ai_trading");
  calls.length = 0;
  fireEvent.click(await within(card).findByRole("button", { name: "名前・予算・段階を変える" }));
  const box = within(card).getByLabelText(/ブラウザの AI の売買を許す/) as HTMLInputElement;
  expect(box.checked).toBe(false);
  fireEvent.click(box);
  fireEvent.click(within(card).getByRole("button", { name: "保存する" }));
  await waitFor(() => expect(calls.some(c => c.method === "POST" && c.url === "/api/accounts/a3")).toBe(true));
  expect(calls.find(c => c.method === "POST" && c.url === "/api/accounts/a3")!.body).toMatchObject({ ai_trading: true, human_confirmed: true });
});
