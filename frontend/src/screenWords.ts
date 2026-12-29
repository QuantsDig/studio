import { t } from "./i18n";
/**
 * The names of screen parts that may still change (the English 「Preview」). One place, so a later rename is one edit
 * here plus the handbook. The handbook's {{ui:…}} labels are checked against the frontend source, which this file is part of.
 */
/** The run of a Strategy on one account over a past period (was 「数量Preview」). */
export const ACCOUNT_TRIAL = "口座の試算";
/** The day-by-day values of an indicator's expression (was the indicator's 「Preview」). */
export const FEATURE_CHECK = "値の確かめ";
/** The same, in the language of the screen (the constant above stays for the screens not moved to the words yet). */
export const accountTrial = (): string => t("words.accountTrial");
