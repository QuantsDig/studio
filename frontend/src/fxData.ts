/**
 * Where the bars the Service holds of a pair end beside the end of the period asked (`fx_data` of a trial's answer, 旧番号 1858): both UTC.
 * `last_stored_bar` is null when no bar of the pair begins in the period. A live answer only; a stored result has none.
 */
export type FxData = { pair?: string; last_stored_bar: string | null; period_end: string };

/** A weekend, or a holiday on one, ends the bars of a real pair before the end of a period without anything missing: only a longer gap is said. */
export const FX_DATA_GAP_MS = 3 * 86_400_000;

import { t } from "./i18n";

const jst = (ms: number) => new Date(ms + 9 * 3_600_000).toISOString().slice(0, 16).replace("T", " ");

/** The two times, when the bars end more than three days before the period does; nothing else (no verdict). Undefined otherwise. */
export function fxDataNote(d: FxData | undefined): string | undefined {
  if (!d?.last_stored_bar) return undefined;
  const last = Date.parse(d.last_stored_bar), end = Date.parse(d.period_end);
  if (!Number.isFinite(last) || !Number.isFinite(end) || end - last <= FX_DATA_GAP_MS) return undefined;
  return t("qql.fx.dataNote", { last: jst(last), end: jst(end) });
}
