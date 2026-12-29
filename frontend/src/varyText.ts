import { t, plural } from "./i18n";
import { num } from "./i18n/fmt";

/** A count of runs (the points of a search), with its number written as the screen writes numbers. */
export const runsText = (n: number): string => plural(n, { one: t("vtext.runs.one", { n: num(n) }), other: t("vtext.runs.other", { n: num(n) }) });
/** The separator between the names and values of a run (and between a run's parts in a line). */
export const dotSep = (): string => t("vtext.sep");
