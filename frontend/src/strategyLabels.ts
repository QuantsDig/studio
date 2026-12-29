// Labels of the codes the Strategy screen shows (the words are in i18n/ja.ts and en.ts). Codes stay next to the labels.
import { reasonLabel } from "./featureLabels";
import type { Provider } from "./api";
import { keyOf, t, type MessageKey } from "./i18n";
import { num } from "./i18n/fmt";

const outcomes: Record<string, MessageKey> = {
  CANDIDATE: keyOf("label.outcome.candidate"),
  NOT_QUALIFIED: keyOf("label.outcome.notQualified"),
  INSUFFICIENT_CURRENT_CASH: keyOf("label.outcome.insufficientCurrentCash"),
  FILTER_NOT_MATCHED: keyOf("label.outcome.filterNotMatched"),
  FILTER_INPUT_UNAVAILABLE: keyOf("label.outcome.filterInputUnavailable"),
  ENTRY_INPUT_UNAVAILABLE: keyOf("label.outcome.entryInputUnavailable"),
  ENTRY_BELOW_THRESHOLD: keyOf("label.outcome.entryBelowThreshold"),
  EXIT_CONDITION_MATCHED: keyOf("label.outcome.exitConditionMatched"),
  PRICE_ROW_MISSING: keyOf("label.outcome.priceRowMissing"),
  EXIT_SELL: keyOf("label.outcome.exitSell"),
  EXIT_INPUT_UNAVAILABLE: keyOf("label.outcome.exitInputUnavailable"),
  EXIT_STAGE1: keyOf("label.outcome.exitStage1"),
  EXIT_STAGE2: keyOf("label.outcome.exitStage2"),
  EXIT_STAGE3: keyOf("label.outcome.exitStage3"),
  EXIT_STAGE4: keyOf("label.outcome.exitStage4"),
  POSITION_LIMIT_REACHED: keyOf("label.outcome.positionLimitReached"),
  ALLOCATION_SHARE_INSUFFICIENT: keyOf("label.outcome.allocationShareInsufficient"),
  DELISTING_SELL: keyOf("label.outcome.delistingSell"),
  HUMAN_PASSED: keyOf("label.outcome.humanPassed"),
  HUMAN_UNASKED: keyOf("label.outcome.humanUnasked"),
  SELECTION_NOT_MATCHED: keyOf("label.outcome.selectionNotMatched"),
  SELECTION_INPUT_UNAVAILABLE: keyOf("label.outcome.selectionInputUnavailable"),
  BUYS_HALTED: keyOf("label.outcome.buysHalted"),
};

/** Short outcome labels for the one-line count under the summary (the table keeps the long ones). */
const outcomeShort: Record<string, MessageKey> = {
  CANDIDATE: keyOf("label.short.candidate"),
  NOT_QUALIFIED: keyOf("label.short.notQualified"),
  INSUFFICIENT_CURRENT_CASH: keyOf("label.short.insufficientCurrentCash"),
  FILTER_NOT_MATCHED: keyOf("label.short.filterNotMatched"),
  FILTER_INPUT_UNAVAILABLE: keyOf("label.short.filterInputUnavailable"),
  ENTRY_INPUT_UNAVAILABLE: keyOf("label.short.entryInputUnavailable"),
  ENTRY_BELOW_THRESHOLD: keyOf("label.short.entryBelowThreshold"),
  EXIT_CONDITION_MATCHED: keyOf("label.short.exitConditionMatched"),
  PRICE_ROW_MISSING: keyOf("label.short.priceRowMissing"),
  EXIT_SELL: keyOf("label.short.exitSell"),
  EXIT_INPUT_UNAVAILABLE: keyOf("label.short.exitInputUnavailable"),
  EXIT_STAGE1: keyOf("label.short.exitStage1"),
  EXIT_STAGE2: keyOf("label.short.exitStage2"),
  EXIT_STAGE3: keyOf("label.short.exitStage3"),
  EXIT_STAGE4: keyOf("label.short.exitStage4"),
  POSITION_LIMIT_REACHED: keyOf("label.short.positionLimitReached"),
  ALLOCATION_SHARE_INSUFFICIENT: keyOf("label.short.allocationShareInsufficient"),
  DELISTING_SELL: keyOf("label.short.delistingSell"),
  HUMAN_PASSED: keyOf("label.short.humanPassed"),
  HUMAN_UNASKED: keyOf("label.short.humanUnasked"),
  SELECTION_NOT_MATCHED: keyOf("label.short.selectionNotMatched"),
  SELECTION_INPUT_UNAVAILABLE: keyOf("label.short.selectionInputUnavailable"),
  BUYS_HALTED: keyOf("label.short.buysHalted"),
};

const qualifications: Record<string, MessageKey> = {
  QUALIFIED: keyOf("label.qual.qualified"),
  INSUFFICIENT_GROSS_BUDGET: keyOf("label.qual.insufficientGrossBudget"),
  CLASSIFICATION_COVERAGE_UNAVAILABLE: keyOf("label.qual.classificationCoverageUnavailable"),
  CLASSIFICATION_AMBIGUOUS: keyOf("label.qual.classificationAmbiguous"),
  UNIT_RULE_OUTSIDE_APPLICABILITY: keyOf("label.qual.unitRuleOutsideApplicability"),
  UNSUPPORTED_CLASSIFICATION_UNIT_RULE: keyOf("label.qual.unsupportedClassificationUnitRule"),
  CLASSIFICATION_CODE_BINDING_MISMATCH: keyOf("label.qual.classificationCodeBindingMismatch"),
  PRICE_COVERAGE_UNAVAILABLE: keyOf("label.qual.priceCoverageUnavailable"),
  PRICE_UNIT_CONTRACT_UNAVAILABLE: keyOf("label.qual.priceUnitContractUnavailable"),
  DELISTING_ANNOUNCED: keyOf("label.qual.delistingAnnounced"),
  SUPERVISION_DESIGNATED: keyOf("label.qual.supervisionDesignated"),
  MARKET_NOT_SELECTED: keyOf("label.qual.marketNotSelected"),
  PRICE_OUTSIDE_BAND: keyOf("label.qual.priceOutsideBand"),
};

const orderStatus: Record<string, MessageKey> = {
  FILLED: keyOf("label.orderStatus.filled"),
  REJECTED: keyOf("label.orderStatus.rejected"),
  UNFILLED: keyOf("label.orderStatus.unfilled"),
  CANCELLED: keyOf("label.orderStatus.cancelled"),
};
const orderReason: Record<string, MessageKey> = {
  ENTRY_NEW: keyOf("label.orderReason.entryNew"),
  ENTRY_ADD: keyOf("label.orderReason.entryAdd"),
  EXIT_ALL: keyOf("label.orderReason.exitAll"),
  EXIT_STAGE1: keyOf("label.orderReason.exitStage1"),
  EXIT_STAGE2: keyOf("label.orderReason.exitStage2"),
  EXIT_STAGE3: keyOf("label.orderReason.exitStage3"),
  EXIT_STAGE4: keyOf("label.orderReason.exitStage4"),
  EXIT_DELISTING: keyOf("label.orderReason.exitDelisting"),
  EXIT_MARGIN_CALL: keyOf("label.orderReason.exitMarginCall"),
  EXIT_MARGIN_TERM: keyOf("label.orderReason.exitMarginTerm"),
};

const word = (table: Record<string, MessageKey>, code: string) => table[code] ? t(table[code]) : code;
export const outcomeLabel = (code: string) => word(outcomes, code);
export const outcomeShortLabel = (code: string) => word(outcomeShort, code);
export const qualificationLabel = (code: string) => word(qualifications, code);
export const orderStatusLabel = (code: string) => word(orderStatus, code);
export const orderReasonLabel = (code: string) => word(orderReason, code);
export { reasonLabel };

const unquotedCause: Record<string, MessageKey> = {
  DELISTED: keyOf("label.unquoted.delisted"),
  SOURCE_NULL_PRICE: keyOf("label.unquoted.sourceNullPrice"),
  PRICE_MISSING: keyOf("label.unquoted.priceMissing"),
};
export const unquotedCauseLabel = (code: string) => word(unquotedCause, code);

/** Guidance by error code for a Preview that could not run or stopped. */
const guidance: Record<string, MessageKey> = {
  SETTINGS_REQUIRED: keyOf("label.guide.settingsRequired"),
  PREVIEW_CONDITION_REQUIRED: keyOf("label.guide.previewConditionRequired"),
  DSL_PARAMETER_BINDING_REQUIRED: keyOf("label.guide.dslParameterBindingRequired"),
  DSL_PARAMETER_TYPE: keyOf("label.guide.dslParameterType"),
  PRIMARY_POPULATION_PERIOD_EMPTY: keyOf("label.guide.primaryPopulationPeriodEmpty"),
  PRIMARY_POPULATION_DAY_MISSING: keyOf("label.guide.primaryPopulationDayMissing"),
  TRADING_INITIAL_CASH_INVALID: keyOf("label.guide.tradingInitialCashInvalid"),
  ORDER_COST_MODEL_UNSUPPORTED: keyOf("label.guide.orderCostModelUnsupported"),
  STRATEGY_DSL_QUANTITY_INPUT_UNAVAILABLE: keyOf("label.guide.strategyDslQuantityInputUnavailable"),
  STRATEGY_DSL_QUANTITY_VALUE_INVALID: keyOf("label.guide.strategyDslQuantityValueInvalid"),
  DSL_INSUFFICIENT_HISTORY: keyOf("label.guide.dslInsufficientHistory"),
  DSL_INVALID_START: keyOf("label.guide.dslInvalidStart"),
  DSL_UNRESOLVED_CALENDAR: keyOf("label.guide.dslUnresolvedCalendar"),
  PREVIEW_EXPIRED: keyOf("label.guide.previewExpired"),
  STRATEGY_NOT_FOUND: keyOf("label.guide.strategyNotFound"),
};

export function strategyGuidance(code: string | undefined): string | undefined {
  return code && guidance[code] ? t(guidance[code]) : undefined;
}

/** The commission providers of the trial's conditions: the whole label, and the name alone (before the parenthesis). */
const providerLabels: Record<Provider, { label: MessageKey; short: MessageKey }> = {
  RATE: { label: keyOf("label.provider.rate"), short: keyOf("label.providerShort.rate") },
  TACHIBANA: { label: keyOf("label.provider.tachibana"), short: keyOf("label.providerShort.tachibana") },
  IB_FIXED: { label: keyOf("label.provider.ibFixed"), short: keyOf("label.providerShort.ibFixed") },
  MOOMOO: { label: keyOf("label.provider.moomoo"), short: keyOf("label.providerShort.moomoo") },
  KABU_SOR: { label: keyOf("label.provider.kabuSor"), short: keyOf("label.providerShort.kabuSor") },
  KABU_NO_SOR: { label: keyOf("label.provider.kabuNoSor"), short: keyOf("label.providerShort.kabuNoSor") },
};
export const providerLabel = (id: Provider) => t(providerLabels[id].label);
/** An id the screen does not know (an older result's) is shown as it is. */
export const providerShortLabel = (id: string) => providerLabels[id as Provider] ? t(providerLabels[id as Provider].short) : id;

/** At most 2 decimals; a value that rounds to zero is "0", never "-0" (which reads as a loss). */
const decimals = (v: number) => {
  const text = num(v, { maximumFractionDigits: 2 });
  return text === "-0" ? "0" : text;
};
/**
 * A yen figure. From 10,000 up it is whole yen (「281,932,898.62円」 — the sen of a large sum are noise to read);
 * below, at most 2 decimals, so a per-share price or a small fee keeps its fraction. Share counts are whole numbers either way.
 */
export const yen = (v: number) => decimals(Math.abs(v) >= 10_000 ? Math.round(v) : v);
/** A yen figure with its unit: 「1,000円」 in Japanese, 「¥1,000」 in English. */
export const yenText = (v: number) => {
  const text = yen(v);
  return text.startsWith("-") ? `-${t("fmt.yen", { n: text.slice(1) })}` : t("fmt.yen", { n: text });
};

/** The security code a screen shows for an instrument id ("JP_9831" → "9831"); the id itself stays in the tooltip. */
export const instrumentCode = (id: string) => id.replace(/^JP_/, "");
/** The id a typed security code stands for ("7203" → "JP_7203", "130a" → "JP_130A"); anything else is kept as typed (an id, or a part of one). */
export const instrumentIdOf = (typed: string) => /^[0-9][0-9A-Za-z]{3}$/.test(typed) ? `JP_${typed.toUpperCase()}` : typed;
/** A budget in yen, or that it follows the Strategy's cash (no price cap). */
export const budgetText = (v: number) => v >= 1e18 ? t("fmt.followsCash") : yenText(v);
export const percent = (v: number) => `${decimals(v * 100)}%`;
/** A share as a percentage, without the noise of the float (0.3 is "30%"). */
export const sharePercent = (ratio: number) => `${+(ratio * 100).toFixed(4)}%`;

export const number = (v: number | null) => v === null ? "—" : num(v, { maximumFractionDigits: 4 });
/** `YYYY-MM-DD` of a timestamp the Preview wrote (00:00Z or 09:00Z: the UTC date is the JST date). */
export const dayOf = (time: string) => time.slice(0, 10);
