import { expect, it } from "vitest";
import { NO_MARGIN, marginFieldsOf, marginRefusal, marginSpec, marginText } from "./marginAccount";

it("writes account_spec only for margin, the interest only when written", () => {
  expect(marginSpec(NO_MARGIN)).toEqual({});
  const on = { ...NO_MARGIN, margin: true };
  expect(marginSpec(on).spec).toEqual({ margin: true });
  expect(marginSpec({ ...on, interest: "2.94" }).spec).toEqual({ margin: true, interest_rate: 0.0294 });
  expect(marginSpec({ ...on, leveraged: true, maxLeverage: "2" }).spec).toEqual({ margin: true, leveraged_products: true, max_leverage: 2 });
  expect(marginSpec({ ...on, maxLeverage: "101" }).error).toMatch(/レバレッジの上限/);
  expect(marginSpec({ ...on, interest: "x" }).error).toMatch(/信用の金利/);
  expect(marginFieldsOf({ margin: true, interest_rate: 0.028, max_leverage: 2 })).toEqual({ margin: true, interest: "2.8", leveraged: false, maxLeverage: "2" });
});

it("says the terms the answer took, and before it what was asked (no number of its own)", () => {
  expect(marginText({})).toBeUndefined();
  expect(marginText({ account_spec: { margin: true } })).toBe("信用の買い建て（率・期限は取引先の宣言から、金利も宣言から）・レバレッジの上限 なし");
  expect(marginText({ account_spec: { margin: true, interest_rate: 0.03, max_leverage: 2 } })).toMatch(/金利 年3%）・レバレッジの上限 2倍$/);
  expect(marginText({ account_spec: { margin: true } },
    { kind: "margin", interest_rate: 0.028, margin_rate: 0.6, min_margin_jpy: 300000, maintenance_rate: 0.2, term_months: 6 }))
    .toBe("信用の買い建て: 保証金の率 60%・金利 年2.8%・維持率 20%・最低保証金 300,000円・期限 6か月・レバレッジの上限 なし");
});

it("says the refusal of a missing interest in the screen's words, by its code", () => {
  expect(marginRefusal("MARGIN_INTEREST_REQUIRED", "この取引先は信用の金利を宣言していません。account_spec.interest_rate（年率。例: 0.028）を書いてください"))
    .toBe("手数料で選んだ取引先は信用の金利を宣言していません。「信用の金利（年率 %）」の欄に入れてください（例 2.8）。");
  expect(marginRefusal("INVALID_PREVIEW", "interest_rate は0以上1以下です（年率。2.8% は 0.028）")).toMatch(/^interest_rate は/);
});

it("says where the terms were taken from when the answer names it", () => {
  expect(marginText({ account_spec: { margin: true } }, { kind: "margin", interest_rate: 0.028, margin_rate: 0.3, from: "KABU_SOR", as_of: "2026-12-13" }))
    .toBe("信用の買い建て: 保証金の率 30%・金利 年2.8%・レバレッジの上限 なし（kabuステーションの宣言 2026-12-13から）");
});
