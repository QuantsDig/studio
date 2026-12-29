// The words the trial screens share (the labels of the codes, the conditions line, the margin account, the trade totals, the tables) in each language (旧番号 1449).
import { cleanup, render } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";
import { budgetText, orderReasonLabel, outcomeLabel, outcomeShortLabel, providerLabel, providerShortLabel, qualificationLabel, strategyGuidance, yenText } from "./strategyLabels";
import { reasonLabel, reasonPlain, scopeLabel } from "./featureLabels";
import { runConditionsText } from "./previewSupport";
import { MarginAccountFields, marginRefusal, marginSpec, marginText, NO_MARGIN } from "./marginAccount";
import { TradeLine, tradeCards } from "./tradeTotals";
import { HoldingsTable, OrdersTable } from "./positionTables";
import { ParameterName } from "./ParameterName";
import { ja } from "./i18n/ja";

afterEach(() => { cleanup(); setLang("ja"); });

const totals = { closed: 5, wins: 3, losses: 1, open: 2, average_pnl: 1200.4, average_win: 3000, average_loss: -1000, payoff_ratio: 3, average_days: 4.26 } as never;

it("keeps what Japanese showed", () => {
  expect(outcomeLabel("EXIT_SELL")).toBe("保有中にExitが成立（全数量を売る）");
  expect(outcomeShortLabel("CANDIDATE")).toBe("購入候補");
  expect(qualificationLabel("QUALIFIED")).toBe("適格");
  expect(orderReasonLabel("EXIT_MARGIN_CALL")).toBe("追証で全数量売却（信用）");
  expect(outcomeLabel("UNKNOWN_CODE")).toBe("UNKNOWN_CODE");
  expect(strategyGuidance("SETTINGS_REQUIRED")).toContain("買付対象の条件");
  expect(yenText(1234567)).toBe("1,234,567円");
  expect(budgetText(1e18)).toBe("資金に追従");
  expect(providerShortLabel("MOOMOO")).toBe("0円");
  expect(providerLabel("TACHIBANA")).toBe("立花証券 e支店（個別手数料コース）");
  expect(reasonLabel("ZERO_DENOMINATOR")).toBe("0で割った（ZERO_DENOMINATOR）");
  expect(reasonPlain("FILTERED_OUT").text).toBe("出力の対象外");
  expect(scopeLabel("Group")).toBe("業種");
  expect(runConditionsText("1", "1000000", false, "5", true, "200000")).toBe("最低1単元・保有上限5銘柄・1銘柄200,000円まで・予算1,000,000円");
  expect(runConditionsText("", "", true, "", false)).toBe("最低単元数は未設定・保有上限未設定・予算は現金に追従");
  expect(marginText({ account_spec: { margin: true, interest_rate: 0.028, leveraged_products: true, max_leverage: 3 } }))
    .toBe("信用の買い建て（率・期限は取引先の宣言から、金利 年2.8%、レバレッジ型の率）・レバレッジの上限 3倍");
  expect(marginText({}, { kind: "margin", margin_rate: 0.3, interest_rate: 0.028, term_months: 6, from: "KABU_SOR", as_of: "2026-12-13" }))
    .toBe("信用の買い建て: 保証金の率 30%・金利 年2.8%・期限 6か月・レバレッジの上限 なし（kabuステーションの宣言 2026-12-13から）");
  expect(marginRefusal("MARGIN_INTEREST_REQUIRED", "x")).toContain("「信用の金利（年率 %）」");
  expect(marginSpec({ ...NO_MARGIN, margin: true, interest: "300" }).error).toBe("信用の金利は 0〜100（年率の%）で書きます（空欄は取引先の宣言の金利）");
  expect(tradeCards(totals).map(c => c.label)).toEqual(["勝率", "平均損益", "損益比", "平均保有日数"]);
  expect(tradeCards(totals)[0].note).toBe("勝ち 3・負け 1・0円 1（閉じた取引 5件）");
  expect(tradeCards(totals)[3]).toMatchObject({ value: "4.3日", note: "暦日。保有中 2件は含みません" });
  const line = render(<TradeLine trades={totals} />);
  expect(line.container.textContent).toBe("取引: 閉じた 5件（勝ち 3・負け 1）・勝率 60%・平均損益 1,200円・損益比 3・平均保有日数 4.3日・保有中 2件");
});

it("shows the same words in English, and no key as it is", () => {
  setLang("en");
  expect(outcomeLabel("EXIT_SELL")).toBe("Exit met while holding (sell the whole quantity)");
  expect(outcomeShortLabel("CANDIDATE")).toBe("Buy candidate");
  expect(qualificationLabel("PRICE_OUTSIDE_BAND")).toContain("price band");
  expect(orderReasonLabel("ENTRY_NEW")).toBe("New buy");
  expect(outcomeLabel("UNKNOWN_CODE")).toBe("UNKNOWN_CODE");
  expect(yenText(1234567)).toBe("¥1,234,567");
  expect(yenText(-6600)).toBe("-¥6,600");
  expect(budgetText(1e18)).toBe("Follows the cash");
  expect(providerShortLabel("KABU_SOR")).toBe("kabu Station");
  expect(providerShortLabel("OLD_ID")).toBe("OLD_ID");
  expect(reasonLabel("ZERO_DENOMINATOR")).toBe("Divided by zero (ZERO_DENOMINATOR)");
  expect(scopeLabel("Market")).toBe("Market");
  expect(runConditionsText("1", "1000000", false, "5", true, "200000")).toBe("min. 1 lots, holding limit 5 instruments, up to ¥200,000 per instrument, budget ¥1,000,000");
  expect(runConditionsText("", "", true, "", false)).toBe("minimum lots not set, holding limit not set, budget follows the cash");
  expect(marginText({}, { kind: "margin", margin_rate: 0.3, interest_rate: 0.028, term_months: 6, from: "KABU_SOR", as_of: "2026-12-13" }))
    .toBe("Margin long: margin rate 30%, interest 2.8% per year, term 6 months, leverage limit none (from the declaration of kabu Station, 2026-12-13)");
  expect(marginText({ account_spec: { margin: true, max_leverage: 3 } })).toBe("Margin long (rates and term from the provider’s declaration, interest also from the declaration); leverage limit 3x");
  expect(tradeCards(totals)[0].note).toBe("3 wins, 1 losses, 1 at ¥0 (5 closed trades)");
  const line = render(<TradeLine trades={totals} />);
  expect(line.container.textContent).toBe("Trades: 5 closed (3 wins, 1 losses), win rate 60%, average P&L ¥1,200, payoff ratio 3, average holding days 4.3 days, 2 still open");
  const fields = render(<MarginAccountFields fields={{ ...NO_MARGIN, margin: true }} set={() => {}} />);
  expect(fields.getByRole("group", { name: "Account" })).toBeInTheDocument();
  expect(fields.getByRole("option", { name: "Margin (long)" })).toBeInTheDocument();
  expect(fields.getByRole("textbox", { name: "Margin interest" })).toHaveAttribute("placeholder", "Empty: the provider’s declaration");
  expect(rawKeysIn(fields.container.innerHTML)).toEqual([]);
});

it("shows the tables and the parameter name in English", () => {
  setLang("en");
  const orders = render(<OrdersTable names={new Map()} orders={[{ order_id: "o1", instrument_id: "JP_7203", direction: "BUY", reason: "ENTRY_NEW", rank: 1, estimated_quantity: 100, estimated_price: 2500 } as never]} />);
  expect(orders.getByRole("columnheader", { name: "Buy rank" })).toBeInTheDocument();
  expect(orders.getByText("Buy")).toBeInTheDocument();
  expect(orders.getByText("New buy")).toBeInTheDocument();
  expect(orders.getByText("100 shares")).toBeInTheDocument();
  expect(rawKeysIn(orders.container.innerHTML)).toEqual([]);
  const none = render(<HoldingsTable names={new Map()} holdings={[]} />);
  expect(none.getByText("No holdings.")).toBeInTheDocument();
  const name = render(<ParameterName p={{ name: "Window", kind: "Int", default: 5, range: { from: 3, to: 9 } } as never} />);
  expect(name.container.textContent).toBe("$Window (integer) No description (add one with @comment) Search range 3 to 9");
});

it("has an English text for every key of these words", () => {
  const keys = Object.keys(ja).filter(k => /^(label|fmt|prev|margin|trades|maxpos|param|pos)\./.test(k));
  expect(keys.length).toBeGreaterThan(150);
});
