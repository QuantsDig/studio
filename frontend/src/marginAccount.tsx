// 信用の買い建ての口座を試算で選ぶ (quantity-engine.md 4.1b・4.1c, 2026-12-13): 「信用を使う」と「レバレッジの上限」だけを選び、
// 率・金利・期限は手数料の取引先が宣言した値を Service が取る(宣言の値はここに持たない: 正本は Provider::account_rules)。
// 数字は試算の答え(request.account_spec)から出す。宣言の無い取引先では金利を書く(書かなければ Service が断り、その理由を出す)。
import type { AccountSpecRequest, StrategyConditions } from "./api";
import { keyOf, t, useT } from "./i18n";
import { num } from "./i18n/fmt";
import { providerShortLabel } from "./strategyLabels";

export type MarginFields = { margin: boolean; interest: string; leveraged: boolean; maxLeverage: string };
export const NO_MARGIN: MarginFields = { margin: false, interest: "", leveraged: false, maxLeverage: "" };

const pct = (rate: number) => `${num(rate * 100, { maximumFractionDigits: 3 })}%`;
const numberOf = (text: string) => { const t = text.trim(); if (t === "") return undefined; const n = Number(t); return Number.isFinite(n) ? n : NaN; };

/** The fields as the fields of a run start from (the last run's `account_spec`, or none). */
export function marginFieldsOf(spec: AccountSpecRequest | undefined): MarginFields {
  if (!spec?.margin) return NO_MARGIN;
  return { margin: true, interest: spec.interest_rate !== undefined ? String(+(spec.interest_rate * 100).toFixed(6)) : "", leveraged: Boolean(spec.leveraged_products), maxLeverage: spec.max_leverage !== undefined ? String(spec.max_leverage) : "" };
}

/** The request's `account_spec` of the fields (undefined: the cash account, nothing written), or what is wrong. */
export function marginSpec(f: MarginFields): { spec?: AccountSpecRequest; error?: string } {
  if (!f.margin) return {};
  const interest = numberOf(f.interest), limit = numberOf(f.maxLeverage);
  if (interest !== undefined && !(interest >= 0 && interest <= 100)) return { error: t("margin.err.interest") };
  if (limit !== undefined && !(limit > 0 && limit <= 100)) return { error: t("margin.err.leverage") };
  return { spec: {
    margin: true,
    ...(interest !== undefined && { interest_rate: +(interest / 100).toFixed(8) }),
    ...(f.leveraged && { leveraged_products: true }),
    ...(limit !== undefined && { max_leverage: limit }),
  } };
}

/**
 * The Service's refusal of a margin run without an interest rate (400 `MARGIN_INTEREST_REQUIRED`) names the API's field
 * (`account_spec.interest_rate`, a fraction): on the screen it is the field the user fills in, in percent (2026-12-13).
 */
export function marginRefusal(code: string | undefined, message: string): string {
  return code === "MARGIN_INTEREST_REQUIRED"
    ? t("margin.refusal.interest")
    : message;
}

/** The answer's `request.account_spec` of a margin run: the terms taken (quantity-engine.md 4.1c). */
export type ResolvedSpec = { kind?: string; from?: string; as_of?: string; interest_rate?: number; margin_rate?: number; min_margin_jpy?: number; maintenance_rate?: number; term_months?: number; max_leverage?: number };

/** The terms a margin run is under, in words: the answer's (the values taken) when given, else what was asked. */
export function marginText(c: Pick<StrategyConditions, "account_spec">, resolved?: ResolvedSpec): string | undefined {
  const spec = c.account_spec;
  if (resolved?.kind === "margin") {
    const limit = resolved.max_leverage ?? spec?.max_leverage;
    const terms = [
      resolved.margin_rate !== undefined && t("margin.t.rate", { v: pct(resolved.margin_rate) }),
      resolved.interest_rate !== undefined && t("margin.t.interest", { v: pct(resolved.interest_rate) }),
      resolved.maintenance_rate !== undefined && t("margin.t.maintenance", { v: pct(resolved.maintenance_rate) }),
      resolved.min_margin_jpy !== undefined && t("margin.t.minMargin", { v: num(resolved.min_margin_jpy) }),
      resolved.term_months !== undefined && t("margin.t.term", { n: resolved.term_months }),
      t("margin.t.leverage", { v: leverageText(limit) }),
    ].filter(Boolean);
    const who = resolved.from ? providerShortLabel(resolved.from) : "";
    const taken = resolved.from ? t(resolved.as_of ? keyOf("margin.t.takenAsOf") : keyOf("margin.t.taken"), { who, asof: resolved.as_of ?? "" }) : "";
    return t("margin.t.full", { terms: terms.join(t("margin.t.join")), taken });
  }
  if (!spec?.margin) return undefined;
  return t("margin.t.asked", {
    interest: spec.interest_rate !== undefined ? t("margin.t.askedInterest", { v: pct(spec.interest_rate) }) : t("margin.t.askedInterestFromDeclaration"),
    leveraged: spec.leveraged_products ? t("margin.t.askedLeveraged") : "",
    limit: t("margin.t.leverage", { v: leverageText(spec.max_leverage) }),
  });
}
const leverageText = (limit: number | undefined) => limit !== undefined ? t("margin.t.times", { n: limit }) : t("margin.t.none");

/** The fields on the trial's conditions. */
export function MarginAccountFields({ fields, set }: { fields: MarginFields; set: (f: MarginFields) => void }) {
  const t = useT();
  return <div className="feature-preview-controls strategy-margin" role="group" aria-label={t("margin.account")}>
    <label>{t("margin.account")}<select aria-label={t("margin.account")} value={fields.margin ? "margin" : "cash"} onChange={e => set({ ...fields, margin: e.target.value === "margin" })}>
      <option value="cash">{t("margin.cash")}</option>
      <option value="margin">{t("margin.margin")}</option>
    </select></label>
    {fields.margin && <>
      <label>{t("margin.interest")}<input inputMode="decimal" aria-label={t("margin.interestAria")} value={fields.interest} placeholder={t("margin.interestHint")} onChange={e => set({ ...fields, interest: e.target.value })} /></label>
      <label>{t("margin.leverage")}<input inputMode="decimal" aria-label={t("margin.leverageAria")} value={fields.maxLeverage} placeholder={t("margin.leverageHint")} onChange={e => set({ ...fields, maxLeverage: e.target.value })} /></label>
      <label className="check"><input type="checkbox" checked={fields.leveraged} onChange={e => set({ ...fields, leveraged: e.target.checked })} />{t("margin.leveraged")}</label>
      <p className="muted strategy-margin-note">{t("margin.note")}</p>
    </>}
  </div>;
}
