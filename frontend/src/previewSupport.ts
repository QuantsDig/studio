import { useEffect, useState } from "react";
import { ApiError, featureApi, type ParamValue, type Parameter, type PreviewContext, type RunBasis } from "./api";
import { strategyGuidance } from "./strategyLabels";
import { keyOf, t } from "./i18n";
import { num } from "./i18n/fmt";

// Helpers the Strategy, operation and practice screens share: an error in words, the Preview context, the names of instruments and a parameter's typed values.

export function messageOf(error: unknown): string {
  if (error instanceof ApiError) return strategyGuidance(error.code) ?? error.message;
  return error instanceof Error ? error.message : String(error);
}

/** The Preview context (sessions, instrument names), read once per screen. */
export function useContext() {
  const [context, setContext] = useState<PreviewContext>();
  useEffect(() => {
    let active = true;
    featureApi.context().then(v => { if (active) setContext(v.context); }, () => {});
    return () => { active = false; };
  }, []);
  return context;
}

/** The Settings a run's own fields start from (undefined while loading, null when not saved). */
export function useRunBasis(): RunBasis | null | undefined {
  const [basis, setBasis] = useState<RunBasis | null>();
  useEffect(() => {
    let active = true;
    featureApi.context().then(v => { if (active) setBasis(v.settings); }, () => {});
    return () => { active = false; };
  }, []);
  return basis;
}

/** The amount and the costs a screen with no history starts from (ユーザー指示 2026-10-27; the same start as the Preview's and the practice's): typed fields, so each is still changed or confirmed before anything is made. */
export const START_CONDITIONS = { cash: "1000000", commission: "0", slippage: "10" };

/** A whole number of at least 1 as typed. */
const wholeNumber = (text: string): number | undefined => /^\d+$/.test(text.trim()) && Number(text) >= 1 ? Number(text) : undefined;

/** The holding limit a screen starts with (the screen's own: the Settings hold none). */

/**
 * The conditions of which instruments are candidates, for one run: the minimum lots, the budget and whether it
 * follows the cash, and the most instruments held. They are always named in the request; the Settings' values only
 * start the fields (a field not touched follows the Settings once they are read), and none may be left empty,
 * except the holding limit: an empty field is the answer "no limit".
 */
export function useRunConditions(basis: RunBasis | null | undefined, last?: { lots?: number; budget?: number; follows?: boolean; maxPositions?: number | null; positionBudget?: number }, former?: number) {
  const [lotsTyped, setLots] = useState<string | undefined>(last?.lots === undefined ? undefined : String(last.lots));
  const [budgetTyped, setBudget] = useState<string | undefined>(last?.budget === undefined ? undefined : String(last.budget));
  const [followsTyped, setFollows] = useState<boolean | undefined>(last?.follows);
  const [maxTyped, setMaxPositions] = useState<string | undefined>(last?.maxPositions === undefined ? undefined : last.maxPositions === null ? "" : String(last.maxPositions));
  // The most one instrument may cost (円); empty is none. The Preview and the new-operation screens show the field (a practice cannot keep it: POSITION_BUDGET_NOT_SUPPORTED).
  const [positionBudget, setPositionBudget] = useState(last?.positionBudget === undefined ? "" : String(last.positionBudget));
  const positionBudgetValue: number | null | undefined = positionBudget.trim() === "" ? null : wholeNumber(positionBudget);
  // The last run's limit, else the one the Strategy's version carried before the move; with neither, none is offered and the field is asked for (user decision 2026-11-21: required).
  // A per-instrument budget is an answer by itself: with it alone there is no count limit (the Service's rule), so the limit is not asked for.
  const maxAnswered = maxTyped !== undefined || former !== undefined || typeof positionBudgetValue === "number";
  const maxPositions = maxTyped ?? (former === undefined ? "" : String(former));
  const lots = lotsTyped ?? (basis ? String(basis.minimum_purchasable_lots) : "");
  const budget = budgetTyped ?? (basis ? String(basis.target_gross_budget_jpy) : "");
  const follows = followsTyped ?? basis?.budget_follows_cash ?? false;
  const lotsValue = wholeNumber(lots);
  const budgetValue = wholeNumber(budget);
  // A whole number of 1 or more is a limit, an empty field is no limit (null); anything else is not an answer (undefined).
  const maxPositionsValue: number | null | undefined = !maxAnswered ? undefined : maxPositions.trim() === "" ? null : wholeNumber(maxPositions);
  const missing = [...(lotsValue === undefined ? [t("prev.missing.lots")] : []), ...(budgetValue === undefined ? [t("prev.missing.budget")] : []),
    ...(maxPositionsValue === undefined ? [t("prev.missing.max")] : []),
    ...(positionBudgetValue === undefined ? [t("prev.missing.positionBudget")] : [])];
  // What is missing among the fields a run form folds away: the holding limit sits outside the fold, so an unanswered limit
  // does not open it.
  const foldMissing = lotsValue === undefined || budgetValue === undefined || positionBudgetValue === undefined;
  return { lots, budget, follows, maxPositions, maxAnswered, positionBudget, setLots, setBudget, setFollows, setMaxPositions, setPositionBudget, lotsValue, budgetValue, maxPositionsValue, positionBudgetValue, missing, foldMissing };
}

/** A typed amount of yen with its thousands separated (as typed when it is not a whole number). */
const yen = (text: string) => /^\d+$/.test(text.trim()) ? num(Number(text.trim())) : text.trim();
/** A commission rate (a fraction: 0.001) as a percent (0.1%); as typed when it is not a number. */
export const ratePercent = (rate: string | number) => {
  const n = typeof rate === "number" ? rate : Number(String(rate).trim());
  return String(rate).trim() !== "" && Number.isFinite(n) ? `${+(n * 100).toPrecision(6)}%` : String(rate).trim();
};
/** The line a run's candidate conditions take in a summary. An empty limit reads "none" only when it was answered (`answered`); until then it is "not set", not a stated "no limit". */
export const runConditionsText = (lots: string, budget: string, follows: boolean, maxPositions: string, answered = true, positionBudget = "") =>
  [
    lots.trim() ? t("prev.cond.lots", { n: lots.trim() }) : t("prev.cond.lotsUnset"),
    maxPositions.trim() === "" ? t(answered ? keyOf("prev.cond.limitNone") : keyOf("prev.cond.limitUnset")) : t("prev.cond.limitN", { n: maxPositions.trim() }),
    ...(positionBudget.trim() === "" ? [] : [t("prev.cond.pos", { amount: yen(positionBudget) })]),
    follows ? t("prev.cond.budgetFollows") : yen(budget) ? t("prev.cond.budgetAmount", { amount: yen(budget) }) : t("prev.cond.budgetUnset"),
  ].join(t("prev.cond.join"));

export const names = (context?: PreviewContext) => new Map((context?.instruments ?? []).filter(i => i.name).map(i => [i.instrument_id, i.name!]));

/** The fields of a parameter's value, as typed. */
export function parameterValues(parameters: Parameter[], values: Record<string, string>): Record<string, ParamValue> | undefined {
  const out: Record<string, ParamValue> = {};
  for (const p of parameters) {
    const text = (values[p.name] ?? String(p.default)).trim();
    if (p.kind === "Bool") {
      if (text !== "true" && text !== "false") return undefined;
      out[p.name] = text === "true";
      continue;
    }
    const n = Number(text);
    if (text === "" || !Number.isFinite(n) || (p.kind === "Int" && !Number.isInteger(n))) return undefined;
    out[p.name] = n;
  }
  return out;
}
