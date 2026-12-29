import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import Accounts from "./Accounts";
import ProviderPicker from "./ProviderPicker";
import { provider, serveProviders } from "./providerFixtures";

afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); });

const listed = {
  supported: true, as_of: "2026-11-21T01:00:00Z",
  accounts: [
    { account: "DU0000001", label: "IBKR ペーパー", env: "PAPER", currencies: ["USD", "JPY"], base_currency: "USD", identified: true },
    { account: "U0000002", env: "REAL", currencies: ["JPY"], base_currency: "JPY" },
  ],
};

async function confirmWith(button: string) {
  const dialog = await screen.findByRole("dialog", { name: "読む前の確認" });
  expect(within(dialog).getByRole("button", { name: "読む" })).toBeDisabled();
  fireEvent.click(within(dialog).getByLabelText("確認しました"));
  fireEvent.click(within(dialog).getByRole("button", { name: button }));
}

it("reads accounts, then one balance, each only after its own confirmation, and keeps the three kinds of empty apart", async () => {
  const { fetch, calls } = serveProviders([provider()], {
    "POST /api/providers/ibkr/accounts": () => [200, listed],
    "POST /api/providers/ibkr/read": () => [200, {
      currency: "USD", as_of: "2026-11-21T01:00:05Z", method: "push",
      balance: { cash: "1000000.5", unavailable: { net_liquidation: "NOT_SUPPORTED", buying_power: "NOT_READY" } },
      positions: [{ instrument: { market: "US", symbol: "AAPL" }, quantity: "3", avg_price: "190.1" }],
    }],
  });
  vi.stubGlobal("fetch", fetch);
  render(<ProviderPicker bound={[]} onBound={() => {}} />);
  const select = await screen.findByRole("combobox", { name: "プロバイダー" });
  await waitFor(() => expect(screen.getByRole("option", { name: /ibkr ・ 接続中 ・ 最終受信/ })).toBeEnabled());
  fireEvent.change(select, { target: { value: "ibkr" } });
  fireEvent.click(screen.getByRole("button", { name: "口座を読む" }));
  expect(await screen.findByText("ibkr から、口座の一覧を読みます。読むだけで、注文はしません。登録した口座は、画面を開いたときと取り直しのときに、残高と保有をこの確認なしで読みます。")).toBeInTheDocument();
  expect(calls.some(c => c.url.endsWith("/accounts"))).toBe(false);
  await confirmWith("読む");
  // Paper is never preselected; the environment is always marked.
  const paper = await screen.findByLabelText(/IBKR ペーパー/);
  expect(paper).not.toBeChecked();
  expect(screen.getByText("[実口座]")).toBeInTheDocument();
  expect(screen.getByText("[ペーパー]")).toBeInTheDocument();
  expect(screen.getByText(/…0002/)).toBeInTheDocument();
  fireEvent.click(paper);
  // Two currencies: nothing is chosen for the person, so reading waits for the choice.
  expect(screen.getByRole("button", { name: "読む" })).toBeDisabled();
  fireEvent.click(screen.getByRole("radio", { name: /^USD/ }));
  fireEvent.click(screen.getByRole("button", { name: "読む" }));
  expect(await screen.findByText("IBKR ペーパー の USD の残高と保有を読みます。読むだけで、注文はしません。何も保存しません。")).toBeInTheDocument();
  await confirmWith("読む");
  const result = await screen.findByLabelText("読んだ結果");
  expect(calls.find(c => c.url.endsWith("/read"))!.body).toEqual({ human_confirmed: true, account: "DU0000001", currency: "USD" });
  expect(within(result).getByText("1,000,000.5")).toBeInTheDocument();
  expect(within(result).getByText("読めませんでした: 相手の準備ができていません")).toBeInTheDocument();
  expect(within(result).getAllByText("このプロバイダーは返しません").length).toBeGreaterThan(0);
  expect(within(result).getByText(/に受信（更新が届く方式）/)).toBeInTheDocument();
  expect(within(result).getByRole("rowheader", { name: "US AAPL" })).toBeInTheDocument();
  expect(within(result).getByText("190.1")).toBeInTheDocument();
  // Nothing is converted to yen and no judgment is added.
  expect(result.textContent).not.toMatch(/円換算|合計/);
});

it("says an empty account as zero, and a failure as what the provider said", async () => {
  const { fetch } = serveProviders([provider()], {
    "POST /api/providers/ibkr/accounts": () => [200, { ...listed, accounts: [listed.accounts[1]] }],
    "POST /api/providers/ibkr/read": () => [200, { currency: "JPY", balance: { cash: "0", buying_power: "0", net_liquidation: "0" }, positions: [] }],
  });
  vi.stubGlobal("fetch", fetch);
  render(<ProviderPicker bound={[]} onBound={() => {}} />);
  await screen.findByRole("combobox", { name: "プロバイダー" });
  await waitFor(() => expect(screen.getByRole("option", { name: /ibkr/ })).toBeEnabled());
  fireEvent.change(screen.getByRole("combobox", { name: "プロバイダー" }), { target: { value: "ibkr" } });
  fireEvent.click(screen.getByRole("button", { name: "口座を読む" }));
  await confirmWith("読む");
  fireEvent.click(await screen.findByLabelText(/…0002/));
  expect(screen.getByText("③ 通貨 JPY")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "読む" }));
  await confirmWith("読む");
  const result = await screen.findByLabelText("読んだ結果");
  expect(within(result).getAllByText("0")).toHaveLength(3);
  expect(within(result).getByText("保有 0銘柄（なし）")).toBeInTheDocument();
});

it("shows a provider's failure with the one-line way out, and a provider that lists no accounts", async () => {
  const { fetch } = serveProviders([provider()], {
    "POST /api/providers/ibkr/accounts": () => [200, { supported: false, accounts: [], as_of: "2026-11-21T01:00:00Z" }],
    "POST /api/providers/ibkr/read": () => [502, { error: { code: "AUTH_REQUIRED", message: "login", retryable: false, needs_human: true } }],
  });
  vi.stubGlobal("fetch", fetch);
  render(<ProviderPicker bound={[]} onBound={() => {}} />);
  await waitFor(() => expect(screen.getByRole("option", { name: /ibkr/ })).toBeEnabled());
  fireEvent.change(screen.getByRole("combobox", { name: "プロバイダー" }), { target: { value: "ibkr" } });
  fireEvent.click(screen.getByRole("button", { name: "口座を読む" }));
  await confirmWith("読む");
  expect(await screen.findByText("このプロバイダーは口座の一覧を返しません。ログインしている口座を読みます。")).toBeInTheDocument();
  fireEvent.click(screen.getByLabelText(/ログイン中の口座/));
  fireEvent.change(screen.getByLabelText("通貨"), { target: { value: "jpy" } });
  fireEvent.click(screen.getByRole("button", { name: "読む" }));
  await confirmWith("読む");
  expect(await screen.findByRole("alert")).toHaveTextContent("login（AUTH_REQUIRED）（ゲートウェイの画面で操作してください）");
});

/**: a provider with no account feature answers 409 NO_ACCOUNT_CONNECTION (needs_human): its own sentence, with no "operate the gateway". */
it("shows the Service's sentence for a connection with no account, without sending the person to a gateway", async () => {
  const { fetch } = serveProviders([provider()], {
    "POST /api/providers/ibkr/accounts": () => [409, { error: { code: "NO_ACCOUNT_CONNECTION", message: "この接続には口座の機能がありません。", retryable: false, needs_human: true } }],
  });
  vi.stubGlobal("fetch", fetch);
  render(<ProviderPicker bound={[]} onBound={() => {}} />);
  await waitFor(() => expect(screen.getByRole("option", { name: /ibkr/ })).toBeEnabled());
  fireEvent.change(screen.getByRole("combobox", { name: "プロバイダー" }), { target: { value: "ibkr" } });
  fireEvent.click(screen.getByRole("button", { name: "口座を読む" }));
  await confirmWith("読む");
  const alert = await screen.findByRole("alert");
  expect(alert).toHaveTextContent("この接続には口座の機能がありません。");
  expect(alert).not.toHaveTextContent("ゲートウェイ");
  expect(screen.queryByText("口座が返りませんでした。")).toBeNull();
});

it("disables what is not connected with its reason, and points to the settings when none is", async () => {
  const { fetch } = serveProviders([
    provider({ name: "kabu", approval: "UNAPPROVED", connection: { state: "DISABLED", since: "t" } }),
    provider({ name: "moo", connection: { state: "ATTENTION", since: "t", reason: { code: "AUTH_REQUIRED", message: "" } } }),
  ]);
  vi.stubGlobal("fetch", fetch);
  render(<ProviderPicker bound={[]} onBound={() => {}} />);
  expect(await screen.findByText("接続中のプロバイダーがありません。")).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "データ設定のプロバイダー" })).toHaveAttribute("href", "/setup#setup-providers");
  expect(screen.getByRole("option", { name: "kabu ・ 未承認" })).toBeDisabled();
  expect(screen.getByRole("option", { name: "moo ・ 要確認: ログインが必要です" })).toBeDisabled();
});

it("binds the chosen account and currency with a name, a stage and the QRP budget, and will not bind the same pair twice", async () => {
  const bound = { account_id: "a1", version: 1, name: "ibkr IBKR ペーパー USD", provider: "ibkr", account: "DU0000001", currency: "USD", env: "PAPER", stage: 1, budget: "1000", consent_at: "t", saved_at: "t" };
  const { fetch, calls } = serveProviders([provider()], {
    "POST /api/providers/ibkr/accounts": () => [200, listed],
    "POST /api/accounts": () => [200, { account: bound }],
  });
  vi.stubGlobal("fetch", fetch);
  const onBound = vi.fn();
  const { rerender } = render(<ProviderPicker bound={[]} onBound={onBound} />);
  await waitFor(() => expect(screen.getByRole("option", { name: /ibkr/ })).toBeEnabled());
  fireEvent.change(screen.getByRole("combobox", { name: "プロバイダー" }), { target: { value: "ibkr" } });
  fireEvent.click(screen.getByRole("button", { name: "口座を読む" }));
  await confirmWith("読む");
  fireEvent.click(await screen.findByLabelText(/IBKR ペーパー/));
  expect(screen.getByRole("button", { name: "登録する" })).toBeDisabled();
  fireEvent.click(screen.getByRole("radio", { name: /^USD/ }));
  fireEvent.change(screen.getByLabelText("QuantsDigの予算"), { target: { value: "1,000" } });
  expect(screen.getByRole("button", { name: "登録する" })).toBeDisabled();
  fireEvent.change(screen.getByLabelText("QuantsDigの予算"), { target: { value: "1000" } });
  expect(screen.getByLabelText("名前")).toHaveAttribute("placeholder", "ibkr IBKR ペーパー USD");
  // Made at stage 1 (読み取り) always: there is no stage to pick here, it is changed on the account afterwards.
  expect(screen.queryByLabelText("段階")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "登録する" }));
  expect(await screen.findByText("ibkr IBKR ペーパー USD を登録しました。")).toBeInTheDocument();
  expect(calls.find(c => c.url === "/api/accounts")!.body).toEqual({
    name: "ibkr IBKR ペーパー USD", provider: "ibkr", account: "DU0000001", currency: "USD", stage: 1, budget: "1000", human_confirmed: true,
  });
  expect(onBound).toHaveBeenCalled();
  // The registered pair is not offered again; the other currency still is.
  rerender(<ProviderPicker bound={[bound as never]} onBound={onBound} />);
  fireEvent.click(screen.getByRole("button", { name: "口座を読む" }));
  await confirmWith("読む");
  fireEvent.click(await screen.findByLabelText(/IBKR ペーパー/));
  expect(screen.getByRole("radio", { name: /^USD/ })).toBeDisabled();
  expect(screen.getByRole("radio", { name: /^JPY/ })).toBeEnabled();
});

it("is the part of the accounts screen that makes the QRP accounts", async () => {
  vi.stubGlobal("fetch", serveProviders([], { "GET /api/operations": () => [200, { operations: [] }] }).fetch);
  render(<Accounts />);
  expect(await screen.findByRole("heading", { name: "QuantsDigの口座を作る" })).toBeInTheDocument();
  expect(screen.getByText("QuantsDigの口座はまだありません。")).toBeInTheDocument();
});

/** 配る版のペルソナ 2026-12-22: a provider of bars alone (gmo-coin, crypto) has no account to make one from. */
it("offers only the providers that read accounts, not one that declares bars alone", async () => {
  const coin = provider({ name: "gmo-coin", spec: { capabilities: ["events"], markets: ["CRYPTO"], connection: null, terms: null, limits: null } });
  const { fetch } = serveProviders([provider(), coin], {});
  vi.stubGlobal("fetch", fetch);
  render(<ProviderPicker bound={[]} onBound={() => {}} />);
  await screen.findByRole("option", { name: /^ibkr/ });
  expect(screen.queryByRole("option", { name: /^gmo-coin/ })).toBeNull();
});
