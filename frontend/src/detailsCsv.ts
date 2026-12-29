import { strategyApi, type DetailFilter, type DetailKind, type DetailRows, type DetailSort, type ResultRef } from "./api";
import { num } from "./i18n/fmt";
import { t } from "./i18n";
import { dayOf, instrumentCode, orderReasonLabel, orderStatusLabel } from "./strategyLabels";

/** The detail tables that can be written out as CSV (the decisions have nested terms and stay on the screen). */
export type CsvKind = Exclude<DetailKind, "decisions">;
type Cell = string | number | null | undefined;
type Column<R> = [heading: string, value: (row: R, names: Map<string, string>) => Cell];

const code: Column<{ instrument_id: string }> = ["銘柄コード", r => instrumentCode(r.instrument_id)];
const name: Column<{ instrument_id: string }> = ["銘柄名", (r, names) => names.get(r.instrument_id)];

/** The columns of each table: the screen's headings, with the numbers as they are (not rounded or grouped). */
export const CSV_COLUMNS: { [K in CsvKind]: Column<DetailRows[K]>[] } = {
  trades: [
    ["約定日", r => dayOf(r.fill_time)], code, name, ["売買", r => r.quantity > 0 ? "買い" : "売り"], ["数量（株）", r => Math.abs(r.quantity)],
    ["約定価格（slippage込み）", r => r.price], ["手数料", r => r.cost - (r.tax ?? 0)], ["税", r => r.tax ?? 0], ["注文番号", r => r.order_id],
  ],
  orders: [
    ["注文番号", r => r.order_id], code, name, ["判断日", r => dayOf(r.decision_time)], ["解決", r => dayOf(r.resolution_time)],
    ["方向", r => r.direction === "BUY" ? "買い" : "売り"], ["購入順位", r => r.priority], ["理由", r => orderReasonLabel(r.reason)], ["状態", r => orderStatusLabel(r.status)],
    ["現金（前）", r => r.cash_before], ["現金（後）", r => r.cash_after],
  ],
  contributions: [
    ["評価日", r => dayOf(r.as_of)], code, name, ["数量（前）", r => r.quantity_before], ["数量（後）", r => r.quantity_after],
    ["保有評価の増減", r => r.holding_value_change], ["売買の現金", r => r.trading_cashflow], ["手数料・税", r => r.cost], ["寄与", r => r.contribution], ["区間の資産増減", r => r.total_change],
  ],
  instruments: [
    code, name, ["寄与", r => r.contribution], ["保有評価の増減", r => r.holding_value_change], ["売買の現金", r => r.trading_cashflow], ["手数料・税", r => r.cost],
    ["約定（買い）", r => r.buys], ["約定（売り）", r => r.sells], ["期末の数量", r => r.quantity_after],
  ],
  holdings: [
    ["評価日", r => dayOf(r.as_of)], code, name, ["数量（株）", r => r.quantity], ["評価に使った終値", r => r.price], ["評価額", r => r.market_value],
  ],
  volume_limits: [
    ["約定日", r => r.day], code, name, ["上限の前（株）", r => r.quantity_before], ["約定（株）", r => r.quantity_filled], ["その日の出来高（株）", r => r.session_volume],
    ["単元", r => r.unit], ["約定価格", r => r.fill_price], ["注文番号", r => r.order_id],
  ],
};

/** One CSV field: quoted when it holds a comma, a quote or a line break (RFC 4180). */
function field(value: Cell): string {
  if (value === null || value === undefined) return "";
  const text = String(value);
  return /[",\r\n]/.test(text) ? `"${text.replace(/"/g, '""')}"` : text;
}

/** The CSV text of the rows (CRLF line ends; the BOM is added where the file is made, for Excel on Windows). */
export function toCsv<K extends CsvKind>(kind: K, rows: DetailRows[K][], names: Map<string, string>): string {
  const columns = CSV_COLUMNS[kind] as Column<DetailRows[K]>[];
  return [columns.map(c => field(c[0])), ...rows.map(r => columns.map(c => field(c[1](r, names))))].map(line => line.join(",")).join("\r\n") + "\r\n";
}

/** Rows read at most for one file: past it the reader narrows the days or the instrument first. */
export const CSV_MAX_ROWS = 10_000;

/**
 * Every row of a table under the filter, in the screen's order: one page of CSV_MAX_ROWS rows (page_rows), and
 * page by page when a Service gives fewer a page. Refuses, before reading, a table longer than CSV_MAX_ROWS.
 */
export async function readAllRows<K extends CsvKind>(result: ResultRef, kind: K, filter: DetailFilter, onProgress: (read: number, total: number) => void, signal?: AbortSignal, sort?: DetailSort): Promise<DetailRows[K][]> {
  const reading = { page_rows: CSV_MAX_ROWS, ...(sort ? { sort } : {}) };
  const first = await strategyApi.details(result, kind, filter, 0, signal, reading);
  if (first.total > CSV_MAX_ROWS) throw new RangeError(t("det.csv.tooMany", { total: num(first.total), max: num(CSV_MAX_ROWS) }));
  const rows = [...first.rows];
  onProgress(rows.length, first.total);
  for (let page = 1; rows.length < first.total; page++) {
    const next = await strategyApi.details(result, kind, filter, page, signal, reading);
    if (!next.rows.length) break;
    rows.push(...next.rows);
    onProgress(rows.length, first.total);
  }
  return rows;
}

/** Hands the reader the CSV as a file (UTF-8 with a BOM, so Excel reads the Japanese). */
export function saveCsv(fileName: string, text: string) {
  const url = URL.createObjectURL(new Blob(["\uFEFF", text], { type: "text/csv;charset=utf-8" }));
  const link = document.createElement("a");
  link.href = url;
  link.download = fileName;
  document.body.append(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(url), 0);
}
