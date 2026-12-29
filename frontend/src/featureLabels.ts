// Labels of the codes the 分析指標 screen shows (the words are in i18n/ja.ts and en.ts). The codes themselves are shown
// next to the labels unchanged (docs/spec/dsl.md §6).
import { keyOf, t, type MessageKey } from "./i18n";
import { num } from "./i18n/fmt";

const reasons: Record<string, MessageKey> = {
  MISSING_ROW: keyOf("label.featureReason.missingRow"),
  MISSING_VALUE: keyOf("label.featureReason.missingValue"),
  INCOMPLETE_WINDOW: keyOf("label.featureReason.incompleteWindow"),
  INCOMPLETE_PREFIX: keyOf("label.featureReason.incompletePrefix"),
  NO_EVENT: keyOf("label.featureReason.noEvent"),
  NON_FINITE_RESULT: keyOf("label.featureReason.nonFiniteResult"),
  ZERO_DENOMINATOR: keyOf("label.featureReason.zeroDenominator"),
  ZERO_STANDARD_DEVIATION: keyOf("label.featureReason.zeroStandardDeviation"),
  DOMAIN_ERROR: keyOf("label.featureReason.domainError"),
  UNKNOWN_GROUP_KEY: keyOf("label.featureReason.unknownGroupKey"),
  EMPTY_AVERAGE_MEMBERSHIP: keyOf("label.featureReason.emptyAverageMembership"),
  OUTSIDE_PRIMARY_MEMBERSHIP: keyOf("label.featureReason.outsidePrimaryMembership"),
  FILTERED_OUT: keyOf("label.featureReason.filteredOut"),
};

export function reasonLabel(code: string): string {
  return reasons[code] ? t("label.reasonWithCode", { text: t(reasons[code]), code }) : code;
}

/** The label alone, for a screen that is not about the codes (the code stays in the element's `title`): a code not known is shown as it is. */
export function reasonPlain(code: string): { text: string; title: string } {
  return { text: reasons[code] ? t(reasons[code]) : code, title: code };
}

/** Guidance for a Preview that could not run, by its error code. */
const guidance: Record<string, MessageKey> = {
  DSL_INSUFFICIENT_HISTORY: keyOf("label.featureGuide.dslInsufficientHistory"),
  DSL_INVALID_START: keyOf("label.featureGuide.dslInvalidStart"),
  DSL_UNRESOLVED_CALENDAR: keyOf("label.featureGuide.dslUnresolvedCalendar"),
  DSL_OUTPUT_SCOPE_MISMATCH: keyOf("label.featureGuide.dslOutputScopeMismatch"),
  DSL_UNKNOWN_TARGET: keyOf("label.featureGuide.dslUnknownTarget"),
  FEATURE_DEFINITION_INVALID: keyOf("label.featureGuide.featureDefinitionInvalid"),
  FEATURE_NOT_FOUND: keyOf("label.featureGuide.featureNotFound"),
};

export function errorGuidance(code: string | undefined): string | undefined {
  return code && guidance[code] ? t(guidance[code]) : undefined;
}

export function scopeLabel(scope: string): string {
  return t(scope === "Market" ? keyOf("label.scope.market") : scope === "Group" ? keyOf("label.scope.group") : keyOf("label.scope.instrument"));
}

export function formatValue(value: number | null, kind: "number" | "condition"): string {
  if (value === null) return "—";
  if (kind === "condition") return value === 1 ? "true" : "false";
  return num(value, { maximumFractionDigits: 6 });
}
